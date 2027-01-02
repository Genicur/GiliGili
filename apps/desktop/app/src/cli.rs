use std::{
    env, io,
    process::{Command, Stdio},
};

#[cfg(target_os = "linux")]
use std::io::IsTerminal;

use app_core::{
    cli::{Environment, LaunchMode, LaunchTarget},
    updates::{DownloadOutcome, Updates},
};
use giligili_cli::{Entry, Gui};

const DETACHED_ENV: &str = "GILIGILI_DETACHED";
const FOREGROUND_ENV: &str = "GILIGILI_FOREGROUND";
#[cfg(windows)]
const TERMINAL_ENV: &str = "GILIGILI_TERMINAL";

pub enum Outcome {
    Exit(i32),
    RunGui(Option<LaunchTarget>),
}

pub fn dispatch() -> Outcome {
    let entry = Entry::Desktop {
        attach_console,
        tui: option_env!("GILIGILI_TUI_COMPONENT").map(|_| tui as giligili_cli::Installer),
        web: option_env!("GILIGILI_WEB_COMPONENT").map(|_| web as giligili_cli::Installer),
    };
    match giligili_cli::dispatch(entry) {
        Ok(Some(Gui { target, environment })) => {
            launch_gui(target, environment.is_some_and(should_detach_gui))
        }
        Ok(None) => Outcome::Exit(0),
        Err(error) => {
            attach_console();
            eprintln!("{error}");
            Outcome::Exit(1)
        }
    }
}

fn tui() -> Result<Command, String> {
    let mut command = component(LaunchMode::Tui, option_env!("GILIGILI_TUI_COMPONENT"))?;
    if let Some(path) = media_mpv_desktop::bundled_library() {
        command.env("GILIGILI_BUNDLED_MPV", path);
    }
    Ok(command)
}

fn web() -> Result<Command, String> {
    component(LaunchMode::Web, option_env!("GILIGILI_WEB_COMPONENT"))
}

fn component(mode: LaunchMode, pin: Option<&str>) -> Result<Command, String> {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Settings {
        network: app_core::NetworkPrefs,
    }
    let root = storage::component_dir()?.join(mode.as_str());
    let path = desktop_components::ensure(&root, pin.ok_or("未配置组件")?, |asset, output| {
        let package = adapter::component_package(
            concat!("v", env!("CARGO_PKG_VERSION")),
            asset.name,
            asset.size,
            asset.sha256,
        )?;
        eprintln!("正在下载并验证{}组件…", mode.label());
        let settings = storage::settings::load::<Settings>().map_err(|_| "无法读取网络设置")?;
        let remote = adapter::connect(
            &settings.network,
            storage::cache::Cache::open_or_memory(settings.network.cache_max_bytes),
            adapter::MediaBudget::Compact,
            env!("CARGO_PKG_VERSION"),
        );
        match remote.download_update(&package, output, &root, &|| false, &mut |_| {})? {
            DownloadOutcome::Verified => Ok(()),
            DownloadOutcome::Cancelled => Err("组件下载已取消".into()),
        }
    })
    .map_err(|error| format!("无法准备{}组件：{error}。请重试或更新 GiliGili。", mode.label()))?;
    #[cfg(windows)]
    if let Some(root) = platform::package::portable_root() {
        let mut command = Command::new(path);
        command.env(storage::COMPONENT_PORTABLE_ROOT, root);
        return Ok(command);
    }
    Ok(Command::new(path))
}

fn launch_gui(target: Option<LaunchTarget>, detach: bool) -> Outcome {
    #[cfg(target_os = "macos")]
    if let Err(error) = platform::desktop::launchers::open_from_terminal(target.as_ref()) {
        eprintln!("无法打开 GiliGili：{error}");
        return Outcome::Exit(1);
    }

    if detach {
        match spawn_detached_gui(target.as_ref()) {
            Ok(()) => return Outcome::Exit(0),
            Err(error) => {
                attach_console();
                eprintln!("无法启动 GiliGili：{error}");
                return Outcome::Exit(1);
            }
        }
    }

    Outcome::RunGui(target)
}

fn spawn_detached_gui(target: Option<&LaunchTarget>) -> io::Result<()> {
    let executable = env::current_exe()?;
    let mut command = Command::new(executable);
    command.env(DETACHED_ENV, "1");
    #[cfg(windows)]
    command.env_remove(TERMINAL_ENV);
    giligili_cli::gui_args(&mut command, target);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    let _child = command.spawn()?;
    Ok(())
}

fn should_detach_gui(environment: Environment) -> bool {
    if env::var_os(DETACHED_ENV).is_some()
        || env::var_os(FOREGROUND_ENV).is_some()
        || env::var_os("GILIGILI_TRACE_STARTUP").is_some()
        || env::var_os("GILIGILI_PERF_WORKER").is_some()
    {
        return false;
    }

    #[cfg(target_os = "macos")]
    {
        let _ = environment;
        false
    }

    #[cfg(windows)]
    {
        env::var_os(TERMINAL_ENV).is_some() || environment.is_tty
    }

    #[cfg(target_os = "linux")]
    {
        !cfg!(debug_assertions) && (environment.is_tty || io::stdout().is_terminal())
    }
}

fn attach_console() {
    #[cfg(windows)]
    {
        let _ = platform::attach_parent_console();
    }
}
