//! Exports clips from the command line, without a window. See `USAGE`.

use demosight_app::clip_export::{ClipProgress, ClipRequest, ClipSession, moments_of};
use demosight_clip::moments::Timing;
use demosight_clip::{ClipCamera, ClipPlan, ClipSegment, VideoQuality};
use demosight_demo::DemoDocument;
use demosight_domain::{DemoEvent, PlayerId};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "\
用法：demosight-clip <命令> --demo <文件> [选项]

命令
  list                     列出每次击杀：回合、tick、击杀者、阵亡者、武器
  kills --player <名字>    这名选手的击杀，可用 --round 只选一个回合
  death --player <名字> --round <回合>
                           这名选手的一次死亡，再从击杀者的视角慢放一遍
  range --player <名字> --from <tick> --to <tick>
                           任意一段

选项
  --out <文件>             默认 clip.mp4
  --size <宽>x<高>         默认 1920x1080
  --fps <帧率>             默认 60
  --quality small|good|best
  --max-mb <大小>          文件不超过这个大小，必要时降低清晰度或缩小画面
  --speed <倍速>           只用于 range，默认 1
  --one-side               death 不加击杀者的视角
  --follow                 从选手身后看，而不是第一人称
  --no-overlay             不画准星、名字和击杀信息
  --no-sound
  --without-map            没有 CS2 地图也导出，只用来测试";

struct Options {
    command: String,
    values: Vec<(String, String)>,
    flags: Vec<String>,
}

const FLAGS: [&str; 5] = [
    "--one-side",
    "--follow",
    "--no-overlay",
    "--no-sound",
    "--without-map",
];

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            command: args.next().ok_or("缺少命令")?,
            values: Vec::new(),
            flags: Vec::new(),
        };
        while let Some(name) = args.next() {
            if FLAGS.contains(&name.as_str()) {
                options.flags.push(name);
            } else if name.starts_with("--") {
                let value = args.next().ok_or(format!("{name} 缺少值"))?;
                options.values.push((name, value));
            } else {
                return Err(format!("不认识的参数 {name}"));
            }
        }
        Ok(options)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|name| name == flag)
    }

    fn get(&self, name: &str) -> Option<&str> {
        let found = self.values.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.as_str())
    }

    fn need(&self, name: &str) -> Result<&str, String> {
        self.get(name).ok_or(format!("缺少 {name}"))
    }

    fn number<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>, String> {
        self.get(name)
            .map(|text| text.parse().map_err(|_| format!("{name} 不是数字：{text}")))
            .transpose()
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let options =
        Options::parse(std::env::args().skip(1)).map_err(|error| format!("{error}\n\n{USAGE}"))?;
    let demo = PathBuf::from(options.need("--demo")?);
    if options.command == "list" {
        let document = DemoDocument::open(&demo).map_err(|error| error.to_string())?;
        list(&document);
        return Ok(());
    }
    // Mistakes in the options should not cost the time to load a map.
    let size = options.get("--size").unwrap_or("1920x1080");
    let size = size
        .split_once('x')
        .and_then(|(width, height)| Some([width.parse().ok()?, height.parse().ok()?]))
        .ok_or(format!("--size 应写成 1920x1080：{size}"))?;
    let quality = match options.get("--quality").unwrap_or("good") {
        "small" => VideoQuality::Small,
        "good" => VideoQuality::Good,
        "best" => VideoQuality::Best,
        other => return Err(format!("不认识的清晰度 {other}")),
    };
    let fps = options.number("--fps")?.unwrap_or(60);
    let max_megabytes: Option<f64> = options.number("--max-mb")?;

    let started = Instant::now();
    let mut keep_going = |_| true;
    let mut session = ClipSession::open(&demo, !options.has("--without-map"), &mut keep_going)
        .map_err(|error| error.to_string())?;
    let loaded = started.elapsed();
    let document = session.document().ok_or("回放没有加载")?.clone();
    let mut segments = segments(&options, &document)?;
    if options.has("--follow") {
        for segment in &mut segments {
            segment.camera = ClipCamera::Follow;
        }
    }
    let tick_rate = moments_of(&document).tick_rate;
    let request = ClipRequest {
        plan: ClipPlan::new(segments, tick_rate, fps).map_err(|error| error.to_string())?,
        size,
        quality,
        max_bytes: max_megabytes.map(|size| (size * 1_000_000.0) as u64),
        overlay: !options.has("--no-overlay"),
        sound: !options.has("--no-sound"),
        output: PathBuf::from(options.get("--out").unwrap_or("clip.mp4")),
    };
    println!(
        "加载用了 {:.1} 秒，开始导出 {:.1} 秒的片段",
        loaded.as_secs_f64(),
        request.plan.seconds()
    );
    let started = Instant::now();
    let mut shown = 0;
    let mut report = |progress| {
        if let ClipProgress::Rendering { done, total } = progress {
            let tenth = done * 10 / total;
            if tenth > shown {
                shown = tenth;
                println!("{}%", tenth * 10);
            }
        }
        true
    };
    let summary = session
        .export(&request, &mut report)
        .map_err(|error| error.to_string())?;
    println!(
        "{}：{}x{}，{:.1} 秒，{} 帧，{:.1} MB，导出用了 {:.1} 秒",
        summary.path.display(),
        summary.size[0],
        summary.size[1],
        summary.seconds,
        summary.frames,
        summary.bytes as f64 / 1e6,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn segments(options: &Options, document: &DemoDocument) -> Result<Vec<ClipSegment>, String> {
    let game = moments_of(document);
    let player = find_player(document, options.need("--player")?)?;
    let round: Option<i32> = options.number("--round")?;
    let in_round = |event: &DemoEvent| {
        round.is_none_or(|number| {
            let mut rounds = document.rounds().iter();
            rounds.any(|round| round.number == number && round.contains(event.tick))
        })
    };
    let segments = match options.command.as_str() {
        "kills" => {
            let mut kills = game.kills_by(&player);
            kills.retain(|kill| in_round(kill));
            game.kill_segments(&player, &kills, Timing::KILL)
        }
        "death" => {
            options.need("--round")?;
            let mut kills = document.kills().iter();
            kills
                .find(|kill| kill.target.as_ref() == Some(&player) && in_round(kill))
                .map(|death| game.death_segments(death, !options.has("--one-side")))
                .unwrap_or_default()
        }
        "range" => vec![ClipSegment {
            player,
            camera: ClipCamera::FirstPerson,
            start_tick: options.number("--from")?.ok_or("缺少 --from")?,
            end_tick: options.number("--to")?.ok_or("缺少 --to")?,
            speed: options.number("--speed")?.unwrap_or(1.0),
        }],
        other => return Err(format!("不认识的命令 {other}\n\n{USAGE}")),
    };
    if segments.is_empty() {
        return Err("没有找到符合条件的时刻".into());
    }
    Ok(segments)
}

fn find_player(document: &DemoDocument, name: &str) -> Result<PlayerId, String> {
    let players = document.players();
    let found = players.iter().find(|player| player.name == name);
    found.map(|player| player.id.clone()).ok_or_else(|| {
        let names: Vec<&str> = players.iter().map(|player| player.name.as_str()).collect();
        format!("没有选手 {name}。这场有：{}", names.join("、"))
    })
}

fn list(document: &DemoDocument) {
    for kill in document.kills() {
        let round = document
            .rounds()
            .iter()
            .find(|round| round.contains(kill.tick))
            .map_or("-".to_string(), |round| round.number.to_string());
        println!(
            "{round}\t{}\t{}\t{}\t{}",
            kill.tick.get(),
            kill.actor_name.as_deref().unwrap_or("-"),
            kill.target_name.as_deref().unwrap_or("-"),
            kill.weapon.as_deref().unwrap_or("-"),
        );
    }
}
