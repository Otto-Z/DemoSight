//! Read-only CS2 demo voice extraction and Opus decoding.

use demosight_domain::PlayerId;
use opus_pure::{MAX_PACKET_SAMPLES, OpusDecoder};
use pbdems2::PacketMessageIter;
use pbdems2::demo::{Demo, command};
use prost::Message;
use std::collections::{HashMap, hash_map::Entry};
use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use steam_audio_codec::{Packet, SteamVoiceData};

pub const SVC_VOICE_INIT: u32 = 46;
pub const SVC_VOICE_DATA: u32 = 47;

#[derive(Debug, Clone)]
pub struct VoiceClip {
    pub tick: i32,
    pub player: PlayerId,
    pub sample_rate: u32,
    pub samples: Arc<[f32]>,
}

#[derive(Debug, Clone, Default)]
pub struct VoiceExtraction {
    pub clips: Vec<VoiceClip>,
    pub voice_init_seen: bool,
    pub voice_packets: usize,
    pub decoded_packets: usize,
    pub unsupported_format_packets: usize,
    pub failed_packets: usize,
    pub no_audio_packets: usize,
    pub no_voice_data_packets: usize,
    pub crc_failed_packets: usize,
    pub decode_failed_packets: usize,
    pub voice_samples: usize,
    pub voice_tick_min: Option<i32>,
    pub voice_tick_max: Option<i32>,
    pub tick_fallback_packets: usize,
    pub steam_decoded_packets: usize,
    pub opus_decoded_packets: usize,
    pub diagnostics: Vec<String>,
}

impl VoiceExtraction {
    pub fn available(&self) -> bool {
        !self.clips.is_empty()
    }
}

/// Join a player's consecutive packets into stretches of speech.
///
/// Demos carry speech in packets of a few milliseconds, several of which land in the same tick;
/// played as separate sounds they would overlap. A stretch ends when the player pauses for more
/// than `gap_seconds` or when it reaches `longest_seconds`.
pub fn join_voice_clips(
    clips: &[VoiceClip],
    tick_rate: f32,
    gap_seconds: f64,
    longest_seconds: f64,
) -> Vec<VoiceClip> {
    let tick_rate = if tick_rate.is_finite() && tick_rate > 0.0 {
        f64::from(tick_rate)
    } else {
        64.0
    };
    let mut by_player: HashMap<String, Vec<&VoiceClip>> = HashMap::new();
    for clip in clips {
        by_player
            .entry(clip.player.display_key())
            .or_default()
            .push(clip);
    }
    let mut out = Vec::new();
    for packets in by_player.values_mut() {
        packets.sort_by_key(|clip| clip.tick);
        let mut open: Option<(&VoiceClip, Vec<f32>)> = None;
        for &packet in packets.iter() {
            let continues = open.as_ref().is_some_and(|(first, samples)| {
                let spoken = samples.len() as f64 / f64::from(first.sample_rate.max(1));
                let starts = f64::from(packet.tick - first.tick) / tick_rate;
                first.sample_rate == packet.sample_rate
                    && starts - spoken <= gap_seconds
                    && spoken < longest_seconds
            });
            match &mut open {
                Some((_, samples)) if continues => samples.extend_from_slice(&packet.samples),
                _ => {
                    out.extend(open.take().map(stretch));
                    open = Some((packet, packet.samples.to_vec()));
                }
            }
        }
        out.extend(open.map(stretch));
    }
    out.sort_by_key(|clip| clip.tick);
    out
}

fn stretch((first, samples): (&VoiceClip, Vec<f32>)) -> VoiceClip {
    VoiceClip {
        samples: samples.into(),
        ..first.clone()
    }
}

/// Extract and decode voice data from a demo without modifying it.
///
/// Two wire formats are accepted:
/// - `VOICEDATA_FORMAT_STEAM` with `codec == "steam"`: SteamVoiceData CRC-framed packets
///   parsed by `steam-audio-codec` (without its libopus/CMake feature) and decoded by
///   the pure-Rust `opus-pure` decoder through `SteamVoiceDecoder` below.
/// - `VOICEDATA_FORMAT_OPUS` (format 2): raw Opus frames, as emitted by current official
///   CS2 match demos (`vaudio_speex` voice init). These are decoded with `opus-pure`
///   directly, so builds never need CMake or a system libopus.
pub fn extract_voice_clips(path: &Path) -> VoiceExtraction {
    let mut out = VoiceExtraction::default();
    let Ok(file) = File::open(path) else {
        out.diagnostics
            .push(format!("无法打开 demo 读取语音：{}", path.display()));
        return out;
    };
    let Ok(mapping) = (unsafe { memmap2::MmapOptions::new().map(&file) }) else {
        out.diagnostics
            .push(format!("无法 mmap demo 读取语音：{}", path.display()));
        return out;
    };
    let Ok(demo) = Demo::new(&mapping) else {
        out.diagnostics.push("demo 不是有效 PBDEMS2 容器".into());
        return out;
    };
    let mut scratch = Vec::new();
    let mut body = Vec::new();
    let mut steam_decoders: HashMap<String, SteamVoiceDecoder> = HashMap::new();
    let mut opus_decoders: HashMap<String, OpusDecoder> = HashMap::new();
    let mut voice_codec: Option<String> = None;
    let mut unsupported_codec_diag = false;
    for frame in demo.commands() {
        let Ok(frame) = frame else {
            out.failed_packets += 1;
            continue;
        };
        let header = frame.header();
        if header.cmd == command::STOP {
            break;
        }
        if !matches!(
            header.cmd,
            command::PACKET | command::SIGNON_PACKET | command::FULL_PACKET
        ) {
            continue;
        }
        if frame.decode_body(&mut body).is_err() {
            out.failed_packets += 1;
            continue;
        }
        let packet_bytes = match header.cmd {
            command::FULL_PACKET => {
                match awpy_proto::proto::CDemoFullPacket::decode(body.as_slice()) {
                    Ok(full) => full.packet.and_then(|p| p.data),
                    Err(err) => {
                        out.failed_packets += 1;
                        out.diagnostics
                            .push(format!("CDemoFullPacket 解码失败：{err}"));
                        None
                    }
                }
            }
            _ => match awpy_proto::proto::CDemoPacket::decode(body.as_slice()) {
                Ok(packet) => packet.data,
                Err(err) => {
                    out.failed_packets += 1;
                    out.diagnostics.push(format!("CDemoPacket 解码失败：{err}"));
                    None
                }
            },
        };
        let Some(packet_bytes) = packet_bytes else {
            continue;
        };
        for inner in PacketMessageIter::new(&packet_bytes) {
            let Ok(inner) = inner else {
                out.failed_packets += 1;
                continue;
            };
            let message_type = inner.message_type();
            if !matches!(message_type, SVC_VOICE_INIT | SVC_VOICE_DATA) {
                continue;
            }
            let Ok(payload) = inner.payload_or_copy(&mut scratch) else {
                out.failed_packets += 1;
                continue;
            };
            if message_type == SVC_VOICE_INIT {
                match awpy_proto::proto::CsvcMsgVoiceInit::decode(payload) {
                    Ok(init) => {
                        out.voice_init_seen = true;
                        voice_codec = Some(init.codec.unwrap_or_default());
                    }
                    Err(err) => {
                        out.failed_packets += 1;
                        out.diagnostics.push(format!("VoiceInit 解码失败：{err}"));
                    }
                }
                continue;
            }
            out.voice_packets += 1;
            let msg = match awpy_proto::proto::CsvcMsgVoiceData::decode(payload) {
                Ok(msg) => msg,
                Err(err) => {
                    out.failed_packets += 1;
                    out.diagnostics.push(format!("VoiceData 解码失败：{err}"));
                    continue;
                }
            };
            let Some(audio) = msg.audio else {
                out.no_audio_packets += 1;
                out.failed_packets += 1;
                continue;
            };
            let format = audio.format.unwrap_or(0);
            let tick = msg.tick.map(|t| t as i32).unwrap_or_else(|| {
                out.tick_fallback_packets += 1;
                header.tick
            });

            if format == 2 {
                // VOICEDATA_FORMAT_OPUS: current official CS2 demos use
                // VoiceInit.codec="vaudio_speex" with raw Opus frames in voice_data.
                let Some(voice_data) = audio.voice_data else {
                    out.no_voice_data_packets += 1;
                    out.failed_packets += 1;
                    continue;
                };
                let sample_rate = audio.sample_rate.unwrap_or(48_000);
                let player = PlayerId::canonical(msg.xuid, None);
                let key = player.display_key();
                let decoder = match opus_decoders.entry(key) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => match new_opus_decoder(sample_rate) {
                        Ok(decoder) => entry.insert(decoder),
                        Err(err) => {
                            out.decode_failed_packets += 1;
                            out.failed_packets += 1;
                            out.diagnostics.push(err);
                            continue;
                        }
                    },
                };
                let mut pcm = vec![0i16; MAX_PACKET_SAMPLES];
                match decoder.decode_s16(&voice_data, MAX_PACKET_SAMPLES, &mut pcm) {
                    Ok(count) => {
                        out.decoded_packets += 1;
                        out.opus_decoded_packets += 1;
                        if count > 0 {
                            let samples: Vec<f32> = pcm[..count]
                                .iter()
                                .map(|s| f32::from(*s) / 32768.0)
                                .collect();
                            out.voice_samples += count;
                            record_tick(&mut out, tick);
                            out.clips.push(VoiceClip {
                                tick,
                                player,
                                sample_rate,
                                samples: samples.into(),
                            });
                        }
                    }
                    Err(err) => {
                        out.decode_failed_packets += 1;
                        out.failed_packets += 1;
                        out.diagnostics.push(format!("Opus 解码失败：{err}"));
                    }
                }
                continue;
            }

            if voice_codec.as_deref().is_some_and(|c| c != "steam") {
                out.unsupported_format_packets += 1;
                if !unsupported_codec_diag {
                    unsupported_codec_diag = true;
                    out.diagnostics.push(format!(
                        "不支持的语音 codec：{}",
                        voice_codec.as_deref().unwrap_or("-")
                    ));
                }
                continue;
            }
            if format != 0 {
                out.unsupported_format_packets += 1;
                if !unsupported_codec_diag {
                    unsupported_codec_diag = true;
                    out.diagnostics
                        .push(format!("不支持的语音格式：format={format}"));
                }
                continue;
            }
            let Some(voice_data) = audio.voice_data else {
                out.no_voice_data_packets += 1;
                out.failed_packets += 1;
                continue;
            };
            let steam = match SteamVoiceData::new(&voice_data) {
                Ok(v) => v,
                Err(err) => {
                    out.crc_failed_packets += 1;
                    out.failed_packets += 1;
                    out.diagnostics
                        .push(format!("SteamVoiceData CRC/格式失败：{err}"));
                    continue;
                }
            };
            let steam_id = if steam.steam_id != 0 {
                Some(steam.steam_id)
            } else {
                msg.xuid
            };
            let player = PlayerId::canonical(steam_id, None);
            let key = player.display_key();
            let decoder = steam_decoders.entry(key).or_default();
            let mut pcm = vec![0i16; 48_000];
            match decoder.decode(steam, &mut pcm) {
                Ok(count) => {
                    let sample_rate = if decoder.sample_rate > 0 {
                        u32::from(decoder.sample_rate)
                    } else {
                        audio.sample_rate.unwrap_or(24_000)
                    };
                    out.decoded_packets += 1;
                    out.steam_decoded_packets += 1;
                    if count > 0 {
                        let samples: Vec<f32> = pcm[..count]
                            .iter()
                            .map(|s| f32::from(*s) / 32768.0)
                            .collect();
                        out.voice_samples += count;
                        record_tick(&mut out, tick);
                        out.clips.push(VoiceClip {
                            tick,
                            player,
                            sample_rate,
                            samples: samples.into(),
                        });
                    }
                }
                Err(err) => {
                    out.decode_failed_packets += 1;
                    out.failed_packets += 1;
                    out.diagnostics.push(err);
                }
            }
        }
    }
    out
}

fn new_opus_decoder(sample_rate: u32) -> Result<OpusDecoder, String> {
    let rate = i32::try_from(sample_rate)
        .map_err(|_| format!("Opus 解码器初始化失败：非法采样率 {sample_rate}"))?;
    OpusDecoder::new(rate, 1).map_err(|err| format!("Opus 解码器初始化失败：{err}"))
}

/// Pure-Rust replacement for `steam_audio_codec::SteamVoiceDecoder`.
///
/// `steam-audio-codec` still owns the Steam packet/CRC parser, but its optional
/// built-in decoder enables `opus` -> `audiopus_sys` -> CMake. Keeping the
/// default feature off and running the already-vendored `opus-pure` decoder here
/// keeps release packaging CMake-free while preserving the Steam wire path.
#[derive(Default)]
struct SteamVoiceDecoder {
    decoder: Option<OpusDecoder>,
    sample_rate: u16,
    seq: u16,
}

impl SteamVoiceDecoder {
    #[cfg(test)]
    fn new() -> Self {
        Self::default()
    }

    fn decode(
        &mut self,
        voice_data: SteamVoiceData<'_>,
        output: &mut [i16],
    ) -> Result<usize, String> {
        let mut total = 0usize;
        for packet in voice_data.packets() {
            let packet = packet.map_err(|err| format!("Steam 语音包解析失败：{err}"))?;
            match packet {
                Packet::SampleRate(rate) => {
                    if self.sample_rate != rate {
                        let decoder = OpusDecoder::new(i32::from(rate), 1)
                            .map_err(|err| format!("Opus 解码器初始化失败：{err}"))?;
                        self.decoder = Some(decoder);
                        self.sample_rate = rate;
                    }
                }
                Packet::OpusPlc(opus) => {
                    let count = self.decode_opus(opus.as_slice(), &mut output[total..])?;
                    total += count;
                    if total >= output.len() {
                        return Err("Opus 输出缓冲区不足".into());
                    }
                }
                Packet::Silence(silence) => {
                    let silence = usize::from(silence);
                    let end = total
                        .checked_add(silence)
                        .ok_or_else(|| "Opus 静音长度溢出".to_string())?;
                    if end > output.len() {
                        return Err("Opus 输出缓冲区不足".into());
                    }
                    output[total..end].fill(0);
                    total = end;
                }
            }
        }
        Ok(total)
    }

    fn decode_opus(&mut self, mut data: &[u8], output: &mut [i16]) -> Result<usize, String> {
        let Some(decoder) = self.decoder.as_mut() else {
            return Err("Opus 解码器尚未初始化（缺少 sample rate）".into());
        };
        let mut total = 0usize;
        while data.len() > 2 {
            let (len, remainder) =
                read_u16(data).ok_or_else(|| "Steam 语音包长度字段截断".to_string())?;
            data = remainder;
            if len == u16::MAX {
                decoder
                    .reset_state()
                    .map_err(|err| format!("Opus 解码器重置失败：{err}"))?;
                self.seq = 0;
                continue;
            }
            let (seq, remainder) =
                read_u16(data).ok_or_else(|| "Steam 语音包序号字段截断".to_string())?;
            data = remainder;
            if seq < self.seq {
                decoder
                    .reset_state()
                    .map_err(|err| format!("Opus 解码器重置失败：{err}"))?;
            } else {
                let lost = seq - self.seq;
                for _ in 0..lost {
                    let count = decode_chunk(decoder, &[], output, total)?;
                    total += count;
                    if total > output.len() {
                        return Err("Opus 输出缓冲区不足".into());
                    }
                }
            }
            let len = usize::from(len);
            if data.len() < len {
                return Err("Steam 语音包帧截断".into());
            }
            self.seq = seq.wrapping_add(1);
            let count = decode_chunk(decoder, &data[..len], output, total)?;
            data = &data[len..];
            total += count;
            if total > output.len() {
                return Err("Opus 输出缓冲区不足".into());
            }
        }
        Ok(total)
    }
}

fn decode_chunk(
    decoder: &mut OpusDecoder,
    packet: &[u8],
    output: &mut [i16],
    total: usize,
) -> Result<usize, String> {
    let remaining = output
        .len()
        .checked_sub(total)
        .ok_or_else(|| "Opus 输出缓冲区越界".to_string())?;
    if remaining == 0 {
        return Err("Opus 输出缓冲区不足".into());
    }
    let room = remaining.min(MAX_PACKET_SAMPLES);
    decoder
        .decode_s16(packet, room, &mut output[total..])
        .map_err(|err| format!("Opus 解码失败：{err}"))
}

fn read_u16(data: &[u8]) -> Option<(u16, &[u8])> {
    let head = data.get(..2)?;
    let rest = data.get(2..)?;
    let bytes = <[u8; 2]>::try_from(head).ok()?;
    Some((u16::from_le_bytes(bytes), rest))
}

fn record_tick(out: &mut VoiceExtraction, tick: i32) {
    out.voice_tick_min = Some(out.voice_tick_min.map_or(tick, |old| old.min(tick)));
    out.voice_tick_max = Some(out.voice_tick_max.map_or(tick, |old| old.max(tick)));
}

/// Test/helper: build a SteamVoiceData payload with CRC and optional sample-rate packet.
pub fn encode_steam_voice_payload(
    steam_id: u64,
    sample_rate: u16,
    opus_packets: &[&[u8]],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&steam_id.to_le_bytes());
    out.push(11);
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.push(6);
    let mut inner = Vec::new();
    for packet in opus_packets {
        inner.extend_from_slice(&(packet.len() as u16).to_le_bytes());
        inner.extend_from_slice(&0u16.to_le_bytes());
        inner.extend_from_slice(packet);
    }
    out.extend_from_slice(&(inner.len() as u16).to_le_bytes());
    out.extend_from_slice(&inner);
    let crc = crc32b(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

fn crc32b(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (-((crc & 1) as i32)) as u32;
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use opus_pure::{Application, OpusEncoder};
    use std::path::PathBuf;

    #[test]
    fn steam_payload_crc_and_packet_parse() {
        let payload = encode_steam_voice_payload(76561198000000001, 24_000, &[]);
        let data = SteamVoiceData::new(&payload).unwrap();
        assert_eq!(data.steam_id, 76561198000000001);
        let mut packet_count = 0;
        for packet in data.packets() {
            assert!(packet.is_ok());
            packet_count += 1;
        }
        assert_eq!(packet_count, 2);
        let mut bad = payload;
        bad[0] ^= 0xff;
        assert!(SteamVoiceData::new(&bad).is_err());
    }

    #[test]
    fn packets_join_into_speech_until_a_pause() {
        let packet = |tick, who, value: f32| VoiceClip {
            tick,
            player: PlayerId::canonical(Some(who), None),
            sample_rate: 1_000,
            samples: vec![value; 10].into(),
        };
        // 10 ms packets at 64 ticks/s: three in two ticks, a one second pause, one more.
        let clips = [
            packet(100, 1, 0.1),
            packet(100, 2, 0.9),
            packet(100, 1, 0.2),
            packet(101, 1, 0.3),
            packet(166, 1, 0.4),
        ];
        let joined = join_voice_clips(&clips, 64.0, 0.25, 4.0);
        let got: Vec<_> = joined
            .iter()
            .filter(|clip| clip.player == clips[0].player)
            .map(|clip| (clip.tick, clip.samples.len()))
            .collect();
        assert_eq!(got, [(100, 30), (166, 10)]);
        assert_eq!(joined.len(), 3);
        assert_eq!(join_voice_clips(&clips, 64.0, 0.25, 0.015).len(), 4);
    }

    #[test]
    fn missing_demo_is_diagnostic_and_zero() {
        let path = std::env::temp_dir().join(format!("otto-missing-{}.dem", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let out = extract_voice_clips(&path);
        assert_eq!(out.voice_packets, 0);
        assert!(!out.diagnostics.is_empty());
    }

    #[test]
    fn steam_voice_decoder_handles_sample_rate_packet() {
        let payload = encode_steam_voice_payload(76561198000000002, 48_000, &[]);
        let data = SteamVoiceData::new(&payload).unwrap();
        let mut decoder = SteamVoiceDecoder::new();
        let mut pcm = vec![0i16; 4096];
        let count = decoder.decode(data, &mut pcm).unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn player_identity_is_stable_for_mute_keys() {
        let a = PlayerId::canonical(Some(123), None);
        let b = PlayerId::canonical(Some(123), Some(4));
        assert_eq!(a.display_key(), b.display_key());
        let _ = PathBuf::new();
    }

    #[test]
    fn opus_decoder_accepts_raw_frame() {
        let mut encoder = OpusEncoder::new(48_000, 1, Application::Voip).expect("encoder");
        let input = vec![0i16; 960];
        let mut packet = vec![0u8; 4000];
        let len = encoder
            .encode_s16(&input, 960, &mut packet)
            .expect("encode");
        let mut decoder = OpusDecoder::new(48_000, 1).expect("decoder");
        let mut pcm = vec![0i16; MAX_PACKET_SAMPLES];
        let count = decoder
            .decode_s16(&packet[..len], MAX_PACKET_SAMPLES, &mut pcm)
            .expect("decode");
        assert!(count > 0);
    }
}
