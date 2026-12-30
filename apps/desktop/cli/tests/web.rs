#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn source_web_forwards_options_and_resolves_launch_targets() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let cargo = dir.path().join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
case "$3" in */apps/web/server/Cargo.toml) ;; *) exit 1 ;; esac
while [ "$1" != "--" ]; do shift; done
shift
printf '%s\n' "$@"
"#,
    )?;
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755))?;
    let run = |envs: &[(&str, &str)], args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gili"))
            .env("CARGO", &cargo)
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env_remove("GILIGILI_MODE")
            .envs(envs.iter().copied())
            .args(args)
            .output()
    };

    let out = run(
        &[],
        &[
            "web",
            "--host",
            "0.0.0.0",
            "--port",
            "9123",
            "--no-open",
            "BV1GJ411x7h7",
        ],
    )?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<String> = String::from_utf8(out.stdout)?.lines().map(str::to_owned).collect();
    assert_eq!(
        lines,
        vec![
            "--host",
            "0.0.0.0",
            "--port",
            "9123",
            "--no-open",
            "--",
            "https://www.bilibili.com/video/BV1GJ411x7h7",
        ]
    );

    let escaped = run(&[("GILIGILI_MODE", "web")], &["--", "web"])?;
    assert!(escaped.status.success(), "{}", String::from_utf8_lossy(&escaped.stderr));
    let escaped_lines: Vec<String> = std::str::from_utf8(&escaped.stdout)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        escaped_lines,
        vec![
            "--host",
            "127.0.0.1",
            "--port",
            "8787",
            "--",
            "https://search.bilibili.com/all?keyword=web",
        ]
    );

    let set_web = run(&[], &["default", "web"])?;
    assert!(set_web.status.success());
    let saved = run(&[], &["--", "web"])?;
    assert!(saved.status.success());
    assert_eq!(saved.stdout, escaped.stdout);

    let local_video = dir.path().join("clip.mp4");
    fs::write(&local_video, b"mp4")?;
    let local_in_web = run(&[], &["web", &local_video.to_string_lossy()])?;
    assert!(!local_in_web.status.success());
    assert!(String::from_utf8(local_in_web.stderr)?.contains("本地文件路径"));

    Ok(())
}
