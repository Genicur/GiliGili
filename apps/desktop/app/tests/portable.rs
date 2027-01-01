#![cfg(windows)]

use std::{env, fs, path::Path, process::Command};

use app_core::updates::PackageKind;
use platform::desktop::{
    links::{self, Startup},
    shortcut, video,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const CHILD: &str = "GILIGILI_PORTABLE_TEST";

fn launch(dir: &Path, mode: &str) -> TestResult {
    let exe = dir.join("giligili.exe");
    if !exe.exists() {
        fs::create_dir_all(dir)?;
        let test = env::current_exe()?;
        fs::hard_link(&test, &exe).or_else(|_| fs::copy(test, &exe).map(|_| ()))?;
        fs::write(dir.join("portable.flag"), [])?;
    }
    let status = Command::new(exe)
        .args(["--exact", std::thread::current().name().ok_or("missing test name")?])
        .env(CHILD, mode)
        .status()?;
    assert!(status.success(), "{mode} exited with {status}");
    Ok(())
}

#[test]
fn portable_copies_keep_independent_instances() -> TestResult {
    let Ok(mode) = env::var(CHILD) else {
        let temp = tempfile::tempdir()?;
        return launch(&temp.path().join("便携 A"), "first");
    };
    let root = platform::package::initialize_portable()?.ok_or("missing portable root")?;
    match (mode.as_str(), links::start_with_target(None)?) {
        ("repeat", Startup::Forwarded) | ("other", Startup::Primary { .. }) => Ok(()),
        ("first", Startup::Primary { activations, .. }) => {
            let dir = root.parent().ok_or("missing app directory")?;
            launch(dir, "repeat")?;
            assert!(activations.try_recv().is_ok());
            launch(&dir.with_file_name("便携 B"), "other")?;
            assert!(activations.is_empty());
            Ok(())
        }
        _ => Err(format!("unexpected instance for {mode}").into()),
    }
}

#[test]
fn portable_startup_isolated_from_installer() -> TestResult {
    if env::var_os(CHILD).is_none() {
        let temp = tempfile::tempdir()?;
        return launch(temp.path(), "portable");
    }
    let root = platform::package::initialize_portable()?.ok_or("missing portable root")?;
    assert_eq!(root, env::current_exe()?.with_file_name("userdata"));
    assert!(tempfile::NamedTempFile::new()?.path().starts_with(root.join("cache")));
    assert!(!shortcut::available());
    assert!(video::enabled().is_err());
    assert!(!platform::uninstall::Target::available());
    assert!(platform::updates::UpdateTarget::detect().is_none());
    let package = if cfg!(target_arch = "aarch64") {
        PackageKind::WindowsPortableArm64
    } else {
        PackageKind::WindowsPortableX64
    };
    assert_eq!(platform::updates::available_package(), Some(package));
    Ok(())
}
