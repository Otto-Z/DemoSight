use std::io::Cursor as IoCursor;

use super::convert::Content;
use super::format::{PixelFormat, Stored};
use super::ktx2::{self, Encoding};
use super::rgba;
use super::sheet::{self, Sheet};
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::resource::Resource;

const WHAT: &str = "vtex";
/// Largest side of a texture; the game's biggest is 4096.
const MAX_SIDE: u32 = 16384;
/// Most memory the decoded levels of one texture may take.
const MAX_BYTES: usize = 256 << 20;
/// Most extra data entries a header may list (the game's textures have up to three).
const MAX_EXTRAS: u32 = 16;
/// Flag of a cube map: every level holds six faces.
const CUBE_MAP: u16 = 0x10;
/// LZ4 expands a byte at most 255 times, so a level cannot be larger than this per stored byte.
const LZ4_RATIO: usize = 255;
const FACES: usize = 6;

const EXTRA_SHEET: u32 = 2;
const EXTRA_COMPRESSED_MIPS: u32 = 4;

/// A 3D volume texture read from a `vtex_c` (mip 0, block formats preserved untouched).
#[derive(Clone, Debug)]
pub struct VolumeTexture {
    /// Width of mip 0 in texels.
    pub width: u32,
    /// Height of mip 0 in texels.
    pub height: u32,
    /// Depth (number of stacked 2D slices) of mip 0.
    pub depth: u32,
    /// Stored pixel format.
    pub format: PixelFormat,
    /// Raw mip 0 texels (all `depth` slices concatenated).
    pub bytes: Vec<u8>,
}

/// A 2D texture of a `vtex_c`: its mip levels in the pixel format they are stored in (block
/// formats stay compressed).
#[derive(Clone, Debug)]
pub struct Texture {
    width: u32,
    height: u32,
    format: PixelFormat,
    /// Largest level first; level `i` is `max(1, size >> i)` texels square.
    mips: Vec<Vec<u8>>,
    /// The file's sprite sheet, if it has one.
    sheet: Option<Sheet>,
}

impl Texture {
    /// Reads the texture of a `vtex_c` file: its header, the levels after the resource's own
    /// blocks (the smallest first in the file), LZ4-compressed levels expanded. Cube maps,
    /// volumes and arrays are errors, so are JPEG-coded textures.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let data = resource
            .block(b"DATA")
            .ok_or_else(|| malformed(WHAT, "no DATA block"))?;
        let header = Header::parse(data)?;
        if header.cube {
            return Err(malformed(WHAT, "a cube map"));
        }
        let (stored, width, height) = (header.stored, header.width, header.height);
        let sizes = header.level_sizes()?;
        let raw = resource.trailing();
        let mips = if matches!(stored, Stored::Png) {
            vec![decode_png(raw, width, height)?]
        } else {
            header.read_levels(raw, &sizes)?
        };
        let mut texture = Self {
            width,
            height,
            format: stored.decoded(),
            mips,
            sheet: header.sheet,
        };
        match stored {
            Stored::Bgra8 => {
                for px in texture
                    .mips
                    .iter_mut()
                    .flat_map(|mip| mip.as_chunks_mut::<4>().0.iter_mut())
                {
                    px.swap(0, 2);
                }
            }
            Stored::Plain(PixelFormat::Bc3) => texture.decode_content(Content::of(&resource)?)?,
            _ => {}
        }
        Ok(texture)
    }

    /// The six faces of a cube map (+x, -x, +y, -y, +z, -z) of its largest level no wider than
    /// `max_side`, or of the smallest there is, each as a texture of that one level.
    pub fn parse_cube(bytes: &[u8], max_side: u32) -> Result<[Self; 6]> {
        let resource = Resource::parse(bytes)?;
        let data = resource
            .block(b"DATA")
            .ok_or_else(|| malformed(WHAT, "no DATA block"))?;
        let header = Header::parse(data)?;
        if !header.cube || header.width != header.height {
            return Err(malformed(WHAT, "not a cube map"));
        }
        let Stored::Plain(format) = header.stored else {
            return Err(malformed(WHAT, "a cube map of coded texels"));
        };
        let sizes = header.level_sizes()?;
        let level = (0..header.mips)
            .find(|level| header.width >> level <= max_side)
            .unwrap_or(header.mips - 1);
        let texels = header.read_level(resource.trailing(), &sizes, level)?;
        let side = (header.width >> level).max(1);
        let face = sizes[level] / FACES;
        Ok(std::array::from_fn(|i| Self {
            width: side,
            height: side,
            format,
            mips: vec![texels[i * face..(i + 1) * face].to_vec()],
            sheet: None,
        }))
    }

    /// Reads one slice of a 2D texture array (or a plain 2D texture when `slice == 0`), picking
    /// the largest mip level no wider or taller than `max_side` (or mip 0 when `max_side == 0`).
    /// Block formats stay compressed so the GPU can sample them directly.
    pub fn parse_array_slice(bytes: &[u8], slice: usize, max_side: u32) -> Result<Self> {
        let resource = Resource::parse(bytes)?;
        let data = resource
            .block(b"DATA")
            .ok_or_else(|| malformed(WHAT, "no DATA block"))?;
        let header = Header::parse_with_flags(data, true, false)?;
        if header.cube {
            return Err(malformed(WHAT, "a cube map"));
        }
        if slice >= header.depth {
            return Err(malformed(
                WHAT,
                format!("slice {slice} out of range ({})", header.depth),
            ));
        }
        let Stored::Plain(format) = header.stored else {
            return Err(malformed(WHAT, "an array texture of coded texels"));
        };
        let sizes = header.level_sizes()?;
        let level = if max_side == 0 {
            0
        } else {
            (0..header.mips)
                .find(|&level| {
                    (header.width >> level).max(1) <= max_side
                        && (header.height >> level).max(1) <= max_side
                })
                .unwrap_or(header.mips - 1)
        };
        let texels = header.read_level(resource.trailing(), &sizes, level)?;
        let width = (header.width >> level).max(1);
        let height = (header.height >> level).max(1);
        let slice_size = sizes[level] / header.depth;
        let start = slice * slice_size;
        let end = start + slice_size;
        let slice_bytes = texels
            .get(start..end)
            .ok_or_else(|| malformed(WHAT, "array slice runs past level"))?
            .to_vec();
        Ok(Self {
            width,
            height,
            format,
            mips: vec![slice_bytes],
            sheet: None,
        })
    }

    /// Reads mip 0 of a 3D volume `vtex_c` (`flags & 0x20`). Block formats stay compressed so the
    /// GPU can upload them directly as a `D2Array` or `D3` texture.
    pub fn parse_volume(bytes: &[u8]) -> Result<VolumeTexture> {
        let resource = Resource::parse(bytes)?;
        let data = resource
            .block(b"DATA")
            .ok_or_else(|| malformed(WHAT, "no DATA block"))?;
        let header = Header::parse_with_flags(data, false, true)?;
        if header.cube {
            return Err(malformed(WHAT, "a cube map"));
        }
        let Stored::Plain(format) = header.stored else {
            return Err(malformed(WHAT, "a volume texture of coded texels"));
        };
        let sizes = header.level_sizes()?;
        let texels = header.read_level(resource.trailing(), &sizes, 0)?;
        Ok(VolumeTexture {
            width: header.width,
            height: header.height,
            depth: header.depth as u32,
            format,
            bytes: texels,
        })
    }

    /// Decodes DXT5 levels that hold a normal or a YCoCg image to RGBA8.
    fn decode_content(&mut self, content: Content) -> Result<()> {
        if content == Content::Colour {
            return Ok(());
        }
        // DXT5 takes a byte a texel, RGBA8 four: a texture within the cap as stored may not be.
        let mut total = 0usize;
        for level in 0..self.mips.len() {
            let (w, h) = ((self.width >> level).max(1), (self.height >> level).max(1));
            total = total.saturating_add(rgba8_size(w, h)?);
        }
        if total > MAX_BYTES {
            return Err(malformed(
                WHAT,
                format!("decodes to more than {MAX_BYTES} bytes"),
            ));
        }
        for (level, mip) in self.mips.iter_mut().enumerate() {
            let (w, h) = ((self.width >> level).max(1), (self.height >> level).max(1));
            *mip = content.decode_bc3(mip, w, h)?;
        }
        self.format = PixelFormat::Rgba8;
        Ok(())
    }

    /// Width of the largest level, in texels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height of the largest level, in texels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// How the texels are stored.
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// The mip levels, largest first.
    pub fn mips(&self) -> &[Vec<u8>] {
        &self.mips
    }

    /// Whether the file is a sprite sheet.
    pub fn is_sheet(&self) -> bool {
        self.rect().is_some()
    }

    /// The file's sprite sheet: its sequences and their frames, if it has one.
    pub fn sheet(&self) -> Option<&Sheet> {
        self.sheet.as_ref()
    }

    /// The first frame of the sprite sheet, `[u0, v0, u1, v1]` in 0..1, if it has one.
    fn rect(&self) -> Option<[f32; 4]> {
        self.sheet.as_ref()?.first_rect()
    }

    /// Where the first frame sits in a sprite sheet: the texels `[x0, y0, x1, y1]` of the first
    /// sequence's first frame cropped to its content, widened to whole texels. Source2Viewer
    /// exports exactly these.
    pub fn first_frame_rect(&self) -> Option<[u32; 4]> {
        let rect = self.rect()?;
        let low = |u: f32, side: u32| (u.clamp(0.0, 1.0) * side as f32).floor() as u32;
        let high = |u: f32, side: u32| (u.clamp(0.0, 1.0) * side as f32).ceil() as u32;
        Some([
            low(rect[0], self.width),
            low(rect[1], self.height),
            high(rect[2], self.width),
            high(rect[3], self.height),
        ])
    }

    /// The first frame of a sprite sheet ([`first_frame_rect`](Self::first_frame_rect)), cut out
    /// of every level it lines up with. Block formats stay compressed, so the cut starts at the
    /// block border before the frame (up to three texels more on the left and top); levels the
    /// frame does not line up with are dropped. A texture that is no sheet comes back whole.
    pub fn first_frame(&self) -> Self {
        let Some([fx0, fy0, x1, y1]) = self.first_frame_rect() else {
            return self.clone();
        };
        let (bw, bh, _) = self.format.block();
        let (x0, y0) = (fx0 / bw * bw, fy0 / bh * bh);
        if x1 <= x0 || y1 <= y0 {
            return Self {
                sheet: None,
                ..self.clone()
            };
        }
        let mut mips = Vec::new();
        for (level, mip) in self.mips.iter().enumerate() {
            let mask = (1u32 << level) - 1;
            let aligned = [x0, y0, x1, y1].iter().all(|v| v & mask == 0);
            let (lx0, ly0) = (x0 >> level, y0 >> level);
            let (lx1, ly1) = (x1 >> level, y1 >> level);
            if !aligned || lx0 % bw != 0 || ly0 % bh != 0 || lx1 == lx0 || ly1 == ly0 {
                break;
            }
            let side = (self.width >> level).max(1);
            mips.push(self.cut(mip, side, [lx0, ly0, lx1, ly1]));
        }
        Self {
            width: x1 - x0,
            height: y1 - y0,
            format: self.format,
            mips,
            sheet: None,
        }
    }

    /// The blocks of `rect` (`[x0, y0, x1, y1]` texels, `x0` and `y0` on block borders) out of a
    /// level `side` texels wide.
    fn cut(&self, level: &[u8], side: u32, rect: [u32; 4]) -> Vec<u8> {
        let (bw, bh, bytes) = self.format.block();
        let stride = side.div_ceil(bw) as usize * bytes;
        let (from, to) = ((rect[0] / bw) as usize, rect[2].div_ceil(bw) as usize);
        let rows = rect[1] / bh..rect[3].div_ceil(bh);
        let mut out = Vec::with_capacity(rows.len() * (to - from) * bytes);
        for row in rows {
            let start = row as usize * stride;
            out.extend_from_slice(&level[start + from * bytes..start + to * bytes]);
        }
        out
    }

    /// A texture of RGBA8 `pixels` (rows from the top, 4 bytes each) and a single level, for
    /// images made from others: it writes as KTX2 or PNG like a decoded one.
    pub fn from_rgba8(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self> {
        let size = PixelFormat::Rgba8.level_size(width, height);
        if width == 0
            || height == 0
            || width > MAX_SIDE
            || height > MAX_SIDE
            || size != Some(pixels.len())
        {
            return Err(malformed(
                WHAT,
                format!(
                    "{} bytes are not {width} x {height} RGBA8 pixels",
                    pixels.len()
                ),
            ));
        }
        Ok(Self {
            width,
            height,
            format: PixelFormat::Rgba8,
            mips: vec![pixels],
            sheet: None,
        })
    }

    /// A texture of RGBA8 mip `levels` (largest first, `max(1, size >> i)` texels a side), for
    /// images made level by level from others.
    pub fn from_rgba8_levels(width: u32, height: u32, levels: Vec<Vec<u8>>) -> Result<Self> {
        let mut texture =
            Self::from_rgba8(width, height, levels.first().cloned().unwrap_or_default())?;
        for (level, pixels) in levels.into_iter().enumerate().skip(1) {
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            if PixelFormat::Rgba8.level_size(w, h) != Some(pixels.len()) {
                return Err(malformed(
                    WHAT,
                    format!("level {level} is not {w} x {h} RGBA8"),
                ));
            }
            texture.mips.push(pixels);
        }
        Ok(texture)
    }

    /// Every level as RGBA8 pixels (see [`to_rgba8`](Self::to_rgba8)), largest first.
    pub fn levels_rgba8(&self) -> Result<Vec<Vec<u8>>> {
        rgba8_size(self.width, self.height)?;
        self.mips
            .iter()
            .enumerate()
            .map(|(level, mip)| {
                let (w, h) = ((self.width >> level).max(1), (self.height >> level).max(1));
                rgba::decode(self.format, mip, w, h)
            })
            .collect()
    }

    /// Whether a GPU samples the texture as it is stored: a block format of the desktop's (BC1
    /// to BC7) whose largest level is whole blocks, or plain channels.
    pub fn gpu_ready(&self) -> bool {
        let (bw, bh, _) = self.format.block();
        let blocks_whole = self.width.is_multiple_of(bw) && self.height.is_multiple_of(bh);
        match self.format {
            PixelFormat::Etc2Rgb
            | PixelFormat::Etc2Rgba
            | PixelFormat::EacR11
            | PixelFormat::EacRg11 => false,
            _ => blocks_whole,
        }
    }

    /// The texture with every mip level down to 1 x 1: an RGBA8 texture of a single level (a PNG
    /// the game stores, or an image made from others) gets the rest by halving it with a 2 x 2
    /// box, sRGB colours averaged as light. Others come back as they are.
    pub fn with_mips(mut self, encoding: Encoding) -> Self {
        if self.format != PixelFormat::Rgba8 || self.mips.len() != 1 {
            return self;
        }
        let (mut w, mut h) = (self.width, self.height);
        while w > 1 || h > 1 {
            let half = rgba::halve(
                &self.mips[self.mips.len() - 1],
                w,
                h,
                encoding == Encoding::Srgb,
            );
            (w, h) = ((w / 2).max(1), (h / 2).max(1));
            self.mips.push(half);
        }
        self
    }

    /// An RGBA8 texture's levels block-compressed to `format` (BC1, BC3, BC4 or BC5): images made
    /// from Dota's textures (packed channels, decoded normals) reach the GPU compressed as the
    /// textures Dota stores do. Colours are fitted by their perceived brightness with
    /// `Encoding::Srgb`, every channel alike otherwise. Other textures and formats are errors.
    #[cfg(feature = "encode")]
    pub fn compressed(&self, format: PixelFormat, encoding: Encoding) -> Result<Self> {
        let target = match format {
            PixelFormat::Bc1 => texpresso::Format::Bc1,
            PixelFormat::Bc3 => texpresso::Format::Bc3,
            PixelFormat::Bc4 => texpresso::Format::Bc4,
            PixelFormat::Bc5 => texpresso::Format::Bc5,
            other => return Err(malformed(WHAT, format!("no compression to {other:?}"))),
        };
        if self.format != PixelFormat::Rgba8 {
            return Err(malformed(
                WHAT,
                format!("compressing {:?} texels", self.format),
            ));
        }
        let params = texpresso::Params {
            weights: match encoding {
                Encoding::Srgb => texpresso::COLOUR_WEIGHTS_PERCEPTUAL,
                Encoding::Linear => texpresso::COLOUR_WEIGHTS_UNIFORM,
            },
            ..texpresso::Params::default()
        };
        let mips = self
            .mips
            .iter()
            .enumerate()
            .map(|(level, pixels)| {
                let (w, h) = ((self.width >> level).max(1), (self.height >> level).max(1));
                let mut out = vec![0; target.compressed_size(w as usize, h as usize)];
                target.compress(pixels, w as usize, h as usize, params, &mut out);
                out
            })
            .collect();
        Ok(Self {
            format,
            mips,
            ..self.clone()
        })
    }

    /// A DXT5 texture's colour as BC1, its alpha dropped, block for block and exactly: a DXT5
    /// colour block always holds four colours, which BC1 reads only with its first endpoint the
    /// greater, so a block in the other order has its endpoints and indices swapped, and one of
    /// a single colour points every texel at it.
    pub fn bc3_colour_as_bc1(&self) -> Result<Self> {
        if self.format != PixelFormat::Bc3 {
            return Err(malformed(WHAT, format!("{:?} is not DXT5", self.format)));
        }
        let mips = self
            .mips
            .iter()
            .map(|level| {
                level
                    .as_chunks::<16>()
                    .0
                    .iter()
                    .map(dxt5_colour_as_bc1)
                    .collect::<Vec<_>>()
                    .concat()
            })
            .collect();
        Ok(Self {
            format: PixelFormat::Bc1,
            mips,
            ..self.clone()
        })
    }

    /// The largest level as RGBA8 pixels: plain RGBA8 as it is, BC1, BC3, BC4, BC5 and BC7
    /// decoded, BC6H as linear light cut off at 1; other formats are errors.
    pub fn to_rgba8(&self) -> Result<Vec<u8>> {
        rgba8_size(self.width, self.height)?;
        rgba::decode(self.format, &self.mips[0], self.width, self.height)
    }

    /// The largest level no wider or taller than `max_side`, or the smallest there is, as RGBA8
    /// pixels (see [`to_rgba8`](Self::to_rgba8)) with its width and height.
    pub fn rgba8_within(&self, max_side: u32) -> Result<(u32, u32, Vec<u8>)> {
        let size = |level: usize| ((self.width >> level).max(1), (self.height >> level).max(1));
        let level = (0..self.mips.len())
            .find(|&level| size(level).0.max(size(level).1) <= max_side)
            .unwrap_or(self.mips.len() - 1);
        let (width, height) = size(level);
        rgba8_size(width, height)?;
        let pixels = rgba::decode(self.format, &self.mips[level], width, height)?;
        Ok((width, height, pixels))
    }

    /// A PNG file of the largest level (see [`to_rgba8`](Self::to_rgba8)).
    pub fn to_png(&self) -> Result<Vec<u8>> {
        rgba::png(self.width, self.height, &self.to_rgba8()?)
    }

    /// A PNG file of the first frame of a sprite sheet cut exactly to its
    /// [`first_frame_rect`](Self::first_frame_rect), as Source2Viewer exports it (the whole
    /// texture when it is no sheet).
    pub fn first_frame_png(&self) -> Result<Vec<u8>> {
        let Some([fx0, fy0, x1, y1]) = self.first_frame_rect() else {
            return self.to_png();
        };
        if x1 <= fx0 || y1 <= fy0 {
            return self.to_png();
        }
        let frame = self.first_frame();
        let pixels = frame.to_rgba8()?;
        // The frame is cut on block borders: up to three texels more on the left and top.
        let (bw, bh, _) = self.format.block();
        let (dx, dy) = ((fx0 % bw) as usize, (fy0 % bh) as usize);
        let (w, h) = ((x1 - fx0) as usize, (y1 - fy0) as usize);
        let stride = frame.width as usize * 4;
        let mut out = Vec::with_capacity(w * h * 4);
        for row in pixels.chunks_exact(stride).skip(dy).take(h) {
            out.extend_from_slice(&row[dx * 4..(dx + w) * 4]);
        }
        rgba::png(w as u32, h as u32, &out)
    }

    /// The KTX2 file of this texture. Block formats are written as they are; `encoding` says
    /// whether the colours are sRGB (see [`Encoding`]).
    pub fn to_ktx2(&self, encoding: Encoding) -> Vec<u8> {
        ktx2::write(self.width, self.height, self.format, encoding, &self.mips)
    }
}

/// The mip sizes a header lists as stored, and whether they are LZ4-compressed.
struct Compressed {
    lz4: bool,
    sizes: Vec<u32>,
}

struct Header {
    stored: Stored,
    cube: bool,
    volume: bool,
    width: u32,
    height: u32,
    depth: usize,
    mips: usize,
    compressed: Option<Compressed>,
    sheet: Option<Sheet>,
}

impl Header {
    fn parse(data: &[u8]) -> Result<Self> {
        Self::parse_with_flags(data, false, false)
    }

    fn parse_with_flags(data: &[u8], allow_array: bool, allow_volume: bool) -> Result<Self> {
        let mut c = Cursor::new(data, WHAT);
        let version = c.u16()?;
        if version != 1 {
            return Err(malformed(WHAT, format!("version {version}, expected 1")));
        }
        let flags = c.u16()?;
        let is_volume = flags & 0x20 != 0;
        let is_array = flags & 0x40 != 0;
        if (is_volume && !allow_volume) || (is_array && !allow_array) {
            return Err(malformed(WHAT, "a volume or array"));
        }
        c.take(16)?; // reflectivity
        let (width, height, depth) = (c.u16()?, c.u16()?, c.u16()?);
        let (format, mips) = (c.u8()?, c.u8()?);
        c.u32()?;
        let extras_at = c.pos() as u64;
        let extras_offset = c.u32()?;
        let extras = c.u32()?;
        if (!(allow_array || allow_volume) && depth > 1) || depth == 0 || width == 0 || height == 0
        {
            return Err(malformed(
                WHAT,
                format!("{width} x {height} x {depth} is not a 2D texture"),
            ));
        }
        let (width, height, depth) = (u32::from(width), u32::from(height), usize::from(depth));
        let longest = if is_volume {
            width.max(height).max(depth as u32)
        } else {
            width.max(height)
        };
        let (stored, mips) = (Stored::from_id(format)?, usize::from(mips));
        if longest > MAX_SIDE || mips == 0 || mips > (32 - longest.leading_zeros()) as usize {
            return Err(malformed(
                WHAT,
                format!("{mips} levels of {width} x {height} texels"),
            ));
        }
        let mut header = Self {
            stored,
            cube: flags & CUBE_MAP != 0,
            volume: is_volume,
            width,
            height,
            depth,
            mips,
            compressed: None,
            sheet: None,
        };
        header.read_extras(data, extras_at + u64::from(extras_offset), extras)?;
        Ok(header)
    }

    /// Reads the list of `count` extra data entries at `at`: (type, offset from the offset field,
    /// size).
    fn read_extras(&mut self, data: &[u8], at: u64, count: u32) -> Result<()> {
        if count > MAX_EXTRAS {
            return Err(malformed(WHAT, format!("{count} extra data entries")));
        }
        let start = usize::try_from(at).map_err(|_| malformed(WHAT, "extra data offset"))?;
        let mut list = Cursor::new(data.get(start..).unwrap_or_default(), WHAT);
        for _ in 0..count {
            let (kind, pos) = (list.u32()?, start + list.pos());
            let (offset, size) = (list.u32()? as usize, list.u32()? as usize);
            let from = pos
                .checked_add(offset)
                .ok_or_else(|| malformed(WHAT, "extra data offset"))?;
            let payload = if kind == EXTRA_COMPRESSED_MIPS {
                // The extra entry's `size` covers only the fixed 12-byte header. Valve's
                // compressed-mip reader then reads the mip size table that immediately follows
                // the entry inside the DATA block, so do not truncate at `size`.
                data.get(from..)
                    .ok_or_else(|| malformed(WHAT, "compressed mip data runs past the end"))?
            } else {
                data.get(
                    from..from
                        .checked_add(size)
                        .ok_or_else(|| malformed(WHAT, "extra data size overflow"))?,
                )
                .ok_or_else(|| malformed(WHAT, "extra data runs past the end"))?
            };
            match kind {
                EXTRA_SHEET => self.sheet = sheet::read(payload)?,
                EXTRA_COMPRESSED_MIPS => self.compressed = Some(self.compressed_mips(payload)?),
                _ => {}
            }
        }
        Ok(())
    }

    /// The payload of the compressed mip sizes entry: whether they are compressed, the offset of
    /// the sizes (always 8), their count and the sizes, one per level.
    fn compressed_mips(&self, payload: &[u8]) -> Result<Compressed> {
        let mut c = Cursor::new(payload, WHAT);
        let lz4 = match c.u32()? {
            0 => false,
            1 => true,
            other => return Err(malformed(WHAT, format!("compressed mips flag {other}"))),
        };
        let offset = c.u32()?;
        let count = c.u32()? as usize;
        if offset != 8 || count < self.mips || c.remaining() / 4 < count {
            return Err(malformed(WHAT, "compressed mip sizes"));
        }
        let sizes = (0..count).map(|_| c.u32()).collect::<Result<_>>()?;
        Ok(Compressed { lz4, sizes })
    }

    /// The decoded size of every level, all faces/slices of it, largest first.
    fn level_sizes(&self) -> Result<Vec<usize>> {
        let format = self.stored.decoded();
        let mut total = 0usize;
        (0..self.mips)
            .map(|level| {
                let faces = if self.volume {
                    (self.depth >> level).max(1)
                } else if self.cube {
                    FACES
                } else {
                    self.depth
                };
                let size = format
                    .level_size((self.width >> level).max(1), (self.height >> level).max(1))
                    .and_then(|size| {
                        let size = size.checked_mul(faces)?;
                        total = total.checked_add(size)?;
                        (total <= MAX_BYTES).then_some(size)
                    });
                size.ok_or_else(|| {
                    malformed(WHAT, format!("decodes to more than {MAX_BYTES} bytes"))
                })
            })
            .collect()
    }

    /// The levels out of the bytes after the resource.
    fn read_levels(&self, raw: &[u8], sizes: &[usize]) -> Result<Vec<Vec<u8>>> {
        (0..self.mips)
            .map(|level| self.read_level(raw, sizes, level))
            .collect()
    }

    /// One level out of the bytes after the resource, which hold the smallest level first. Each
    /// is stored as listed in the compressed sizes entry, if any: LZ4 where that is smaller than
    /// the level itself.
    fn read_level(&self, raw: &[u8], sizes: &[usize], level: usize) -> Result<Vec<u8>> {
        let stored = |level: usize| match &self.compressed {
            Some(c) => c.sizes[level] as usize,
            None => sizes[level],
        };
        let (size, len) = (sizes[level], stored(level));
        let part = (level + 1..self.mips)
            .try_fold(0usize, |at, smaller| at.checked_add(stored(smaller)))
            .and_then(|at| raw.get(at..at.checked_add(len)?))
            .ok_or_else(|| malformed(WHAT, "level data runs past the end"))?;
        if len >= size {
            Ok(part[..size].to_vec())
        } else if self.compressed.as_ref().is_some_and(|c| c.lz4) && size / LZ4_RATIO <= len {
            let mut out = vec![0; size];
            lz4_flex::block::decompress_into(part, &mut out)
                .map_err(|e| malformed(WHAT, format!("level {level}: {e}")))?;
            Ok(out)
        } else {
            Err(malformed(
                WHAT,
                format!("level {level} has {len} of its {size} bytes"),
            ))
        }
    }
}

/// The bytes of a level `width` x `height` as RGBA8, refused past [`MAX_BYTES`].
fn rgba8_size(width: u32, height: u32) -> Result<usize> {
    PixelFormat::Rgba8
        .level_size(width, height)
        .filter(|&size| size <= MAX_BYTES)
        .ok_or_else(|| malformed(WHAT, format!("{width} x {height} RGBA8 is over the cap")))
}

/// The RGBA8 pixels of a PNG-coded level, which must be the texture's size.
fn decode_png(png: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let png_err = |e: png::DecodingError| malformed(WHAT, format!("png: {e}"));
    let mut decoder = png::Decoder::new(IoCursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(png_err)?;
    let info = reader.info();
    if (info.width, info.height) != (width, height) {
        return Err(malformed(
            WHAT,
            format!(
                "png of {} x {} in a {width} x {height} texture",
                info.width, info.height
            ),
        ));
    }
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| malformed(WHAT, "png size"))?
    ];
    let frame = reader.next_frame(&mut pixels).map_err(png_err)?;
    pixels.truncate(frame.buffer_size());
    let (colors, texels) = (frame.color_type, width as usize * height as usize);
    let rgba = match colors {
        png::ColorType::Rgba => pixels,
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err(malformed(WHAT, "png left indexed")),
    };
    if rgba.len() != texels * 4 {
        return Err(malformed(WHAT, "png pixels do not fill the texture"));
    }
    Ok(rgba)
}

/// The colour half of a DXT5 block as a BC1 block of the same four colours (see
/// [`Texture::bc3_colour_as_bc1`]).
fn dxt5_colour_as_bc1(block: &[u8; 16]) -> [u8; 8] {
    let colour = &block[8..];
    let (c0, c1) = (
        u16::from_le_bytes([colour[0], colour[1]]),
        u16::from_le_bytes([colour[2], colour[3]]),
    );
    let indices = u32::from_le_bytes([colour[4], colour[5], colour[6], colour[7]]);
    let (c0, c1, indices) = match c0.cmp(&c1) {
        std::cmp::Ordering::Greater => (c0, c1, indices),
        // Endpoints swapped: 0 and 1 trade places, so do the thirds (2 and 3).
        std::cmp::Ordering::Less => (c1, c0, indices ^ 0x5555_5555),
        // One colour: BC1 would read its fourth index as transparent black.
        std::cmp::Ordering::Equal => (c0, c1, 0),
    };
    let mut out = [0u8; 8];
    out[..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    out[4..].copy_from_slice(&indices.to_le_bytes());
    out
}
