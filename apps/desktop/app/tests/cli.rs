use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_giligili")
}

fn run(config_home: &Path, extra_path: Option<&Path>, envs: &[(&str, &str)], args: &[&str]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.env("XDG_CONFIG_HOME", config_home)
        .env("HOME", config_home)
        .env_remove("GILIGILI_MODE")
        .env_remove("SSH_CONNECTION")
        .env_remove("SSH_CLIENT")
        .env_remove("SSH_TTY");
    if let Some(dir) = extra_path {
        cmd.env("PATH", dir);
    } else {
        cmd.env("PATH", "");
    }
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.args(args);
    match cmd.output() {
        Ok(output) => output,
        Err(error) => {
            assert!(error.to_string().is_empty(), "failed to execute giligili: {error}");
            unreachable!()
        }
    }
}

#[test]
fn prints_help_and_version_cleanly() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    for args in [
        &["--help"][..],
        &["-h"][..],
        &["gui", "--help"][..],
        &["tui", "--help"][..],
        &["web", "--help"][..],
        &["default", "--help"][..],
        &["--version"][..],
        &["-V"][..],
    ] {
        let out = run(dir.path(), None, &[], args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(!out.stdout.is_empty(), "{args:?} produced empty stdout");
    }
    let root = run(dir.path(), None, &[], &["--help"]);
    let text = String::from_utf8(root.stdout)?;
    assert!(text.contains("gili gui"));
    assert!(text.contains("gili tui"));
    assert!(text.contains("gili web"));
    assert!(text.contains("gili default"));
    Ok(())
}

#[test]
fn default_command_reads_writes_and_resets_mode() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;

    let initial = run(dir.path(), None, &[("DISPLAY", ":0")], &["default"]);
    assert!(initial.status.success());
    let initial_text = String::from_utf8(initial.stdout)?;
    assert!(initial_text.contains("auto"));

    let set_tui = run(dir.path(), None, &[], &["default", "tui"]);
    assert!(set_tui.status.success());
    assert!(String::from_utf8(set_tui.stdout)?.contains("tui"));

    let show_tui = run(dir.path(), None, &[], &["default"]);
    assert!(show_tui.status.success());
    assert!(String::from_utf8(show_tui.stdout)?.starts_with("tui"));

    let env_show = run(dir.path(), None, &[("GILIGILI_MODE", "web")], &["default"]);
    assert!(env_show.status.success());
    assert!(String::from_utf8(env_show.stdout)?.contains("GILIGILI_MODE=web"));

    let reset = run(dir.path(), None, &[], &["default", "--reset"]);
    assert!(reset.status.success());
    let after_reset = run(dir.path(), None, &[("DISPLAY", ":0")], &["default"]);
    assert!(String::from_utf8(after_reset.stdout)?.contains("auto"));

    let set_web = run(dir.path(), None, &[], &["default", "web"]);
    assert!(set_web.status.success());
    let reset_auto = run(dir.path(), None, &[], &["default", "auto"]);
    assert!(reset_auto.status.success());
    let after_auto = run(dir.path(), None, &[("DISPLAY", ":0")], &["default"]);
    assert!(String::from_utf8(after_auto.stdout)?.contains("auto"));

    let invalid = run(dir.path(), None, &[], &["default", "invalid"]);
    assert!(!invalid.status.success());
    Ok(())
}

#[test]
fn validates_targets_and_environment_errors() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;

    let missing_file =
        run(dir.path(), None, &[("DISPLAY", ":0")], &["gui", "./does-not-exist-video.mp4"]);
    assert!(!missing_file.status.success());
    assert!(String::from_utf8(missing_file.stderr)?.contains("找不到本地文件"));

    let bad_url = run(
        dir.path(),
        None,
        &[("DISPLAY", ":0")],
        &["gui", "https://example.com/not-bilibili"],
    );
    assert!(!bad_url.status.success());
    assert!(String::from_utf8(bad_url.stderr)?.contains("不支持的链接"));

    let no_gui = run(
        dir.path(),
        None,
        &[("DISPLAY", ""), ("WAYLAND_DISPLAY", ""), ("SSH_CONNECTION", "1 2 3 4")],
        &["gui"],
    );
    assert!(!no_gui.status.success());
    assert!(String::from_utf8(no_gui.stderr)?.contains("gili tui"));

    let bad_env = run(dir.path(), None, &[("GILIGILI_MODE", "nope")], &[]);
    assert!(!bad_env.status.success());
    assert!(String::from_utf8(bad_env.stderr)?.contains("GILIGILI_MODE"));

    Ok(())
}

#[cfg(unix)]
#[test]
fn ignores_unmanaged_binaries_on_path() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir()?;
    for (mode, label) in [("web", "网页版"), ("tui", "终端版")] {
        let path = dir.path().join(format!("giligili-{mode}"));
        fs::write(&path, "#!/bin/sh\nexit 0\n")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        let out = run(dir.path(), Some(dir.path()), &[], &[mode]);
        assert!(!out.status.success());
        assert!(String::from_utf8(out.stderr)?.contains(&format!("未配置{label}组件")));
    }
    Ok(())
}
