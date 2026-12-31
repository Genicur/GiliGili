mod bridge;
mod graphics;
mod input;
mod status;
mod local;
mod overlay;
mod output;
mod palette;
mod picker;
mod surface;
mod video;

use std::{
    env,
    io::{self, IsTerminal, Write, stdout},
    ops::ControlFlow,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event, KeyEventKind, KeyboardEnhancementFlags as Keys,
        MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    style::ResetColor,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use nsh_core::geometry::{DevicePixels, Size};
use nsh_platform_tui::{AppOptions, AppView, Graphics, Limits, Root};
use ratatui_core::{backend::Backend, buffer::Cell, layout::Rect, terminal::Terminal};
use ui_model::design::theme::Palette;

use filedescriptor::{FileDescriptor, StdioDescriptor};

const KEYBOARD: Keys = Keys::DISAMBIGUATE_ESCAPE_CODES
    .union(Keys::REPORT_EVENT_TYPES)
    .union(Keys::REPORT_ALTERNATE_KEYS);

pub(crate) struct Signals {
    pub quit: Arc<AtomicBool>,
    #[cfg(unix)]
    pub suspend: Arc<AtomicBool>,
    #[cfg(unix)]
    pub resumed: Arc<AtomicBool>,
}

pub(crate) struct Session {
    active: Arc<AtomicBool>,
    keyboard: Arc<AtomicBool>,
    stderr: Arc<Mutex<Option<FileDescriptor>>>,
    enhanced: bool,
}

impl Session {
    fn enter() -> io::Result<Self> {
        if !stdout().is_terminal() || !io::stdin().is_terminal() {
            return Err(io::Error::other("请在交互式终端中启动 GiliGili"));
        }
        let session = Self {
            active: Arc::default(),
            keyboard: Arc::default(),
            stderr: Arc::default(),
            enhanced: false,
        };
        session.acquire()?;
        let stderr = session.stderr.clone();
        let keyboard = session.keyboard.clone();
        let active = session.active.clone();
        let owner = std::thread::current().id();
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().id() == owner {
                Self::restore_terminal(&active, &keyboard);
                Self::restore_stderr(&stderr);
            }
            hook(info);
        }));
        Ok(session)
    }

    fn acquire(&self) -> io::Result<()> {
        terminal::enable_raw_mode()?;
        self.active.store(true, Ordering::Release);
        let mut stderr = self.stderr.lock().unwrap_or_else(|e| e.into_inner());
        if stderr.is_none() && io::stderr().is_terminal() {
            let null = std::fs::File::options().write(true).open(if cfg!(windows) {
                "NUL"
            } else {
                "/dev/null"
            })?;
            *stderr = Some(
                FileDescriptor::redirect_stdio(&null, StdioDescriptor::Stderr)
                    .map_err(io::Error::other)?,
            );
        }
        drop(stderr);
        execute!(
            stdout(),
            EnterAlternateScreen,
            Hide,
            EnableMouseCapture,
            EnableFocusChange,
            EnableBracketedPaste
        )
    }

    fn enhance_keyboard(&mut self) -> io::Result<bool> {
        let native = env::var_os("KITTY_PID").is_some()
            || env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
            || matches!(env::var("TERM_PROGRAM").as_deref(), Ok("ghostty" | "kitty"));
        if !native || !graphics::supports_kitty() {
            return Ok(false);
        }
        execute!(stdout(), PushKeyboardEnhancementFlags(KEYBOARD))?;
        self.keyboard.store(true, Ordering::Release);
        self.enhanced = true;
        Ok(true)
    }

    #[cfg(unix)]
    pub(crate) fn suspend(&mut self) -> io::Result<()> {
        Self::restore_terminal(&self.active, &self.keyboard);
        Self::restore_stderr(&self.stderr);
        signal_hook::low_level::raise(signal_hook::consts::SIGSTOP)?;
        self.resume()
    }

    #[cfg(unix)]
    pub(crate) fn resume(&mut self) -> io::Result<()> {
        self.acquire()?;
        if self.enhanced && !self.keyboard.load(Ordering::Acquire) {
            execute!(stdout(), PushKeyboardEnhancementFlags(KEYBOARD))?;
            self.keyboard.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn restore_terminal(active: &AtomicBool, keyboard: &AtomicBool) {
        if !active.swap(false, Ordering::AcqRel) {
            return;
        }
        let mut output = output::Output::new();
        let mut out = output.writer();
        let _ = out.write_all(b"\x18\x1b[?2026l");
        if keyboard.swap(false, Ordering::AcqRel) {
            let _ = execute!(out, PopKeyboardEnhancementFlags);
        }
        let _ = execute!(
            out,
            DisableBracketedPaste,
            DisableFocusChange,
            DisableMouseCapture,
            ResetColor,
            Show,
            LeaveAlternateScreen
        );
        let _ = output.drain(Duration::from_millis(120));
        let _ = terminal::disable_raw_mode();
    }

    fn restore_stderr(stderr: &Mutex<Option<FileDescriptor>>) {
        if let Some(original) = stderr.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = FileDescriptor::redirect_stdio(&original, StdioDescriptor::Stderr);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        Self::restore_terminal(&self.active, &self.keyboard);
        video::join_workers();
        Self::restore_stderr(&self.stderr);
    }
}

fn main() -> io::Result<()> {
    let mut kitty = graphics::supports_kitty();
    let mut query = Vec::new();
    let mut options = true;
    let mut fps = false;
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--" if options => options = false,
            "--help" | "-h" if options => {
                println!(
                    "GiliGili · 终端版\n\ngiligili-tui [--kitty | --blocks] [--fps] [关键词 | BV号 | 链接 | 文件]\n\n  hjkl  移动   Enter  打开   /  搜索   :  命令   ?  帮助\n  浏览   ;  字母跳转   f  页内查找   n / N  切换匹配   [ / ]  切换标签\n  卡片   i  速览   u  作者   y  链接   x  操作   v  稍后再看\n  播放   空格  暂停   f  全屏   t  影院   p  迷你   d  弹幕   c  字幕\n  分镜   Shift+S  预览   h l  微调   j k  按分钟移动   0–9  百分比   Enter  跳转\n  小窗   Shift+P  换角   + / -  调整大小   =  自动宽度\n  命令   :14:45  跳转时间   :set 画质  查找设置   :history  本机历史\n  Esc  返回   q / Ctrl+C  退出\n\n  --kitty   强制启用 Kitty 图形协议\n  --blocks  使用真彩色半块字符，适合不支持图形协议的终端\n  --fps     显示画面分辨率和客户端接收帧率"
                );
                return Ok(());
            }
            "--version" | "-V" if options => {
                println!("giligili-tui {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--kitty" if options => kitty = true,
            "--blocks" if options => kitty = false,
            "--fps" if options => fps = true,
            _ if options && arg.starts_with('-') => {
                return Err(io::Error::other("未知选项，使用 --help 查看帮助"));
            }
            _ => query.push(arg),
        }
    }
    let signals = Signals {
        quit: Arc::new(AtomicBool::new(false)),
        #[cfg(unix)]
        suspend: Arc::new(AtomicBool::new(false)),
        #[cfg(unix)]
        resumed: Arc::new(AtomicBool::new(false)),
    };
    #[cfg(unix)]
    let waiter = {
        for signal in [
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
        ] {
            signal_hook::flag::register(signal, signals.quit.clone())?;
        }
        signal_hook::flag::register(signal_hook::consts::SIGTSTP, signals.suspend.clone())?;
        signal_hook::flag::register(signal_hook::consts::SIGCONT, signals.resumed.clone())?;
        output::Waiter::new(&[
            signal_hook::consts::SIGWINCH,
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
            signal_hook::consts::SIGTSTP,
            signal_hook::consts::SIGCONT,
        ])?
    };
    #[cfg(not(unix))]
    let waiter = output::Waiter::new(&[])?;
    crossterm::style::force_color_output(true);
    let _players = video::JoinOnExit;
    let mut session = Session::enter()?;
    let data = private_root(dirs::data_local_dir())?;
    let mut cache = private_root(dirs::cache_dir())?;
    if cache == data {
        cache.push("cache");
    }
    bridge::prepare(&data, &cache)?;
    if query.len() == 1 && PathBuf::from(&query[0]).is_file() {
        return local::play(
            PathBuf::from(&query[0]).canonicalize()?,
            kitty,
            &signals,
            &mut session,
            &waiter,
            fps,
        );
    }
    let enhanced = session.enhance_keyboard()?;
    let result = run(
        kitty,
        fps,
        query.join(" "),
        &signals,
        &mut session,
        &waiter,
        data,
        cache,
        enhanced,
    );
    bridge::join_workers();
    result
}

fn private_root(base: Option<PathBuf>) -> io::Result<PathBuf> {
    base.map(|path| path.join("giligili-tui"))
        .ok_or_else(|| io::Error::other("找不到用户数据目录"))
}

fn rgb(value: u32) -> [u8; 3] {
    let [_, r, g, b] = value.to_be_bytes();
    [r, g, b]
}

fn refresh_cell_pixels(current: &mut (u32, u32), host: &nsh_platform_tui::HostChannel) {
    let next = graphics::cell_pixels();
    if next != *current {
        *current = next;
        let (w, h) = next;
        let _ = host.send("giligili.terminalCell", serde_json::json!([w, h]));
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    kitty: bool,
    fps: bool,
    query: String,
    signals: &Signals,
    session: &mut Session,
    waiter: &output::Waiter,
    data: PathBuf,
    cache: PathBuf,
    enhanced: bool,
) -> io::Result<()> {
    let budget = nsh_core::image::budget();
    budget.set_limit(budget.limit().min(48 << 20));
    let wake = waiter.wake();
    let clipboard = Arc::new(bridge::Clipboard::new(wake.clone()));
    let theme = Palette::new(Default::default(), Default::default(), Default::default(), true);
    let mut options = AppOptions::default();
    options.data_dir = Some(data.join("nsh"));
    options.cache = nsh_engine::CacheOptions::at(nsh_engine::CacheLocation::Dir(cache.join("nsh")));
    options.clipboard = Some(clipboard.clone());
    options.limits = Limits::standalone();
    let mut rate = status::Rate::default();
    options.capabilities.background_color = Some(rgb(theme.base.background));
    options.capabilities.foreground_color = Some(rgb(theme.base.ink));
    let mut cell_pixels = graphics::cell_pixels();
    if kitty {
        let (w, h) = cell_pixels;
        options.capabilities.cell_pixels =
            Some(Size::new(DevicePixels(w as i32), DevicePixels(h as i32)));
        options.capabilities.graphics = Graphics::KittyPlaceholders;
    }
    ui_nsh::set_terminal_graphics(kitty);
    let mut view = AppView::new(options);
    let view_dirty = Arc::new(AtomicBool::new(true));
    let view_wake = wake.clone();
    let mark_view = view_dirty.clone();
    view.set_wake_callback(Some(Arc::new(move || {
        mark_view.store(true, Ordering::Release);
        view_wake.notify();
    })));
    let surfaces = surface::Surfaces::install(&mut view, kitty, wake.clone())?;
    let host = view.host();
    bridge::install(&host, &data, &cache, kitty, wake.clone())?;
    let mut picker = picker::Picker::install(&host, wake.clone())?;
    let (closed, wait) = std::sync::mpsc::sync_channel(1);
    host.handle("giligili.terminalClosed", move |call| {
        let _ = closed.try_send(call.data().as_bool().unwrap_or(false));
        call.resolve(serde_json::Value::Null);
    });
    let mut input = input::Controls::new(&host, signals.quit.clone(), query, wake.clone());
    let error = Arc::new(AtomicBool::new(false));
    let failed = error.clone();
    let error_wake = wake.clone();
    view.on_app_error(move |_| {
        failed.store(true, Ordering::Release);
        error_wake.notify();
    });
    let root = Root::of::<ui_nsh::App>()
        .app_id("io.github.giligili.tui")
        .links(ui_nsh::incoming_links())
        .capabilities_json(&bridge::capabilities());
    let mut output = output::Output::new();
    let mut out = output.writer();
    let backend = output::TermBackend::new(view.measure_writer(out.clone()));
    let mut terminal = Terminal::new(view.measure_backend(backend))?;
    let mut video_areas = Vec::new();
    let mut schedule = RedrawSchedule::new(true);
    let mut first = Some(root);
    let mut focused = true;
    let mut shield = false;
    let mut report_text_keys = false;
    let result = (|| -> io::Result<()> {
        let mut ready = true;
        let mut reset = Reset::None;
        while !signals.quit.load(Ordering::Relaxed)
            && !view.exit_requested()
            && io::stdin().is_terminal()
        {
            waiter.clear();
            if error.load(Ordering::Acquire) {
                return Err(io::Error::other("NSH 视图运行出错"));
            }
            #[cfg(unix)]
            if signals.suspend.swap(false, Ordering::AcqRel) {
                let _ = host.send("giligili.terminalFocus", false.into());
                let _ = surfaces.suspend(&mut out);
                if !output.drain(Duration::from_millis(80)).unwrap_or(false) {
                    output.abort();
                }
                ready = true;
                session.suspend()?;
                signals.resumed.store(false, Ordering::Release);
                terminal.backend_mut().inner_mut().reset_state();
                surfaces.invalidate_cell_pixels();
                refresh_cell_pixels(&mut cell_pixels, &host);
                surfaces.resume();
                report_text_keys = false;
                focused = true;
                reset = Reset::Clear;
                schedule.mark_immediate();
                let _ = host.send("giligili.terminalFocus", true.into());
                continue;
            }
            #[cfg(unix)]
            if signals.resumed.swap(false, Ordering::AcqRel) {
                session.resume()?;
                terminal.backend_mut().inner_mut().reset_state();
                surfaces.invalidate_cell_pixels();
                refresh_cell_pixels(&mut cell_pixels, &host);
                report_text_keys = false;
                reset = Reset::Clear;
                schedule.mark_immediate();
            }
            let now = Instant::now();
            schedule.mark_immediate_if(view_dirty.swap(false, Ordering::AcqRel));
            schedule.mark_immediate_if(shield != (!focused && bridge::sensitive()));
            schedule.mark_immediate_if(surfaces.poll());
            schedule.mark_immediate_if(fps && rate.update(surfaces.frame_info()));
            schedule.mark_immediate_if(picker.poll());
            match input.receive() {
                input::Receive::None => {}
                input::Receive::Status => schedule.mark_status(now),
                input::Receive::Immediate => schedule.mark_immediate(),
            }
            input.playing = surfaces.has_player() && input.page.detail;
            input.flush_blur(&mut view);
            let view_deadline = view.next_frame_deadline();
            let redraw = schedule.should_draw(Instant::now(), view_deadline);
            if ready && redraw {
                out.sync(|out| {
                    match std::mem::replace(&mut reset, Reset::None) {
                        Reset::None => {}
                        Reset::Resize => {
                            surfaces.invalidate_placement();
                            terminal.resize(Rect::from(terminal.size()?))?;
                        }
                        Reset::Clear => {
                            surfaces.clear(out)?;
                            terminal.resize(Rect::from(terminal.size()?))?;
                        }
                    }
                    surfaces.begin_frame();
                    terminal.draw(|frame| {
                        let mut area = frame.area();
                        let full = input.full();
                        if !full {
                            area.height = area.height.saturating_sub(1);
                        }
                        view.render(frame, area);
                        shield = !focused && bridge::sensitive();
                        if shield {
                            status::shield(frame, input.theme);
                        } else {
                            input.editing = view.cursor_style() == nsh_platform_tui::CursorStyle::Bar;
                            surfaces.fill_video_areas(&mut video_areas);
                            status::apply_theme(frame.buffer_mut(), area, input.theme, &video_areas);
                            if !full {
                                status::paint(frame, &mut input, surfaces.state(), &rate, &picker);
                            } else {
                                rate.draw(frame.buffer_mut(), input.theme, 0);
                                if input.pending_quit() && !picker.active() && input.palette.is_none() {
                                    status::paint_quit_confirm(frame, &mut input);
                                }
                            }
                            if picker.active() {
                                if let Some(cursor) = picker.draw(area, frame.buffer_mut(), input.theme)
                                {
                                    frame.set_cursor_position(cursor);
                                }
                            } else if let Some(palette) = input.palette.as_mut()
                                && let Some(cursor) = palette.draw(area, frame.buffer_mut(), input.theme)
                            {
                                frame.set_cursor_position(cursor);
                            }
                        }
                    })?;
                    if enhanced {
                        let report =
                            focused && !input.editing && input.palette.is_none() && !picker.active();
                        if report != report_text_keys {
                            let flags = if report {
                                KEYBOARD | Keys::REPORT_ALL_KEYS_AS_ESCAPE_CODES
                            } else {
                                KEYBOARD
                            };
                            write!(out, "\x1b[={}u", flags.bits())?;
                            report_text_keys = report;
                        }
                    }
                    clipboard.flush(out)?;
                    if shield {
                        surfaces.clear(out)?;
                    } else {
                        surfaces.present(out)?;
                    }
                    Ok(())
                })?;
                schedule.clear();
            } else if ready && ((!shield && surfaces.active()) || clipboard.pending()) {
                out.sync(|out| {
                    clipboard.flush(out)?;
                    if !shield && surfaces.active() {
                        surfaces.present(out)?;
                    }
                    Ok(())
                })?;
            }
            let was_ready = ready;
            ready = output.drain(Duration::from_millis(5))?;
            if ready && !was_ready {
                continue;
            }
            if let Some(root) = first.take() {
                view.load(root)?;
            }
            let deadline = [
                view.next_frame_deadline(),
                input.next_deadline(),
                fps.then(|| rate.next_deadline()).flatten(),
                surfaces.next_deadline(),
                schedule.deadline(),
            ]
            .into_iter()
            .flatten()
            .min();
            let wait = if !ready {
                Some(Duration::from_millis(10))
            } else {
                deadline.map(|due| due.saturating_duration_since(Instant::now()))
            };
            match waiter.wait(wait, &output)? {
                output::Wait::Closed => break,
                output::Wait::Wake => {}
                output::Wait::Input => {
                    let mut process = |batch_event: BatchEvent,
                                       schedule: &mut RedrawSchedule,
                                       focused: &mut bool,
                                       reset: &mut Reset|
                     -> io::Result<ControlFlow<bool>> {
                        let mode_before = (
                            picker.active(),
                            input.palette.is_some(),
                            input.editing,
                            shield,
                            *focused,
                            input.page.scan,
                            input.scanning(),
                            input.page.jump.is_some(),
                            input.pending_quit(),
                            input.pending_g(),
                            input.tab,
                        );
                        let mut break_batch = false;
                        match batch_event {
                            BatchEvent::Wheel { column, row, modifiers, delta } => {
                                if !shield {
                                    if picker.handle_wheel(column, row, delta) {
                                        schedule.mark_immediate();
                                    } else {
                                        let height = terminal.size()?.height;
                                        schedule.mark_immediate_if(input.handle_wheel(
                                            &mut view, column, row, modifiers, delta, height,
                                        )?);
                                    }
                                }
                            }
                            BatchEvent::Event(event) => {
                                if enhanced
                                    && input
                                        .keyboard_event(&event, picker.active() || shield || !*focused)?
                                {
                                    return Ok(ControlFlow::Continue(()));
                                }
                                if input::interrupt(&event) {
                                    return Ok(ControlFlow::Break(true));
                                }
                                #[cfg(unix)]
                                if !shield
                                    && !input.editing
                                    && input.palette.is_none()
                                    && !picker.active()
                                    && input::suspend(&event)
                                {
                                    signals.suspend.store(true, Ordering::Release);
                                    return Ok(ControlFlow::Break(false));
                                }
                                match event {
                                    Event::FocusLost => {
                                        *focused = false;
                                        break_batch = true;
                                    }
                                    Event::FocusGained => {
                                        *focused = true;
                                        break_batch = true;
                                    }
                                    Event::Resize(..) => {
                                        terminal.backend_mut().inner_mut().invalidate_size();
                                        surfaces.invalidate_cell_pixels();
                                        refresh_cell_pixels(&mut cell_pixels, &host);
                                        *reset = (*reset).max(Reset::Resize);
                                        schedule.mark_immediate();
                                        break_batch = true;
                                    }
                                    _ => {}
                                }
                                if !shield || matches!(event, Event::FocusGained) {
                                    let passive = matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Release)
                                        || matches!(
                                            &event,
                                            Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved | MouseEventKind::Up(_))
                                        );
                                    if picker.handle(&event) {
                                        schedule.mark_immediate_if(!passive);
                                    } else {
                                        let height = terminal.size()?.height;
                                        schedule
                                            .mark_immediate_if(input.handle(&mut view, event, height)?);
                                    }
                                }
                            }
                        }
                        let mode_after = (
                            picker.active(),
                            input.palette.is_some(),
                            input.editing,
                            shield,
                            *focused,
                            input.page.scan,
                            input.scanning(),
                            input.page.jump.is_some(),
                            input.pending_quit(),
                            input.pending_g(),
                            input.tab,
                        );
                        if break_batch
                            || mode_after != mode_before
                            || input.palette.as_ref().is_some_and(palette::Palette::needs_layout)
                            || signals.quit.load(Ordering::Relaxed)
                        {
                            return Ok(ControlFlow::Break(false));
                        }
                        Ok(ControlFlow::Continue(()))
                    };
                    let stop_loop = drain_input_batch(
                        16,
                        |coalesce| waiter.poll_input(coalesce),
                        event::read,
                        |event| process(event, &mut schedule, &mut focused, &mut reset),
                        || {
                            #[cfg(unix)]
                            let suspended = signals.suspend.load(Ordering::Relaxed);
                            #[cfg(not(unix))]
                            let suspended = false;
                            !suspended && !signals.quit.load(Ordering::Relaxed)
                        },
                    )?;
                    if stop_loop {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();
    if (!input.page.label.is_empty() || input.page.panel)
        && host.send("giligili.terminal", "shutdown".into()).is_ok()
    {
        let _ = wait.recv_timeout(Duration::from_millis(500));
    }
    view.stop();
    picker.shutdown(&host);
    bridge::shutdown(&host);
    let _ = terminal.backend_mut().draw(std::iter::once((0, 0, &Cell::default())));
    let cleanup = surfaces
        .clear(&mut out)
        .and_then(|_| output.drain(Duration::from_millis(140)).map(|_| ()));
    result.and(cleanup)
}

const STATUS_COALESCE: Duration = Duration::from_millis(8);

#[derive(Default)]
struct RedrawSchedule {
    immediate: bool,
    status_due: Option<Instant>,
}

impl RedrawSchedule {
    fn new(immediate: bool) -> Self {
        Self { immediate, status_due: None }
    }

    fn mark_immediate(&mut self) {
        self.immediate = true;
        self.status_due = None;
    }

    fn mark_immediate_if(&mut self, dirty: bool) {
        if dirty {
            self.mark_immediate();
        }
    }

    fn mark_status(&mut self, now: Instant) {
        if !self.immediate {
            self.status_due.get_or_insert(now + STATUS_COALESCE);
        }
    }

    fn should_draw(&self, now: Instant, view_deadline: Option<Instant>) -> bool {
        self.immediate
            || view_deadline.is_some_and(|due| due <= now)
            || self.status_due.is_some_and(|due| due <= now)
    }

    fn clear(&mut self) {
        self.immediate = false;
        self.status_due = None;
    }

    fn deadline(&self) -> Option<Instant> {
        (!self.immediate).then_some(self.status_due).flatten()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reset {
    None,
    Resize,
    Clear,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BatchEvent {
    Event(Event),
    Wheel {
        column: u16,
        row: u16,
        modifiers: crossterm::event::KeyModifiers,
        delta: i16,
    },
}

enum Pending {
    Motion(Event),
    Wheel {
        column: u16,
        row: u16,
        modifiers: crossterm::event::KeyModifiers,
        delta: i16,
    },
}

fn wheel_step(event: &Event) -> Option<(u16, u16, crossterm::event::KeyModifiers, i16)> {
    let Event::Mouse(m) = event else {
        return None;
    };
    let step = match m.kind {
        MouseEventKind::ScrollUp => -1,
        MouseEventKind::ScrollDown => 1,
        _ => return None,
    };
    Some((m.column, m.row, m.modifiers, step))
}

fn is_coalescible_motion(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved | MouseEventKind::Drag(_))
    )
}

fn can_coalesce_motion(pending: &Event, next: &Event) -> bool {
    matches!(
        (pending, next),
        (Event::Mouse(prev), Event::Mouse(curr))
            if matches!(prev.kind, MouseEventKind::Moved | MouseEventKind::Drag(_))
                && prev.kind == curr.kind
                && prev.modifiers == curr.modifiers
    )
}

pub(crate) fn drain_input_batch<P, R, F, T>(
    limit: usize,
    mut poll_input: P,
    mut read_event: R,
    mut process: F,
    mut should_flush_tail: T,
) -> io::Result<bool>
where
    P: FnMut(bool) -> io::Result<bool>,
    R: FnMut() -> io::Result<Event>,
    F: FnMut(BatchEvent) -> io::Result<ControlFlow<bool>>,
    T: FnMut() -> bool,
{
    let flush = |pending: &mut Option<Pending>, process: &mut F| -> io::Result<ControlFlow<bool>> {
        match pending.take() {
            Some(Pending::Motion(ev)) => process(BatchEvent::Event(ev)),
            Some(Pending::Wheel { column, row, modifiers, delta }) if delta != 0 => {
                process(BatchEvent::Wheel { column, row, modifiers, delta })
            }
            _ => Ok(ControlFlow::Continue(())),
        }
    };
    let mut pending: Option<Pending> = None;
    let mut stop_loop = false;
    for i in 0..limit {
        if i > 0 && !poll_input(pending.is_some())? {
            break;
        }
        let event = read_event()?;
        if is_coalescible_motion(&event) {
            let same =
                matches!(&pending, Some(Pending::Motion(prev)) if can_coalesce_motion(prev, &event));
            if !same && let ControlFlow::Break(exit) = flush(&mut pending, &mut process)? {
                stop_loop = exit;
                if !stop_loop {
                    pending = Some(Pending::Motion(event));
                }
                break;
            }
            pending = Some(Pending::Motion(event));
            continue;
        }
        if let Some((column, row, modifiers, step)) = wheel_step(&event) {
            if let Some(Pending::Wheel {
                column: prev_col,
                row: prev_row,
                modifiers: prev_mods,
                delta,
            }) = &mut pending
                && *prev_col == column
                && *prev_row == row
                && *prev_mods == modifiers
            {
                *delta = delta.saturating_add(step);
                continue;
            }
            if let ControlFlow::Break(exit) = flush(&mut pending, &mut process)? {
                stop_loop = exit;
                if !stop_loop {
                    pending = Some(Pending::Wheel { column, row, modifiers, delta: step });
                }
                break;
            }
            pending = Some(Pending::Wheel { column, row, modifiers, delta: step });
            continue;
        }
        let mut stop_batch = false;
        if let ControlFlow::Break(exit) = flush(&mut pending, &mut process)? {
            stop_loop = exit;
            stop_batch = true;
        }
        if !stop_loop && let ControlFlow::Break(exit) = process(BatchEvent::Event(event))? {
            stop_loop = exit;
            stop_batch = true;
        }
        if stop_batch {
            break;
        }
    }
    if !stop_loop
        && should_flush_tail()
        && let ControlFlow::Break(exit) = flush(&mut pending, &mut process)?
    {
        stop_loop = exit;
    }
    Ok(stop_loop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        element::{ParentElement, Styled},
        prelude::{IntoElement, Size as NshSize, component, computed, px, signal, view},
    };
    use nsh_platform_tui::{Input, MouseInput, MouseKind};
    use ratatui_core::{backend::TestBackend, buffer::Buffer};
    use ui_nsh::kit::{
        InputContext,
        navigation::{RailItem, RailPlacement, destinations},
    };
    use ui_nsh::policy::{DeviceKind, InputMode, Inset, UiContext};

    fn render_settled(view: &mut AppView, area: Rect, frames: usize) -> Buffer {
        let Ok(mut terminal) = Terminal::new(TestBackend::new(area.width, area.height));
        for _ in 0..frames {
            std::thread::sleep(Duration::from_millis(15));
            let Ok(_) = terminal.draw(|frame| view.render(frame, area));
        }
        terminal.backend().buffer().clone()
    }

    fn mouse_move(column: u16, row: u16) -> Input {
        let mut input = MouseInput::default();
        input.column = column;
        input.row = row;
        input.kind = MouseKind::Move;
        Input::Mouse(input)
    }

    fn row_text(buffer: &Buffer, y: u16, x_start: u16, x_end: u16) -> String {
        use unicode_width::UnicodeWidthStr;
        let mut out = String::new();
        let mut x = x_start;
        let limit = x_end.min(buffer.area.width);
        while x < limit {
            let sym = buffer[(x, y)].symbol();
            out.push_str(sym);
            x += sym.width().max(1) as u16;
        }
        out
    }

    fn find_rail_glyphs(buffer: &Buffer) -> Vec<(u16, usize, usize)> {
        (0..buffer.area.width.saturating_sub(1))
            .filter_map(|x| {
                let thin = (0..buffer.area.height)
                    .filter(|&y| buffer[(x, y)].symbol() == "│")
                    .count();
                let thick = (0..buffer.area.height)
                    .filter(|&y| buffer[(x, y)].symbol() == "┃")
                    .count();
                (thin > 0 && (1..=5).contains(&thick)).then_some((x, thin, thick))
            })
            .collect()
    }

    #[component]
    fn RailFixture() -> impl IntoElement {
        let expanded = signal(false);
        let keys = signal(false);
        let unread = computed(|| 3_u64);
        nsh_core::prelude::on_host_event("test.toggle", move |value| {
            expanded.set(value.as_bool().unwrap_or(false));
        });
        let ui_ctx = computed(move || {
            let mut ctx = UiContext::from_metrics(
                DeviceKind::Handheld,
                InputMode::PointerKeyboard,
                NshSize { width: px(1120.), height: px(640.) },
                Inset::ZERO,
                Some(600.),
            );
            ctx.sidebars.navigation = expanded
                .get()
                .then_some(mobile_client::preferences::SidebarWidths::RAIL_DEFAULT);
            ctx
        });
        let input = InputContext { ui_ctx, keys, fullscreen_input: false };
        let items = vec![
            RailItem {
                value: 0,
                profile: None,
                unread: None,
                reselect: None,
                id: "nav-home",
                glyph: "home",
                label: "首页",
            },
            RailItem {
                value: 1,
                profile: None,
                unread: None,
                reselect: None,
                id: "nav-live",
                glyph: "live",
                label: "直播",
            },
            RailItem {
                value: 2,
                profile: None,
                unread: Some(unread),
                reselect: None,
                id: "nav-msg",
                glyph: "bell",
                label: "消息",
            },
        ];
        view()
            .size_full()
            .flex_row()
            .child(destinations(
                input,
                RailPlacement::Sidebar { main: 2 },
                items,
                |v| v == 0,
                |_| false,
                |_| {},
            ))
            .child(view().flex_1())
    }

    #[test]
    fn collapsed_terminal_rail_hides_shortcuts_and_keeps_unread() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut options = AppOptions::default();
        options.data_dir = Some(tmp.path().join("nsh"));
        ui_nsh::set_terminal_graphics(false);
        let mut view = AppView::new(options);
        let host = view.host();
        view.load(Root::of::<RailFixture>().capabilities_json(r#"{"host":["test.toggle"]}"#))?;
        let area = Rect::new(0, 0, 120, 30);

        let collapsed = render_settled(&mut view, area, 4);
        let left_collapsed: String = (0..area.height)
            .map(|y| row_text(&collapsed, y, 0, 8))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            left_collapsed.contains("首页"),
            "collapsed text rail keeps labels:\n{left_collapsed}"
        );
        assert!(
            !left_collapsed.contains('1'),
            "collapsed rail hides shortcut 1:\n{left_collapsed}"
        );
        assert!(
            !left_collapsed.contains('2'),
            "collapsed rail hides shortcut 2:\n{left_collapsed}"
        );
        assert!(
            left_collapsed.contains('3'),
            "collapsed rail keeps unread badge:\n{left_collapsed}"
        );

        host.send("test.toggle", serde_json::Value::Bool(true))
            .map_err(io::Error::other)?;
        let expanded = render_settled(&mut view, area, 4);
        let left_expanded: String = (0..area.height)
            .map(|y| row_text(&expanded, y, 0, 14))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            left_expanded.contains('1'),
            "expanded rail shows shortcut 1:\n{left_expanded}"
        );
        assert!(
            left_expanded.contains('2'),
            "expanded rail shows shortcut 2:\n{left_expanded}"
        );
        assert!(
            left_expanded.contains('3'),
            "expanded rail shows unread badge:\n{left_expanded}"
        );
        view.stop();
        Ok(())
    }

    #[test]
    fn app_home_resize_handles_hide_at_rest_and_reveal_on_hover() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("data");
        let cache = tmp.path().join("cache");
        bridge::prepare(&data, &cache)?;
        ui_nsh::set_bootstrap(|req| {
            Box::pin(mobile_client::open_from_launch(req.params, req.offline, true))
        });
        ui_nsh::set_terminal_graphics(false);
        let mut options = AppOptions::default();
        options.data_dir = Some(data.join("nsh"));
        options.cache = nsh_engine::CacheOptions::at(nsh_engine::CacheLocation::Dir(cache.join("nsh")));
        options.limits = Limits::standalone();
        let mut view = AppView::new(options);
        let host = view.host();
        bridge::install(&host, &data, &cache, false, output::Wake::default())?;
        view.load(
            Root::of::<ui_nsh::App>()
                .app_id("io.github.giligili.tui.test")
                .capabilities_json(&bridge::capabilities()),
        )?;

        let area = Rect::new(0, 0, 160, 40);
        let deadline = Instant::now() + Duration::from_secs(5);
        let idle = loop {
            let frame = render_settled(&mut view, area, 2);
            if (0..area.height).any(|y| row_text(&frame, y, 0, 14).contains("首页")) {
                break frame;
            }
            assert!(Instant::now() < deadline, "home navigation rail did not appear");
        };
        assert!(find_rail_glyphs(&idle).is_empty(), "resize rails must be hidden at rest");

        let mut sidebar_seen = false;
        let mut grid = None;
        for col in 0..=45_u16 {
            view.handle(mouse_move(col, 20));
            let hovered = render_settled(&mut view, area, 2);
            for (x, ..) in find_rail_glyphs(&hovered) {
                if x <= 13 {
                    sidebar_seen = true;
                } else {
                    grid = Some(x);
                }
            }
            if sidebar_seen && grid.is_some() {
                break;
            }
        }
        assert!(sidebar_seen, "hovering navigation rail edge should reveal resize rail");
        let start = grid.expect("hovering grid left edge should reveal resize rail");
        let wait_for_rail = |view: &mut AppView, column: Option<u16>| {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let frame = render_settled(view, area, 1);
                let rails = find_rail_glyphs(&frame);
                let matched = match column {
                    Some(x) => rails.iter().any(|r| r.0 == x),
                    None => rails.is_empty(),
                };
                if matched {
                    break;
                }
                assert!(Instant::now() < deadline, "expected rail {column:?}, got {rails:?}");
            }
        };
        let edge = 13;
        let mut drag = MouseInput::default();
        drag.column = start;
        drag.row = 20;
        drag.kind = MouseKind::Down(nsh_platform_tui::MouseButton::Left);
        view.handle(mouse_move(start, drag.row));
        view.handle(Input::Mouse(drag));
        render_settled(&mut view, area, 3);
        view.handle(mouse_move(edge, drag.row));
        wait_for_rail(&mut view, Some(edge));
        drag.column = edge;
        drag.kind = MouseKind::Up(nsh_platform_tui::MouseButton::Left);
        view.handle(Input::Mouse(drag));
        view.handle(mouse_move(80, drag.row));
        wait_for_rail(&mut view, None);
        view.handle(mouse_move(edge, drag.row));
        wait_for_rail(&mut view, Some(edge));
        view.handle(mouse_move(80, 20));
        wait_for_rail(&mut view, None);

        host.send("giligili.shortcut", serde_json::json!("secondary-b"))
            .map_err(io::Error::other)?;
        let collapsed = render_settled(&mut view, area, 5);
        let collapsed_rail: String = (2..area.height)
            .map(|y| row_text(&collapsed, y, 0, 8))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !collapsed_rail.contains('1') && !collapsed_rail.contains('2'),
            "collapsed app rail must hide shortcuts:\n{collapsed_rail}"
        );
        let mut collapsed_divider = false;
        for col in 4..=6_u16 {
            view.handle(mouse_move(col, 20));
            let hovered = render_settled(&mut view, area, 2);
            if !find_rail_glyphs(&hovered).is_empty() {
                collapsed_divider = true;
            }
        }
        assert!(
            collapsed_divider,
            "collapsed navigation rail divider should still reveal on hover"
        );
        view.stop();
        bridge::shutdown(&host);
        Ok(())
    }

    #[component]
    fn ControlsFixture() -> impl IntoElement {
        let ui_ctx = computed(|| {
            UiContext::from_metrics(
                DeviceKind::Handheld,
                InputMode::PointerKeyboard,
                NshSize { width: px(640.), height: px(160.) },
                Inset::ZERO,
                Some(600.),
            )
        });
        view()
            .size_full()
            .flex_col()
            .child(
                view()
                    .flex_row()
                    .child(ui_nsh::kit::controls::icon_button(
                        ui_ctx,
                        ui_nsh::tokens::icons::SETTINGS,
                        "设置长按倍速",
                        || false,
                        || false,
                        || {},
                    ))
                    .child(ui_nsh::kit::controls::icon_button(
                        ui_ctx,
                        ui_nsh::tokens::icons::UNDO,
                        "恢复默认",
                        || false,
                        || false,
                        || {},
                    )),
            )
            .child(ui_nsh::kit::sheet::volume_slider(
                ui_ctx,
                "test-volume",
                || 75,
                || false,
                |_| {},
            ))
    }

    #[test]
    fn terminal_buttons_and_slider_readout_render_concise_labels() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut options = AppOptions::default();
        options.data_dir = Some(tmp.path().join("nsh"));
        ui_nsh::set_terminal_graphics(false);
        let mut view = AppView::new(options);
        view.load(Root::of::<ControlsFixture>())?;
        let area = Rect::new(0, 0, 80, 10);
        let rendered = render_settled(&mut view, area, 4);
        let text: String = (0..area.height)
            .map(|y| row_text(&rendered, y, 0, area.width))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("长按"), "expected concise hold-speed caption:\n{text}");
        assert!(!text.contains("设置长按倍速"), "long accessibility label leaked:\n{text}");
        assert!(text.contains("↺"), "expected concise undo caption:\n{text}");
        assert!(text.contains("75%"), "expected numeric slider readout:\n{text}");
        view.stop();
        Ok(())
    }

    #[test]
    fn drain_input_batch_coalesces_motion_and_preserves_order() -> io::Result<()> {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent};
        use std::{cell::RefCell, collections::VecDeque};

        let mouse = |kind: MouseEventKind, column: u16, modifiers: KeyModifiers| {
            Event::Mouse(MouseEvent { kind, column, row: 10, modifiers })
        };

        let queue = RefCell::new(VecDeque::from([
            mouse(MouseEventKind::Moved, 1, KeyModifiers::NONE),
            mouse(MouseEventKind::Moved, 2, KeyModifiers::NONE),
            mouse(MouseEventKind::Drag(MouseButton::Left), 3, KeyModifiers::NONE),
            mouse(MouseEventKind::Drag(MouseButton::Left), 4, KeyModifiers::NONE),
            mouse(MouseEventKind::Drag(MouseButton::Left), 5, KeyModifiers::NONE),
            mouse(MouseEventKind::Drag(MouseButton::Left), 6, KeyModifiers::SHIFT),
            mouse(MouseEventKind::Drag(MouseButton::Left), 7, KeyModifiers::SHIFT),
            mouse(MouseEventKind::Drag(MouseButton::Right), 8, KeyModifiers::SHIFT),
            mouse(MouseEventKind::Up(MouseButton::Left), 8, KeyModifiers::NONE),
        ]));
        let mut polls = Vec::new();
        let mut processed = Vec::new();
        let stop = drain_input_batch(
            16,
            |coalesce| {
                polls.push(coalesce);
                Ok(!queue.borrow().is_empty())
            },
            || queue.borrow_mut().pop_front().ok_or_else(|| io::Error::other("empty")),
            |event| {
                processed.push(event);
                Ok(ControlFlow::Continue(()))
            },
            || true,
        )?;
        assert!(!stop);
        assert_eq!(polls, vec![true, true, true, true, true, true, true, true, false]);
        assert_eq!(
            processed,
            vec![
                BatchEvent::Event(mouse(MouseEventKind::Moved, 2, KeyModifiers::NONE)),
                BatchEvent::Event(mouse(MouseEventKind::Drag(MouseButton::Left), 5, KeyModifiers::NONE)),
                BatchEvent::Event(mouse(
                    MouseEventKind::Drag(MouseButton::Left),
                    7,
                    KeyModifiers::SHIFT
                )),
                BatchEvent::Event(mouse(
                    MouseEventKind::Drag(MouseButton::Right),
                    8,
                    KeyModifiers::SHIFT
                )),
                BatchEvent::Event(mouse(MouseEventKind::Up(MouseButton::Left), 8, KeyModifiers::NONE)),
            ]
        );

        let queue = RefCell::new(VecDeque::from([
            mouse(MouseEventKind::Drag(MouseButton::Left), 10, KeyModifiers::NONE),
            mouse(MouseEventKind::Drag(MouseButton::Right), 11, KeyModifiers::NONE),
            mouse(MouseEventKind::Moved, 12, KeyModifiers::NONE),
        ]));
        let mut processed = Vec::new();
        let stop = drain_input_batch(
            16,
            |_| Ok(!queue.borrow().is_empty()),
            || queue.borrow_mut().pop_front().ok_or_else(|| io::Error::other("empty")),
            |event| {
                processed.push(event);
                Ok(ControlFlow::Break(false))
            },
            || true,
        )?;
        assert!(!stop);
        assert_eq!(
            processed,
            vec![
                BatchEvent::Event(mouse(
                    MouseEventKind::Drag(MouseButton::Left),
                    10,
                    KeyModifiers::NONE
                )),
                BatchEvent::Event(mouse(
                    MouseEventKind::Drag(MouseButton::Right),
                    11,
                    KeyModifiers::NONE
                )),
            ]
        );
        assert_eq!(queue.borrow().len(), 1);

        let queue = RefCell::new(VecDeque::from([
            mouse(MouseEventKind::Drag(MouseButton::Left), 20, KeyModifiers::NONE),
            Event::FocusLost,
            mouse(MouseEventKind::Moved, 21, KeyModifiers::NONE),
        ]));
        let mut processed = Vec::new();
        let stop = drain_input_batch(
            16,
            |_| Ok(!queue.borrow().is_empty()),
            || queue.borrow_mut().pop_front().ok_or_else(|| io::Error::other("empty")),
            |event| {
                processed.push(event);
                Ok(ControlFlow::Break(false))
            },
            || true,
        )?;
        assert!(!stop);
        assert_eq!(
            processed,
            vec![
                BatchEvent::Event(mouse(
                    MouseEventKind::Drag(MouseButton::Left),
                    20,
                    KeyModifiers::NONE
                )),
                BatchEvent::Event(Event::FocusLost),
            ]
        );
        assert_eq!(queue.borrow().len(), 1);

        Ok(())
    }

    #[test]
    fn drain_input_batch_coalesces_wheel_bursts_and_flushes_on_boundaries() -> io::Result<()> {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
        use std::{cell::RefCell, collections::VecDeque};

        let wheel = |kind: MouseEventKind, column: u16, row: u16, modifiers: KeyModifiers| {
            Event::Mouse(MouseEvent { kind, column, row, modifiers })
        };
        let key_a = Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        let queue = RefCell::new(VecDeque::from([
            wheel(MouseEventKind::ScrollDown, 5, 10, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollDown, 5, 10, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollUp, 5, 10, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollDown, 5, 10, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollUp, 6, 10, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollDown, 6, 10, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollUp, 6, 10, KeyModifiers::SHIFT),
            wheel(MouseEventKind::ScrollUp, 6, 10, KeyModifiers::SHIFT),
            key_a.clone(),
            wheel(MouseEventKind::ScrollDown, 1, 2, KeyModifiers::NONE),
        ]));
        let mut processed = Vec::new();
        let stop = drain_input_batch(
            16,
            |_| Ok(!queue.borrow().is_empty()),
            || queue.borrow_mut().pop_front().ok_or_else(|| io::Error::other("empty")),
            |event| {
                processed.push(event);
                Ok(ControlFlow::Continue(()))
            },
            || true,
        )?;
        assert!(!stop);
        assert_eq!(
            processed,
            vec![
                BatchEvent::Wheel {
                    column: 5,
                    row: 10,
                    modifiers: KeyModifiers::NONE,
                    delta: 2
                },
                BatchEvent::Wheel {
                    column: 6,
                    row: 10,
                    modifiers: KeyModifiers::SHIFT,
                    delta: -2
                },
                BatchEvent::Event(key_a),
                BatchEvent::Wheel {
                    column: 1,
                    row: 2,
                    modifiers: KeyModifiers::NONE,
                    delta: 1
                },
            ]
        );

        let queue = RefCell::new(VecDeque::from([
            wheel(MouseEventKind::ScrollDown, 3, 4, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollDown, 3, 4, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollUp, 3, 5, KeyModifiers::NONE),
            wheel(MouseEventKind::ScrollUp, 3, 5, KeyModifiers::NONE),
        ]));
        let mut processed = Vec::new();
        let stop = drain_input_batch(
            16,
            |_| Ok(!queue.borrow().is_empty()),
            || queue.borrow_mut().pop_front().ok_or_else(|| io::Error::other("empty")),
            |event| {
                processed.push(event);
                Ok(ControlFlow::Break(false))
            },
            || true,
        )?;
        assert!(!stop);
        assert_eq!(
            processed,
            vec![
                BatchEvent::Wheel {
                    column: 3,
                    row: 4,
                    modifiers: KeyModifiers::NONE,
                    delta: 2
                },
                BatchEvent::Wheel {
                    column: 3,
                    row: 5,
                    modifiers: KeyModifiers::NONE,
                    delta: -1
                },
            ]
        );
        assert_eq!(queue.borrow().len(), 1);
        Ok(())
    }

    #[test]
    fn redraw_schedule_coalesces_status_updates_without_delaying_immediate_wakes() {
        let t0 = Instant::now();
        let mut schedule = RedrawSchedule::new(false);
        assert!(!schedule.should_draw(t0, None));
        assert_eq!(schedule.deadline(), None);

        schedule.mark_status(t0);
        assert!(!schedule.should_draw(t0, None));
        assert_eq!(schedule.deadline(), Some(t0 + STATUS_COALESCE));

        let t1 = t0 + Duration::from_millis(2);
        schedule.mark_immediate();
        assert!(schedule.should_draw(t1, None));
        assert_eq!(schedule.deadline(), None);
        schedule.clear();
        assert!(!schedule.should_draw(t1, None));

        schedule.mark_status(t1);
        let t2 = t1 + Duration::from_millis(3);
        schedule.mark_status(t2);
        assert_eq!(schedule.deadline(), Some(t1 + STATUS_COALESCE));
        assert!(!schedule.should_draw(t1 + Duration::from_millis(7), None));
        assert!(schedule.should_draw(t1 + STATUS_COALESCE, None));
        schedule.clear();
        assert_eq!(schedule.deadline(), None);

        let t3 = t1 + Duration::from_millis(10);
        schedule.mark_status(t3);
        let view_due = t3 + Duration::from_millis(1);
        assert!(!schedule.should_draw(t3, Some(view_due)));
        assert!(schedule.should_draw(view_due, Some(view_due)));
        schedule.clear();
        assert!(!schedule.should_draw(t3 + STATUS_COALESCE, None));
    }
}
