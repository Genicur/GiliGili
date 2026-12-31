use crate::{
    core::{read_command, sha256_file},
    report::perf::Special,
};
use anyhow::{Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn prepare(root: &Path, scenes: &[Special]) -> Result<PathBuf> {
    let dir = root.join("fixtures/special-v1");
    fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    if scenes.contains(&Special::MixedDanmaku) {
        let segment = dir.join("segment.pb");
        if !segment.is_file() || !dir.join("1080p60.xml").is_file() {
            let temp = tempfile::tempdir_in(&dir)?;
            read_command(
                Command::new("python3")
                    .args(["-c", include_str!("mixed.py")])
                    .current_dir(temp.path()),
            )?;
            for name in ["1080p60.xml", "segment.pb"] {
                fs::rename(temp.path().join(name), dir.join(name))?;
            }
        }
        ensure!(
            sha256_file(&segment)? == "1fd3b368f7338f16f6ab2fdd4552fe924516fccaaa92384fe0fbdfd3fe171462",
            "混合弹幕数据不匹配，请移除 {} 后重新生成",
            segment.display()
        );
        video(&dir, true)?;
    }
    if scenes.iter().any(|s| s.backend()) {
        video(&dir, false)?;
    }
    Ok(dir)
}

fn video(dir: &Path, mixed: bool) -> Result<()> {
    let path = dir.join(if mixed { "1080p60.mp4" } else { "720p30.mp4" });
    if path.is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir_in(dir)?;
    let ffmpeg = || {
        let mut cmd = Command::new("ffmpeg");
        cmd.current_dir(temp.path()).args(["-nostdin", "-loglevel", "error"]);
        cmd
    };
    let (source, seconds, gop, loops) = if mixed {
        ("testsrc2=size=1920x1080:rate=60", "5", "120", "39")
    } else {
        ("testsrc2=size=1280x720:rate=30", "2", "60", "7")
    };
    let mut cmd = ffmpeg();
    cmd.args([
        "-f", "lavfi", "-i", source, "-t", seconds, "-c:v", "libx264", "-preset", "veryfast",
        "-threads", "4", "-g", gop,
    ]);
    if mixed {
        cmd.args(["-crf", "21", "-pix_fmt", "yuv420p"]);
    }
    read_command(cmd.args([
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "clip.mp4",
    ]))?;
    read_command(ffmpeg().args([
        "-stream_loop",
        loops,
        "-i",
        "clip.mp4",
        "-c:v",
        "copy",
        "-movflags",
        "faststart",
        "out.mp4",
    ]))?;
    fs::rename(temp.path().join("out.mp4"), path)?;
    Ok(())
}
