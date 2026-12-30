use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal},
    path::Path,
    process::Command,
};

use app_core::cli::{
    AvailableFrontends, Command as CliCommand, DefaultAction, DefaultLaunchMode, ENV_MODE, Environment,
    LaunchMode, LaunchSelection, LaunchTarget, OPEN_FILE_FLAG, TuiGraphics, TuiOptions, WebOptions,
    help_text, parse_args, resolve_mode, resolve_target, validate_local_path_syntax,
};

#[derive(Clone, Copy)]
pub enum Entry {
    Source,
    Desktop {
        attach_console: fn(),
        tui: Option<Installer>,
        web: Option<Installer>,
    },
}

pub struct Gui {
    pub target: Option<LaunchTarget>,
    pub environment: Option<Environment>,
}

pub type Installer = fn() -> Result<Command, String>;

impl Entry {
    fn available(self) -> AvailableFrontends {
        match self {
            Self::Source => AvailableFrontends { gui: true, tui: true, web: true },
            Self::Desktop { tui, web, .. } => {
                AvailableFrontends { gui: true, tui: tui.is_some(), web: web.is_some() }
            }
        }
    }
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap_or_else(|| unreachable!())
}

fn cargo_run(app: &str) -> Command {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command
        .arg("run")
        .arg("--manifest-path")
        .arg(root().join("apps").join(app).join("Cargo.toml"));
    if !cfg!(debug_assertions) {
        command.arg("--release");
    }
    command.arg("--");
    command
}

pub fn dispatch(entry: Entry) -> Result<Option<Gui>, String> {
    let command = parse_args(env::args_os().skip(1)).map_err(|error| error.to_string())?;
    if let Entry::Desktop { attach_console, .. } = entry
        && (env::var_os("GILIGILI_TERMINAL").is_some()
            || !matches!(
                command,
                CliCommand::Launch {
                    selection: LaunchSelection::Gui | LaunchSelection::Default,
                    ..
                } | CliCommand::OpenFile(_)
            ))
    {
        attach_console();
    }
    match command {
        CliCommand::Help(topic) => {
            if matches!(entry, Entry::Source) {
                println!("{}", help_text(topic).replace("gili ", "cargo run -- "));
            } else {
                println!("{}", help_text(topic));
            }
        }
        CliCommand::Version => println!("giligili {}", env!("CARGO_PKG_VERSION")),
        CliCommand::Default(action) => handle_default(action, entry.available())?,
        CliCommand::OpenFile(path) => {
            let path = std::path::absolute(path).map_err(|error| error.to_string())?;
            validate_local_path_syntax(&path).map_err(|error| error.to_string())?;
            return Ok(Some(Gui {
                target: Some(LaunchTarget::LocalVideo(path)),
                environment: None,
            }));
        }
        CliCommand::Launch { selection, target } => return handle_launch(entry, selection, target),
    }
    Ok(None)
}

fn saved_mode() -> Result<DefaultLaunchMode, String> {
    storage::cli::load_default_mode().map_err(|error| format!("无法读取终端默认启动配置：{error}"))
}

fn handle_default(action: DefaultAction, frontends: AvailableFrontends) -> Result<(), String> {
    let mode = match action {
        DefaultAction::Set(mode) => DefaultLaunchMode::Fixed(mode),
        DefaultAction::Reset => DefaultLaunchMode::Auto,
        DefaultAction::Show => return show_default(frontends),
    };
    storage::cli::save_default_mode(mode)
        .map_err(|error| format!("无法保存终端默认启动配置：{error}"))?;
    println!("已将终端默认启动模式设为 {}（{}）", mode, mode.label());
    match mode.fixed() {
        Some(LaunchMode::Tui) if !frontends.tui => {
            println!("提示：当前构建未配置终端版组件。")
        }
        Some(LaunchMode::Web) if !frontends.web => {
            println!("提示：当前构建未配置网页版组件。")
        }
        _ => {}
    }
    Ok(())
}

fn show_default(frontends: AvailableFrontends) -> Result<(), String> {
    let saved = saved_mode()?;
    let env_mode = env::var(ENV_MODE).ok();
    println!("{}（{}）", saved, saved.label());
    if let Some(raw) = env_mode.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        println!("当前环境变量覆盖：{ENV_MODE}={raw}");
    }
    match resolve_mode(
        &LaunchSelection::Default,
        env_mode.as_deref(),
        saved,
        detect_environment(),
        frontends,
    ) {
        Ok(resolved) => println!("当前环境将启动 {}（{}）", resolved.mode, resolved.mode.label()),
        Err(error) => println!("当前环境无法启动：{error}"),
    }
    Ok(())
}

fn handle_launch(
    entry: Entry,
    selection: LaunchSelection,
    raw_target: Vec<OsString>,
) -> Result<Option<Gui>, String> {
    let environment = detect_environment();
    let env_mode = env::var(ENV_MODE).ok();
    let use_default = matches!(selection, LaunchSelection::Default)
        && !env_mode.as_deref().is_some_and(|value| !value.trim().is_empty());
    let mode = if use_default
        && matches!(entry, Entry::Desktop { .. })
        && is_non_terminal_gui_activation(&raw_target, environment)
    {
        LaunchMode::Gui
    } else {
        let saved = if use_default {
            saved_mode()?
        } else {
            DefaultLaunchMode::Auto
        };
        resolve_mode(&selection, env_mode.as_deref(), saved, environment, entry.available())
            .map_err(|error| error.to_string())?
            .mode
    };
    let cwd = env::current_dir().map_err(|error| format!("无法读取当前目录：{error}"))?;
    let target = resolve_target(&raw_target, &cwd, dirs::home_dir().as_deref(), Path::is_file)
        .map_err(|error| error.to_string())?;
    match mode {
        LaunchMode::Gui => return Ok(Some(Gui { target, environment: Some(environment) })),
        LaunchMode::Tui => {
            let options = match selection {
                LaunchSelection::Tui(options) => options,
                _ => TuiOptions::default(),
            };
            let command = match entry {
                Entry::Source => cargo_run("tui"),
                Entry::Desktop { tui, .. } => tui.ok_or("当前构建未配置终端版组件")?()?,
            };
            launch_tui(command, options, target)?;
        }
        LaunchMode::Web => {
            if matches!(target, Some(LaunchTarget::LocalVideo(_))) {
                return Err("网页版暂不支持直接打开本地文件路径，请改用 gili gui 或 gili tui".into());
            }
            let options = match selection {
                LaunchSelection::Web(options) => options,
                _ => WebOptions::default(),
            };
            let command = match entry {
                Entry::Source => cargo_run("web/server"),
                Entry::Desktop { web, .. } => {
                    if options.server_args.iter().any(|arg| arg == "--build") {
                        return Err("--build 仅用于从源码构建网页资源".into());
                    }
                    web.ok_or("当前构建未配置网页版组件")?()?
                }
            };
            launch_web(command, &options, target)?;
        }
    }
    Ok(None)
}

pub fn run_source_gui(gui: Gui) -> Result<(), String> {
    let mut command = cargo_run("desktop/app");
    gui_args(&mut command, gui.target.as_ref());
    exec_or_wait(command, "桌面端")
}

pub fn gui_args(command: &mut Command, target: Option<&LaunchTarget>) {
    match target {
        None => {
            command.arg("gui");
        }
        Some(LaunchTarget::LocalVideo(path)) => {
            command.arg(OPEN_FILE_FLAG).arg(path);
        }
        Some(target) => {
            command.arg("gui").arg("--");
            if let Some(url) = target.to_url_string() {
                command.arg(url);
            }
        }
    }
}

fn launch_tui(
    mut command: Command,
    options: TuiOptions,
    target: Option<LaunchTarget>,
) -> Result<(), String> {
    match options.graphics {
        Some(TuiGraphics::Kitty) => {
            command.arg("--kitty");
        }
        Some(TuiGraphics::Blocks) => {
            command.arg("--blocks");
        }
        None => {}
    }
    if options.fps {
        command.arg("--fps");
    }
    if let Some(target) = target {
        command.arg("--").arg(target.to_tui_arg());
    }
    exec_or_wait(command, "终端版")
}

fn launch_web(
    mut command: Command,
    options: &WebOptions,
    target: Option<LaunchTarget>,
) -> Result<(), String> {
    command
        .arg("--host")
        .arg(&options.host)
        .arg("--port")
        .arg(options.port.to_string());
    command.args(&options.server_args);
    if options.open {
        command.env("GILIGILI_WEB_OPEN", "1");
    } else {
        command.arg("--no-open");
    }
    if let Some(url) = target.as_ref().and_then(LaunchTarget::to_url_string) {
        command.arg("--").arg(url);
    }
    exec_or_wait(command, "网页版服务端")
}

fn exec_or_wait(mut command: Command, label: &str) -> Result<(), String> {
    #[cfg(unix)]
    let error = {
        use std::os::unix::process::CommandExt;
        command.exec()
    };
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => error,
    };
    Err(format!("无法启动{label}：{error}"))
}

fn detect_environment() -> Environment {
    let is_ssh = env::var_os("SSH_CONNECTION").is_some()
        || env::var_os("SSH_CLIENT").is_some()
        || env::var_os("SSH_TTY").is_some();
    let is_tty = io::stdin().is_terminal() && io::stdout().is_terminal();
    #[cfg(target_os = "linux")]
    let has_gui = env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
        || env::var_os("DISPLAY").is_some_and(|value| !value.is_empty());
    #[cfg(not(target_os = "linux"))]
    let has_gui = !is_ssh;
    Environment { has_gui, is_tty, is_ssh }
}

fn is_non_terminal_gui_activation(raw_target: &[OsString], environment: Environment) -> bool {
    let protocol_handler = raw_target.len() == 1
        && raw_target[0].to_str().is_some_and(|arg| {
            arg.split_once("://")
                .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("bilibili"))
        })
        && !environment.is_tty;

    #[cfg(target_os = "macos")]
    let desktop_bundle = !environment.is_tty
        && !io::stdout().is_terminal()
        && env::current_exe()
            .is_ok_and(|path| path.ends_with("Contents/MacOS/giligili") && !path.is_symlink());
    #[cfg(windows)]
    let desktop_bundle =
        env::var_os("GILIGILI_TERMINAL").is_none() && !environment.is_tty && !io::stdout().is_terminal();
    #[cfg(not(any(target_os = "macos", windows)))]
    let desktop_bundle = false;

    protocol_handler || desktop_bundle
}
