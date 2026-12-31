mod fixtures;

use super::desktop;
use crate::{
    core::{
        app_version, git_commit,
        metrics::{self, Phase},
        now_timestamp, read_command, sha256_file, stderr_tail, validate_profile,
    },
    platform::{
        check_interrupted, install_interrupt_handler,
        macos::{self, Macos},
        wait_until,
    },
    report::perf::{self, PerfStore, Record, Report, Round, Special},
};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde_json::json;
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};

#[derive(Args)]
pub(super) struct Options {
    #[arg(
        long,
        value_enum,
        value_delimiter = ',',
        default_value = "mixed-danmaku,comments,sr-general,sr-anime",
        help = "只运行指定专项，弹幕每轮完整播放 200 秒"
    )]
    only: Vec<Special>,
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=100))]
    runs: u32,
    #[arg(long, default_value = perf::SPECIAL_PROFILE, help = "独立基线配置档")]
    profile: String,
    #[arg(long, help = "报告中的版本标记，默认读取工作区版本")]
    label: Option<String>,
}

fn check_power() -> Result<()> {
    let power = read_command(Command::new("/usr/bin/pmset").args(["-g", "batt"]))?;
    ensure!(
        power.lines().next().is_some_and(|line| line.contains("'AC Power'")),
        "专项对比需要接入电源"
    );
    Ok(())
}

impl Special {
    fn backend(self) -> bool {
        matches!(
            self,
            Self::SrGeneral | Self::SrAnime | Self::SrGeneralFast | Self::SrAnimeFast
        )
    }
}

pub(super) fn run(args: Options) -> Result<()> {
    let profile = validate_profile(&args.profile)?;
    let store = PerfStore::new("outputs/perf", false);
    let prior = store.load_baseline(profile)?;
    let version = args.label.unwrap_or_else(app_version);
    ensure!(!version.trim().is_empty(), "版本标记不能为空");
    let commit = git_commit()?;
    let time = now_timestamp();
    let path = store.history_path(profile, &time, metrics::unix_micros());
    let ui = args.only.iter().any(|s| !s.backend());
    check_power()?;
    if ui {
        desktop::check_desktop()?;
    }
    let env = Macos.snapshot();
    let worker = ui.then(desktop::build_worker).transpose()?;
    let backend = args
        .only
        .iter()
        .any(|s| s.backend())
        .then(|| {
            desktop::build_target(
                &["test", "-p", "media-mpv-desktop"],
                &["--lib", "--no-run", "--release", "--locked"],
                "media_mpv_desktop",
            )
        })
        .transpose()?;
    let fixtures = fixtures::prepare(&store.root, &args.only)?;
    let mut report = Report::new();
    install_interrupt_handler()?;
    eprintln!("专项历史报告 {}", path.display());
    for scene in args.only {
        let name = scene.name();
        if report.contains_key(name) {
            continue;
        }
        let mut conditions = json!({
            "fixture": 1, "power": "AC", "profile": "release", "sample_ms": 50,
            "environment": {
                "machine": env.machine, "chip": env.chip, "memory_bytes": env.memory_bytes,
                "os": env.os, "os_version": env.os_version,
            }
        });
        let binary = if scene.backend() {
            backend.as_ref()
        } else {
            conditions["window"] = json!([1120, 821]);
            conditions["refresh_hz"] = json!(env.primary_display.as_ref().and_then(|d| d.refresh_hz));
            worker.as_ref()
        }
        .context("未找到专项采样程序")?;
        let mut cmd = Command::new(&binary.0);
        cmd.env_remove("GILIGILI_PERF_DANMAKU")
            .env_remove("GILIGILI_PERF_VIDEO")
            .env("GILIGILI_PERF_WORKER", "1")
            .env("GILIGILI_PERF_SCENARIO", name);
        if scene.backend() {
            cmd.args([
                "--exact",
                "playback::tests::special::super_resolution",
                "--ignored",
                "--nocapture",
            ]);
        }
        if scene.backend() || scene == Special::MixedDanmaku {
            let video = fixtures.join(if scene.backend() {
                "720p30.mp4"
            } else {
                "1080p60.mp4"
            });
            let lib = std::env::var_os("GILIGILI_PATCHED_LIBMPV")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    "/Applications/GiliGili.app/Contents/Frameworks/libmpv.2.dylib".into()
                });
            conditions["sha256"] = json!(sha256_file(&video)?);
            conditions["libmpv_sha256"] = json!(sha256_file(&lib)?);
            cmd.env_remove("GILIGILI_TEST_STOCK_LIBMPV")
                .env("GILIGILI_PATCHED_LIBMPV", lib)
                .env("GILIGILI_PERF_VIDEO", video);
        }
        if scene == Special::MixedDanmaku {
            let segment = fixtures.join("segment.pb");
            conditions["segment_sha256"] = json!(sha256_file(&segment)?);
            cmd.env("GILIGILI_PERF_SEGMENT", segment);
        }
        let mut record = Record {
            version: version.clone(),
            commit: commit.clone(),
            time: time.clone(),
            conditions,
            rounds: vec![],
        };
        for n in 1..=args.runs {
            check_interrupted()?;
            eprintln!("{name} · {n}/{}", args.runs);
            let round = measure(&mut cmd, scene).with_context(|| format!("{name} 第 {n} 轮"))?;
            record.rounds.push(round);
        }
        perf::show(name, &record, prior.get(name))?;
        report.insert(name.into(), record);
        perf::validate_report(&report)?;
        perf::save(&path, &report)?;
    }
    perf::save(&store.latest_path(profile), &report)?;
    println!("已保存 {profile} · {}", path.display());
    Ok(())
}

fn measure(cmd: &mut Command, scene: Special) -> Result<Round> {
    check_power()?;
    if !scene.backend() {
        desktop::check_desktop()?;
    }
    let home = tempfile::tempdir()?;
    if scene == Special::MixedDanmaku {
        let config = home.path().join("Library/Application Support/giligili");
        fs::create_dir_all(&config)?;
        fs::write(
            config.join("settings.json"),
            serde_json::to_vec(&json!({
                "auto_check_updates":false,"watch_sync_enabled":false,"media":{"volume":{"level":0,"limit":100}},
                "danmaku":{"enabled":true,"area":100,"opacity":100,"font_size":21,"line_height":10,"massive":true,
                "fixed_to_scroll":false,"fixed_speed":true,"scroll_duration":30,"fixed_duration":20,"merge":false,
                "cloud_level":0,"blocked":[],"rules":[],"sync_rules":false,"avoid_subjects":false,"hover_actions":false}
            }))?,
        )?;
    }
    let log = home.path().join("events");
    let trace = home.path().join("trace");
    let mut child = cmd
        .env("HOME", home.path())
        .stdout(fs::File::create(&log)?)
        .stderr(fs::File::create(&trace)?)
        .spawn()?;
    let result = sample(&mut child, scene, &log);
    let _ = child.kill();
    let _ = child.wait();
    check_power()?;
    if !scene.backend() {
        desktop::check_desktop()?;
    }
    let round = result.with_context(|| format!("采样失败 {}", stderr_tail(&trace)))?;
    ensure!(
        !fs::read_to_string(trace)?.contains("开发版 libmpv 加载失败"),
        "指定的 libmpv 未加载"
    );
    Ok(round)
}

fn sample(child: &mut Child, scene: Special, log: &Path) -> Result<Round> {
    let root = macos::identity(i32::try_from(child.id())?).context("无法识别专项进程")?;
    let start = Instant::now();
    let timeout = Duration::from_secs(if scene == Special::MixedDanmaku { 245 } else { 50 });
    let mut round = Round::default();
    let mut next = start;
    let mut power_check = start + Duration::from_secs(30);
    let mut ended = false;
    let mut log = fs::File::open(log)?;
    let mut events = String::new();
    let poll = Duration::from_millis(if scene == Special::MixedDanmaku { 50 } else { 4 });
    loop {
        check_interrupted()?;
        if start.elapsed() > timeout {
            bail!("等待专项采样超时")
        }
        if Instant::now() >= power_check {
            check_power()?;
            power_check += Duration::from_secs(30);
        }
        let status = child.try_wait()?;
        log.read_to_string(&mut events)?;
        if let Some(exit) = status {
            ensure!(exit.success(), "专项进程异常退出 {exit}");
            break;
        }
        if !ended && events.contains("probe-sample-start") {
            ended = events.contains("probe-sample-end");
            if ended || Instant::now() >= next {
                let usage = macos::read_usage(root);
                if usage.user_cpu_ns.is_some() {
                    round.samples.push(metrics::sample(
                        start.elapsed(),
                        metrics::unix_micros(),
                        Phase::Steady,
                        vec![usage],
                        round.samples.last(),
                    ));
                }
                next = Instant::now() + Duration::from_millis(50);
            }
        }
        let now = Instant::now();
        let wake = now + poll;
        wait_until(if next > now { next.min(wake) } else { wake })?;
    }
    ensure!(
        events.contains("probe-sample-end") && round.samples.len() > 50,
        "采样窗口不完整"
    );
    round.values = desktop::find_probe_metrics(&events)?.context("缺少专项结果")?;
    let first = round.samples.first().context("缺少起始样本")?;
    let last = round.samples.last().context("缺少结束样本")?;
    let cpu = metrics::cpu_percent(first, last.elapsed_ms, &last.processes).context("缺少 CPU 采样")?;
    let elapsed = last.elapsed_ms - first.elapsed_ms;
    match scene {
        Special::MixedDanmaku => ensure!((elapsed - 180_000.).abs() < 1500., "弹幕采样时长异常"),
        Special::Comments | Special::HomeScroll => {}
        _ => ensure!((elapsed - 6000.).abs() < 500., "超分采样时长异常"),
    }
    let memory = metrics::memory_mb(&round.samples).context("缺少内存采样")?;
    let peak = round
        .samples
        .iter()
        .filter_map(|s| s.tree_footprint_bytes)
        .max()
        .context("缺少峰值内存")?;
    round.add("CPU %", cpu);
    round.add("Memory MB", memory);
    round.add("Peak MB", metrics::megabytes(peak));
    if !scene.backend() {
        let intervals = events
            .lines()
            .find_map(|s| s.strip_prefix("probe-intervals "))
            .context("缺少绘制间隔")?;
        let mut us: Vec<u64> = serde_json::from_str(intervals)?;
        if scene != Special::MixedDanmaku {
            ensure!(us.len() == 360, "滚动步数不匹配");
            let total = us.iter().sum::<u64>() as f64;
            ensure!((elapsed - total / 1000.).abs() < 150., "滚动采样时长异常");
            round.add("CPU ms/step", cpu * elapsed / 100. / 360.);
            round.add("Scroll FPS", 360e6 / total);
        }
        round.delays_us = us.clone();
        us.sort_unstable();
        ensure!(!us.is_empty(), "缺少绘制间隔");
        round.add("P95 ms", us[(us.len() * 95).div_ceil(100) - 1] as f64 / 1000.);
        round.add(
            "Over 25ms %",
            us.iter().filter(|&&n| n > 25000).count() as f64 * 100. / us.len() as f64,
        );
    }
    Ok(round)
}
