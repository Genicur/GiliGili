use std::{
    io,
    ops::ControlFlow,
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use media_core::playback::{
    Command, Direction, Phase, Status, SubtitleFile, VOLUME_STEP, Volume, VolumeSteps, step_rate,
};
use mobile_client::preferences::{Preferences, appearance::AppearanceMode, format_rate};
use ratatui_core::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
    terminal::Terminal,
};
use ui_model::{
    design::theme::Palette,
    format::{clock, format_time, seek_position},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    graphics::{Graphics, cell_pixels},
    output::TermBackend,
    overlay::blocks::CaptionCache,
    palette::{Action, Palette as CommandPanel, Playback},
    video::Player,
};

struct Controls {
    title: String,
    status: Status,
    subtitle: Option<PathBuf>,
    captions: bool,
    volume: Volume,
    muted: bool,
    rate: u16,
    rates: Vec<u16>,
    step: f64,
    full: bool,
    revision: u64,
    drag: Option<(f64, Instant)>,
    seek: Option<f64>,
    buttons: Vec<(Rect, char)>,
    hover: Option<Position>,
    hide_at: Option<Instant>,
    feedback: Option<String>,
    panel: Option<CommandPanel>,
}

impl Controls {
    fn new(title: String, subtitle: Option<PathBuf>, prefs: &Preferences) -> Self {
        Self {
            title,
            subtitle,
            captions: false,
            volume: prefs.volume(),
            muted: prefs.muted,
            rate: prefs.rate_percent,
            rates: prefs.playback_rates(false, prefs.rate_percent),
            step: f64::from(prefs.skip_seconds),
            status: Status::default(),
            full: false,
            revision: 0,
            drag: None,
            seek: None,
            buttons: Vec::new(),
            hover: None,
            hide_at: None,
            feedback: None,
            panel: None,
        }
    }

    fn inline_area(&self, mut bounds: Rect) -> Rect {
        if bounds.height >= 4 {
            bounds.y += 1;
            bounds.height -= 1;
        }
        bounds.height -= bounds.height.saturating_sub(1).min(2);
        bounds
    }

    fn caption_bottom(&self, bounds: Rect) -> f64 {
        if self.full && self.visible() && bounds.height > 0 {
            let bottom = self.inline_area(bounds).bottom().saturating_sub(bounds.y);
            100. * f64::from(bottom) / f64::from(bounds.height)
        } else {
            100.
        }
    }

    fn area(&self, bounds: Rect) -> Rect {
        if self.full {
            bounds
        } else {
            self.inline_area(bounds)
        }
    }

    fn visible(&self) -> bool {
        !self.full
            || self.panel.is_some()
            || self.drag.is_some()
            || self.hover.is_some()
            || self.hide_at.is_some()
            || matches!(self.status.phase, Phase::Loading | Phase::Ended | Phase::Buffering)
    }

    fn reveal(&mut self) {
        self.hide_at = Some(Instant::now() + Duration::from_secs(2));
    }

    fn expire(&mut self, now: Instant) -> bool {
        if self.hide_at.is_some_and(|at| at <= now) {
            self.hide_at = None;
            return self.feedback.take().is_some() || !self.visible();
        }
        false
    }

    fn next_deadline(&self) -> Option<Instant> {
        let drag = self.drag.map(|(_, last)| last + Duration::from_millis(180));
        match (self.hide_at, drag) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn reset_pointer(&mut self) {
        self.drag = None;
        self.hover = None;
        self.buttons.clear();
    }

    fn pointer(&mut self, bounds: Rect, at: Position) -> bool {
        let hidden = !self.visible();
        if self.feedback.is_none() {
            self.reveal();
        }
        let previous = self.hover;
        self.hover = (bounds.contains(at)
            && ((bounds.height >= 4 && at.y == bounds.y)
                || (bounds.height >= 3 && at.y == bounds.bottom() - 2)
                || (bounds.height >= 2 && at.y == bounds.bottom() - 1)))
            .then_some(at);
        hidden || self.hover != previous
    }

    fn target(&self, bounds: Rect, col: u16) -> f64 {
        let width = bounds.width.saturating_sub(1).max(1);
        self.status.duration * f64::from(col.saturating_sub(bounds.x).min(width)) / f64::from(width)
    }

    fn escape(&self) -> char {
        if self.full { 'f' } else { 'q' }
    }

    fn resize(&self, bounds: Rect, (width, height): (u32, u32)) -> [u32; 2] {
        let area = self.area(bounds);
        [width * u32::from(area.width), height * u32::from(area.height)]
    }

    fn timeline_column(&self, bounds: Rect) -> u16 {
        if bounds.width == 0 {
            return 0;
        }
        let duration = self.status.duration.max(0.001);
        bounds.x
            + (f64::from(bounds.width - 1) * (self.position() / duration).clamp(0., 1.)).round() as u16
    }

    fn apply_status(&mut self, status: Status, bounds: Rect, kitty: bool) -> bool {
        let was_visible = self.visible();
        let prev_phase = self.status.phase.clone();
        let prev_sec = self.position() as u64;
        let prev_dur = self.status.duration as u64;
        let prev_col = self.timeline_column(bounds);
        let prev_seekable = self.status.seekable;
        let prev_sub_err = self.status.subtitle_error.is_some();
        let sub_changed = !kitty && self.status.subtitle_text != status.subtitle_text;
        if status.seek_revision >= self.revision {
            self.seek = None;
        }
        self.status = status;
        let now_visible = self.visible();
        if prev_phase != self.status.phase || was_visible != now_visible || sub_changed {
            return true;
        }
        if !now_visible {
            return false;
        }
        prev_sec != self.position() as u64
            || prev_dur != self.status.duration as u64
            || prev_col != self.timeline_column(bounds)
            || prev_seekable != self.status.seekable
            || prev_sub_err != self.status.subtitle_error.is_some()
    }

    fn position(&self) -> f64 {
        self.drag
            .map(|(time, _)| time)
            .or(self.seek)
            .unwrap_or(self.status.position)
    }

    fn scrub(&mut self, player: &mut Player, seconds: f64) {
        if self.status.seekable && self.status.duration > 0. {
            let position = seconds.clamp(0., self.status.duration);
            self.seek = Some(position);
            self.revision = player.seek(position);
        }
    }

    fn captions(&mut self, player: &Player) {
        if let Some(path) = &self.subtitle {
            self.captions = !self.captions;
            player.send(Command::SetSubtitle {
                file: self.captions.then(|| SubtitleFile::Local(path.clone())),
                secondary: None,
                delay: Default::default(),
                revision: u64::from(self.captions),
            });
        }
    }

    fn set_volume(&mut self, player: &Player, level: u16) {
        self.volume.level = level.min(self.volume.limit);
        self.muted = false;
        player.send(Command::SetVolume(self.volume.level));
        player.set_muted(false);
        self.feedback = Some(format!("音量 {}%", self.volume.level));
    }

    fn set_rate(&mut self, player: &Player, rate: u16) {
        self.rate = rate;
        player.send(Command::SetSpeed(f64::from(rate) / 100.));
        self.feedback = Some(format!("倍速 {}", format_rate(rate)));
    }

    fn destination(&self, seconds: f64, relative: bool) -> Result<f64, &'static str> {
        if !self.status.seekable {
            return Err("暂时无法跳转");
        }
        let target = if relative {
            self.position() + seconds
        } else {
            seconds
        };
        if target < 0. {
            return Err("时间早于视频起点");
        }
        seek_position(&target.to_string(), self.status.duration)
    }

    fn handle_wheel(&mut self, bounds: Rect, column: u16, row: u16, delta: i16, player: &Player) {
        if delta == 0 {
            return;
        }
        self.pointer(bounds, Position::new(column, row));
        self.reveal();
        self.feedback = None;
        let mut vol = self.volume;
        let step = if delta < 0 { VOLUME_STEP } else { -VOLUME_STEP };
        let mut steps = VolumeSteps::default();
        for _ in 0..delta.unsigned_abs() {
            vol.level = steps.step(vol, step);
        }
        self.set_volume(player, vol.level);
    }

    fn handle(&mut self, event: Event, bounds: Rect, cell_px: (u32, u32), player: &mut Player) -> bool {
        if let Some(panel) = &mut self.panel {
            let Some(action) = panel.handle(event) else {
                return false;
            };
            match action {
                Action::Press(KeyCode::Char(key), _) => {
                    self.panel = None;
                    return self.key(key, bounds, cell_px, player);
                }
                Action::Key(key @ ("play" | "pause")) => player.set_playing(&self.status, key == "play"),
                Action::Speed(rate) => self.set_rate(player, rate),
                Action::Volume(level) => self.set_volume(player, level),
                Action::Seek { seconds, relative } => match self.destination(seconds, relative) {
                    Ok(target) => {
                        self.scrub(player, target);
                        self.feedback = Some(format!("跳转 {}", format_time(target)));
                    }
                    Err(message) => {
                        if let Some(panel) = &mut self.panel {
                            panel.reject(message);
                        }
                        return false;
                    }
                },
                Action::Quit => return true,
                _ => {}
            }
            self.panel = None;
            self.reveal();
            return false;
        }
        let visible = self.visible();
        let key = match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                KeyCode::Esc => self.escape(),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => 'q',
                KeyCode::Char('k' | 'p') if k.modifiers.contains(KeyModifiers::CONTROL) => ':',
                KeyCode::Char(c)
                    if !k
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) =>
                {
                    c
                }
                KeyCode::Enter => ' ',
                KeyCode::Left => 'h',
                KeyCode::Right => 'l',
                KeyCode::Down => 'j',
                KeyCode::Up => 'k',
                KeyCode::Home => '0',
                KeyCode::End => 'G',
                _ => return false,
            },
            Event::Mouse(m) => {
                let at = Position::new(m.column, m.row);
                let target = self.target(bounds, m.column);
                if !matches!(m.kind, MouseEventKind::Up(_)) {
                    self.pointer(bounds, at);
                }
                match m.kind {
                    MouseEventKind::Down(MouseButton::Left) if bounds.contains(at) => {
                        if visible && bounds.height >= 3 && m.row == bounds.bottom() - 2 {
                            if self.status.seekable && self.status.duration > 0. {
                                self.drag = Some((target, Instant::now()));
                            }
                            return false;
                        }
                        if visible
                            && let Some((_, key)) =
                                self.buttons.iter().find(|(rect, _)| rect.contains(at))
                        {
                            *key
                        } else if !visible || self.hover.is_none() {
                            ' '
                        } else {
                            return false;
                        }
                    }
                    MouseEventKind::Drag(MouseButton::Left) => {
                        if let Some((position, last)) = &mut self.drag {
                            *position = target;
                            if last.elapsed() >= Duration::from_millis(180) {
                                *last = Instant::now();
                                self.scrub(player, target);
                            }
                        }
                        return false;
                    }
                    MouseEventKind::Up(MouseButton::Left) if self.drag.take().is_some() => {
                        self.pointer(bounds, at);
                        self.scrub(player, target);
                        return false;
                    }
                    MouseEventKind::ScrollUp => 'k',
                    MouseEventKind::ScrollDown => 'j',
                    MouseEventKind::ScrollLeft => 'h',
                    MouseEventKind::ScrollRight => 'l',
                    MouseEventKind::Down(MouseButton::Right) => 'f',
                    _ => return false,
                }
            }
            Event::FocusLost => {
                self.reset_pointer();
                self.hide_at = None;
                self.feedback = None;
                return false;
            }
            Event::FocusGained => {
                self.reveal();
                return false;
            }
            _ => return false,
        };
        self.key(key, bounds, cell_px, player)
    }

    fn key(&mut self, key: char, bounds: Rect, cell_px: (u32, u32), player: &mut Player) -> bool {
        self.reveal();
        self.feedback = None;
        match key {
            ':' | '：' | '?' | '？' => {
                self.reset_pointer();
                let context = Playback::File { subtitles: self.subtitle.is_some() };
                self.panel = Some(CommandPanel::commands(context, matches!(key, '?' | '？'), &[]));
            }
            'q' | 'Q' => return true,
            ' ' if self.status.phase == Phase::Ended || player.resuming() => {
                player.set_playing(&self.status, !player.resuming());
            }
            ' ' => player.send(Command::TogglePause),
            'f' => {
                self.full = !self.full;
                self.reset_pointer();
                player.resize(self.resize(bounds, cell_px));
            }
            'c' => {
                self.captions(player);
                self.feedback = Some(
                    match (self.subtitle.is_some(), self.captions) {
                        (false, _) => "未找到同名字幕",
                        (_, true) => "字幕已开启",
                        _ => "字幕已关闭",
                    }
                    .into(),
                );
            }
            'm' if self.volume.level == 0 => self.set_volume(player, 25),
            'm' => {
                self.muted = !self.muted;
                player.set_muted(self.muted);
            }
            'j' | 'k' => {
                let delta = if key == 'k' { VOLUME_STEP } else { -VOLUME_STEP };
                self.set_volume(player, VolumeSteps::default().step(self.volume, delta));
            }
            'h' => self.scrub(player, self.position() - self.step),
            'l' => self.scrub(player, self.position() + self.step),
            'G' => self.scrub(player, self.status.duration),
            'g' | '0'..='9' => {
                self.scrub(player, f64::from(key.to_digit(10).unwrap_or(0)) * self.status.duration / 10.)
            }
            ',' | '.' | 'z' | '-' | '+' | '=' => {
                let rate = match key {
                    ',' | '-' => step_rate(&self.rates, self.rate, Direction::Backward),
                    'z' => Some(100),
                    _ => step_rate(&self.rates, self.rate, Direction::Forward),
                };
                if let Some(rate) = rate {
                    self.set_rate(player, rate);
                }
            }
            _ => {}
        }
        match key {
            'm' if self.muted => self.feedback = Some("已静音".into()),
            'm' => self.feedback = Some(format!("音量 {}%", self.volume.level)),
            'h' | 'l' | 'G' | 'g' | '0'..='9' => {
                self.feedback = Some(if self.status.seekable && self.status.duration > 0. {
                    format!("跳转 {}", format_time(self.position()))
                } else {
                    "暂时无法跳转".into()
                });
            }
            _ => {}
        }
        false
    }

    fn timeline(&self, buffer: &mut Buffer, theme: Palette, base: Style) {
        let bounds = buffer.area;
        let y = bounds.bottom() - 2;
        let duration = self.status.duration.max(0.001);
        let column = |seconds: f64| {
            bounds.x + (f64::from(bounds.width - 1) * (seconds / duration).clamp(0., 1.)).round() as u16
        };
        let cursor = column(self.position());
        let preview = self.drag.map(|(target, _)| target).or_else(|| {
            self.hover
                .filter(|point| point.y == y && self.status.seekable && self.status.duration > 0.)
                .map(|point| self.target(bounds, point.x))
        });
        let rgb = Color::from_u32;
        let accent = base.fg(rgb(theme.accent_ink));
        for x in bounds.x..bounds.right() {
            let cell = &mut buffer[(x, y)];
            cell.reset();
            let mut style = if x <= cursor {
                accent
            } else {
                base.fg(rgb(theme.base.scrollbar_hover))
            };
            if preview.is_some() {
                style = style.add_modifier(Modifier::BOLD);
            }
            cell.set_char(if x == cursor { '●' } else { '━' }).set_style(style);
        }
        if let Some(seconds) = preview {
            let x = column(seconds);
            let label = format!(" {} ", format_time(seconds));
            let len = label.len() as u16;
            let tip = if bounds.right() - x > len {
                Some(x + 1)
            } else if x - bounds.x >= len {
                Some(x - len)
            } else {
                None
            };
            buffer[(x, y)]
                .set_char('●')
                .set_style(accent.add_modifier(Modifier::BOLD));
            if let Some(col) = tip {
                buffer.set_string(col, y, label, base.bg(rgb(theme.accent.selection)));
            }
        }
    }

    fn paint(&mut self, buffer: &mut Buffer, theme: Palette, rate_width: u16) {
        self.buttons.clear();
        let bounds = buffer.area;
        if !self.visible() || bounds.is_empty() || bounds.height < 2 {
            return;
        }
        let rgb = Color::from_u32;
        let base = Style::new().bg(rgb(theme.base.chrome)).fg(rgb(theme.base.ink));
        let muted = base.fg(rgb(theme.base.muted));
        let accent = base.fg(rgb(theme.accent_ink)).add_modifier(Modifier::BOLD);
        let width = bounds.width;
        let bottom = bounds.bottom() - 1;
        if bounds.height >= 3 {
            self.timeline(buffer, theme, base);
        }
        let time = clock(self.position() as u64);
        let mut button = |buffer: &mut Buffer, x: u16, y: u16, label: &str, key, style| {
            let rect = Rect::new(x, y, label.width() as u16, 1);
            let style = if self.hover.is_some_and(|at| rect.contains(at)) {
                accent.bg(rgb(theme.accent.selection))
            } else {
                style
            };
            buffer.set_string(x, y, label, style);
            self.buttons.push((rect, key));
            rect.right()
        };
        let blank = |buffer: &mut Buffer, y| {
            for col in bounds.x..bounds.right() {
                let cell = &mut buffer[(col, y)];
                cell.reset();
                cell.set_style(base);
            }
        };
        if bounds.height >= 4 {
            blank(buffer, bounds.y);
            let mut end = bounds.right();
            if width >= 20 {
                end -= 8;
                button(buffer, end, bounds.y, " q 退出 ", 'q', muted);
            }
            if width >= 45 {
                end -= 8;
                button(buffer, end, bounds.y, " : 命令 ", ':', base);
            }
            if width >= 56 {
                end -= 8;
                button(buffer, end, bounds.y, " ? 速查 ", '?', muted);
            }
            let mut x = bounds.x;
            if width >= 32 {
                (x, _) = buffer.set_stringn(x, bounds.y, " GiliGili  ", usize::from(width), accent);
            }
            let (label, style) = self
                .feedback
                .as_deref()
                .map_or((self.title.as_str(), base), |s| (s, accent));
            let title_end = if self.feedback.is_none() && rate_width > 0 {
                end.saturating_sub(rate_width + 1)
            } else {
                end
            };
            let room = usize::from(title_end.saturating_sub(x));
            if room > 0 {
                let text = crate::palette::find::elide(label, room);
                buffer.set_stringn(x, bounds.y, &text, room, style);
            }
        }
        blank(buffer, bottom);
        let compact = width < 52;
        let mut end = bounds.right();
        if width >= 6 {
            let full = match (self.full, compact) {
                (_, true) => " f ",
                (true, _) => " f 还原 ",
                _ => " f 全屏 ",
            };
            end -= full.width() as u16;
            button(buffer, end, bottom, full, 'f', base);
        }
        let action = match self.status.phase {
            Phase::Playing if compact => " Ⅱ ",
            _ if compact => " ▶ ",
            Phase::Loading => " 加载中 ",
            Phase::Buffering => " 缓冲中 ",
            Phase::Playing => " Ⅱ 暂停 ",
            Phase::Paused => " ▶ 播放 ",
            Phase::Ended => " ↻ 重播 ",
            Phase::Failed(_) => " 失败 ",
        };
        let time = if width < 22 {
            time
        } else {
            format!("{time} / {}", clock(self.status.duration as u64))
        };
        let volume = if self.muted {
            " m 静音 ".to_string()
        } else {
            format!(" m {}% ", self.volume.level)
        };
        let rate = format!(" {} ", format_rate(self.rate));
        let caption = if self.status.subtitle_error.is_some() {
            " 字幕错误 "
        } else if self.captions {
            " c 字幕开 "
        } else {
            " c 字幕关 "
        };
        let mut x = bounds.x;
        let mut group = |items: &[(&str, char, Style)]| {
            let width = items.iter().map(|(label, _, _)| label.width()).sum::<usize>();
            if width > usize::from(end - x) {
                return false;
            }
            for &(label, key, style) in items {
                x = button(buffer, x, bottom, label, key, style);
            }
            true
        };
        group(&[(action, ' ', accent)]);
        group(&[(&time, ' ', base)]);
        group(&[(&volume, 'm', base)]);
        if compact || !group(&[(" − ", ',', muted), (&rate, 'z', base), (" + ", '.', muted)]) {
            group(&[(&rate, 'z', base)]);
        }
        if self.subtitle.is_some() && !group(&[(caption, 'c', muted)]) {
            group(&[(" c ", 'c', if self.captions { accent } else { muted })]);
        }
        if !group(&[(" ← 快退 ", 'h', muted), (" → 快进 ", 'l', muted)]) {
            group(&[(" ← ", 'h', muted), (" → ", 'l', muted)]);
        }
        group(&[(" ↓ 音量 ", 'j', muted), (" ↑ 音量 ", 'k', muted)]);
    }
}

pub fn play(
    path: PathBuf,
    kitty: bool,
    signals: &crate::Signals,
    session: &mut crate::Session,
    waiter: &crate::output::Waiter,
    fps: bool,
) -> io::Result<()> {
    let mut rate = crate::status::Rate::default();
    let title: String = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let prefs = mobile_client::load_preferences().unwrap_or_default();
    let subtitle = ["srt", "ass", "vtt"]
        .into_iter()
        .map(|ext| path.with_extension(ext))
        .find(|file| file != &path && file.is_file());
    let mut controls = Controls::new(title, subtitle, &prefs);
    let mut graphics = Graphics::new(kitty);
    let theme = prefs.appearance.palette(
        prefs.appearance.active_seed(prefs.visuals),
        prefs.appearance.mode != AppearanceMode::Light,
    );
    let mut output = crate::output::Output::new();
    let mut out = output.writer();
    let mut terminal = Terminal::new(TermBackend::new(out.clone()))?;
    let mut bounds = Rect::from(terminal.size()?);
    let mut cell_px = cell_pixels();
    let mut player = Player::file(path, controls.resize(bounds, cell_px), &prefs, kitty, waiter.wake())
        .map_err(io::Error::other)?;
    controls.captions(&player);
    let mut caption_cache = CaptionCache::default();
    let mut image = None;
    let mut serial = 0;
    let mut dirty = true;
    let mut present_frame = false;
    let mut ready = true;
    let mut reset = crate::Reset::None;
    let mut result = Ok(());
    let mut caption_bottom = 100.;
    while !signals.quit.load(Ordering::Relaxed) && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        waiter.clear();
        #[cfg(unix)]
        if signals.suspend.swap(false, Ordering::AcqRel) {
            let playing = matches!(controls.status.phase, Phase::Playing);
            if playing {
                player.send(Command::SetPaused(true));
            }
            player.set_visible(false);
            let _ = graphics.clear(&mut out);
            if !output.drain(Duration::from_millis(80)).unwrap_or(false) {
                output.abort();
            }
            ready = true;
            session.suspend()?;
            signals.resumed.store(false, Ordering::Release);
            terminal.backend_mut().reset_state();
            bounds = Rect::from(terminal.size()?);
            cell_px = cell_pixels();
            controls.reset_pointer();
            controls.reveal();
            player.resize(controls.resize(bounds, cell_px));
            player.set_visible(true);
            if playing {
                player.send(Command::SetPaused(false));
            }
            reset = crate::Reset::Clear;
            dirty = true;
            continue;
        }
        #[cfg(unix)]
        if signals.resumed.swap(false, Ordering::AcqRel) {
            session.resume()?;
            terminal.backend_mut().reset_state();
            bounds = Rect::from(terminal.size()?);
            cell_px = cell_pixels();
            controls.reset_pointer();
            controls.reveal();
            player.resize(controls.resize(bounds, cell_px));
            reset = crate::Reset::Clear;
            dirty = true;
        }
        let now = Instant::now();
        dirty |= controls.expire(now);
        let mut failed = None;
        while let Some(update) = player.poll() {
            if let Some(status) = update.status {
                if let Phase::Failed(error) = status.phase {
                    failed = Some(error);
                    break;
                }
                dirty |= controls.apply_status(status, bounds, kitty);
            }
            if let Some(frame) = update.frame {
                image = Some(frame);
                serial += 1;
                present_frame |= kitty;
                dirty |= !kitty;
            }
        }
        if let Some(error) = failed {
            result = Err(io::Error::other(error));
            break;
        }
        let area = controls.area(bounds);
        if kitty && caption_bottom != controls.caption_bottom(bounds) {
            caption_bottom = controls.caption_bottom(bounds);
            player.set_caption_bottom(caption_bottom);
        }
        dirty |= fps && rate.update(image.as_ref().map(|f| (serial, f.width, f.height)));
        let retry_due = graphics.retry_deadline().is_some_and(|due| due <= now);
        let present_kitty = kitty && image.is_some() && (dirty || present_frame || retry_due);
        if ready && (dirty || present_kitty) {
            out.sync(|out| {
                if dirty {
                    match std::mem::replace(&mut reset, crate::Reset::None) {
                        crate::Reset::None => {}
                        crate::Reset::Resize => {
                            graphics.invalidate_placement();
                            terminal.resize(bounds)?;
                        }
                        crate::Reset::Clear => {
                            graphics.clear(out)?;
                            terminal.resize(bounds)?;
                        }
                    }
                    terminal.draw(|frame| {
                        if !kitty && let Some(video) = &image {
                            graphics.draw_cached(
                                area,
                                frame.buffer_mut(),
                                serial,
                                video.width,
                                video.height,
                                &video.rgb,
                            );
                            if controls.captions
                                && let Some(text) = &controls.status.subtitle_text
                            {
                                crate::overlay::blocks::caption_cached(
                                    frame.buffer_mut(),
                                    if controls.visible() {
                                        controls.inline_area(bounds)
                                    } else {
                                        area
                                    },
                                    text,
                                    Default::default(),
                                    &mut caption_cache,
                                );
                            }
                        }
                        controls.paint(frame.buffer_mut(), theme, if fps { rate.width() } else { 0 });
                        if fps && bounds.height >= 4 && controls.feedback.is_none() {
                            let offset = controls
                                .buttons
                                .iter()
                                .filter(|(rect, _)| rect.y == bounds.y)
                                .map(|(rect, _)| bounds.right() - rect.x + 1)
                                .max()
                                .unwrap_or_default();
                            rate.draw(frame.buffer_mut(), theme, offset);
                        }
                        if let Some(panel) = &mut controls.panel
                            && let Some(cursor) = panel.draw(bounds, frame.buffer_mut(), theme)
                        {
                            frame.set_cursor_position(cursor);
                        }
                    })?;
                }
                if present_kitty && let Some(frame) = &image {
                    graphics.present(out, area, serial, frame.width, frame.height, &frame.rgb)?;
                }
                Ok(())
            })?;
            dirty = false;
            present_frame = false;
        }
        let was_ready = ready;
        ready = output.drain(Duration::from_millis(5))?;
        if ready && !was_ready {
            continue;
        }
        let deadline = [
            controls.next_deadline(),
            fps.then(|| rate.next_deadline()).flatten(),
            graphics.retry_deadline(),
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
            crate::output::Wait::Closed => break,
            crate::output::Wait::Wake => {}
            crate::output::Wait::Input => {
                let stop = crate::drain_input_batch(
                    16,
                    |coalesce| waiter.poll_input(coalesce),
                    event::read,
                    |batch_event| {
                        match batch_event {
                            crate::BatchEvent::Wheel { column, row, delta, .. } => {
                                if let Some(panel) = &mut controls.panel {
                                    panel.handle_wheel(column, row, delta);
                                } else {
                                    controls.handle_wheel(bounds, column, row, delta, &player);
                                }
                                dirty = true;
                            }
                            crate::BatchEvent::Event(ev) => match ev {
                                Event::Resize(..) => {
                                    terminal.backend_mut().invalidate_size();
                                    bounds = Rect::from(terminal.size()?);
                                    cell_px = cell_pixels();
                                    reset = reset.max(crate::Reset::Resize);
                                    controls.reset_pointer();
                                    controls.reveal();
                                    player.resize(controls.resize(bounds, cell_px));
                                    dirty = true;
                                    return Ok(ControlFlow::Break(false));
                                }
                                Event::Mouse(m)
                                    if m.kind == MouseEventKind::Moved && controls.panel.is_none() =>
                                {
                                    dirty |= controls.pointer(bounds, Position::new(m.column, m.row));
                                }
                                Event::Mouse(m)
                                    if matches!(
                                        m.kind,
                                        MouseEventKind::Moved | MouseEventKind::Up(_)
                                    ) && controls.panel.is_some() =>
                                {
                                    if let Some(panel) = &mut controls.panel {
                                        let before = panel.hover_state();
                                        let _ = panel.handle(Event::Mouse(m));
                                        dirty |= m.kind == MouseEventKind::Moved
                                            && before != panel.hover_state();
                                    }
                                }
                                event => {
                                    #[cfg(unix)]
                                    if controls.panel.is_none() && crate::input::suspend(&event) {
                                        signals.suspend.store(true, Ordering::Release);
                                        return Ok(ControlFlow::Break(false));
                                    }
                                    let had_panel = controls.panel.is_some();
                                    let was_full = controls.full;
                                    if controls.handle(event, bounds, cell_px, &mut player) {
                                        return Ok(ControlFlow::Break(true));
                                    }
                                    dirty = true;
                                    if controls.panel.is_some() != had_panel
                                        || controls.full != was_full
                                        || controls
                                            .panel
                                            .as_ref()
                                            .is_some_and(CommandPanel::needs_layout)
                                    {
                                        return Ok(ControlFlow::Break(false));
                                    }
                                }
                            },
                        }
                        Ok(ControlFlow::Continue(()))
                    },
                    || {
                        #[cfg(unix)]
                        let suspended = signals.suspend.load(Ordering::Relaxed);
                        #[cfg(not(unix))]
                        let suspended = false;
                        !suspended && !signals.quit.load(Ordering::Relaxed)
                    },
                )?;
                if stop {
                    break;
                }
            }
        }
    }
    graphics.clear(&mut out)?;
    output.drain(Duration::from_millis(140))?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Controls, Palette) {
        let prefs = Preferences::default();
        let mut controls = Controls::new("本地视频 🎬.mp4".into(), None, &prefs);
        controls.status.phase = Phase::Playing;
        controls.status.seekable = true;
        controls.status.duration = 120.;
        controls.status.position = 30.;
        (controls, prefs.appearance.palette(None, true))
    }

    #[test]
    fn fullscreen_overlay_uses_the_same_video_bounds_until_escape() {
        let (mut controls, theme) = fixture();
        let screen = Rect::new(0, 0, 84, 23);
        assert_eq!(controls.area(screen), Rect::new(0, 1, 84, 20));
        assert_eq!(controls.escape(), 'q');
        controls.full = true;
        assert_eq!(controls.escape(), 'f');
        assert_eq!(controls.area(screen), screen);
        assert!(!controls.visible());
        assert_eq!(controls.caption_bottom(screen), 100.);
        assert!(controls.pointer(screen, Position::new(10, 7)));
        assert_eq!(controls.caption_bottom(screen), 2100. / 23.);
        let mut frame = Buffer::empty(screen);
        for cell in &mut frame.content {
            cell.set_char('▀');
        }
        controls.paint(&mut frame, theme, 0);
        assert_eq!(controls.area(screen), screen);
        assert_eq!(frame[(0, 7)].symbol(), "▀");
        assert!(frame.content.iter().take(84).all(|cell| cell.symbol() != "▀"));
        assert_ne!(frame[(0, 0)].bg, Color::Reset);
        assert!(controls.expire(Instant::now() + Duration::from_secs(3)));
        assert_eq!(controls.area(screen), screen);
        let mut frame = Buffer::empty(screen);
        controls.paint(&mut frame, theme, 0);
        assert!(controls.buttons.is_empty());
        assert!(frame.content.iter().all(|cell| cell.bg == Color::Reset));
    }

    #[test]
    fn hovering_previews_time_without_seeking_and_dragging_overrides_it() {
        let (mut controls, theme) = fixture();
        let screen = Rect::new(0, 0, 61, 18);
        let row = screen.bottom() - 2;
        let mut frame = Buffer::empty(screen);
        assert!(controls.pointer(screen, Position::new(30, row)));
        controls.paint(&mut frame, theme, 0);
        let text =
            |frame: &Buffer| (0..screen.width).map(|x| frame[(x, row)].symbol()).collect::<String>();
        assert!(text(&frame).contains("01:00"));
        assert_eq!(controls.position(), 30.);
        assert!(controls.seek.is_none());
        controls.drag = Some((controls.target(screen, u16::MAX), Instant::now()));
        controls.paint(&mut frame, theme, 0);
        assert!(text(&frame).contains("02:00"));
        assert_eq!(controls.position(), 120.);
        controls.reset_pointer();
        assert_eq!(controls.position(), 30.);
    }

    #[test]
    fn time_commands_check_bounds_and_use_the_pending_seek() {
        let (mut controls, _) = fixture();
        assert_eq!(controls.destination(-30., true), Ok(0.));
        assert!(controls.destination(-31., true).is_err());
        assert!(controls.destination(120.5, false).is_err());
        controls.seek = Some(60.5);
        assert_eq!(controls.destination(12., true), Ok(72.5));
        assert_eq!(controls.destination(12., false), Ok(12.));
        controls.status.seekable = false;
        assert!(controls.destination(0., false).is_err());
    }

    #[test]
    fn seeking_speed_and_volume_steps_are_always_in_pairs() {
        let (mut controls, theme) = fixture();
        controls.subtitle = Some(PathBuf::from("test.srt"));
        for width in 25..105 {
            controls.paint(&mut Buffer::empty(Rect::new(0, 0, width, 16)), theme, 0);
            let visible = |key| controls.buttons.iter().any(|(_, action)| *action == key);
            for (left, right) in [('h', 'l'), ('j', 'k'), (',', '.')] {
                assert_eq!(visible(left), visible(right), "{left} / {right} at {width}");
            }
        }
    }

    #[test]
    fn narrow_player_keeps_hover_and_hit_regions_inside_the_terminal() {
        let (mut controls, theme) = fixture();
        for (width, height) in [(0, 0), (1, 1), (2, 2), (6, 3), (20, 4), (38, 10), (90, 25)] {
            let screen = Rect::new(0, 0, width, height);
            let mut frame = Buffer::empty(screen);
            controls.reset_pointer();
            controls.paint(&mut frame, theme, 0);
            for (rect, _) in &controls.buttons {
                assert_eq!(rect.intersection(screen), *rect);
            }
            if width >= 6 {
                let at = Position::new(width - if width < 52 { 2 } else { 7 }, height - 1);
                assert!(
                    controls
                        .buttons
                        .iter()
                        .any(|(area, key)| *key == 'f' && area.contains(at))
                );
                assert!(controls.pointer(screen, at));
                controls.paint(&mut frame, theme, 0);
                assert_eq!(frame[at].bg, Color::from_u32(theme.accent.selection));
            }
        }
    }

    #[test]
    fn long_cjk_title_elides_cleanly_before_fps_badge() {
        let (mut controls, theme) = fixture();
        controls.title = "超长中文视频标题测试截断与帧率徽章不重叠.mp4".into();
        let screen = Rect::new(0, 0, 66, 12);
        let mut frame = Buffer::empty(screen);
        controls.paint(&mut frame, theme, 18);
        let row: String = (0..screen.width).map(|x| frame[(x, 0)].symbol()).collect();
        assert!(row.contains('…'), "{row}");
        let end = controls
            .buttons
            .iter()
            .filter(|(rect, _)| rect.y == 0)
            .map(|(rect, _)| rect.x)
            .min()
            .unwrap_or(screen.width);
        let reserved: String = (end - 19..end).map(|x| frame[(x, 0)].symbol()).collect();
        assert!(reserved.trim().is_empty(), "{reserved:?}");
    }

    #[test]
    fn status_ticks_only_dirty_when_visible_clock_column_or_state_changes() {
        let (mut controls, _) = fixture();
        let bounds = Rect::new(0, 0, 80, 24);
        let mut next = controls.status.clone();
        next.position = 30.15;
        assert!(!controls.apply_status(next.clone(), bounds, true));
        next.position = 31.05;
        assert!(controls.apply_status(next.clone(), bounds, true));
        next.position = 31.20;
        assert!(controls.apply_status(next.clone(), bounds, true));
        next.position = 31.30;
        assert!(!controls.apply_status(next.clone(), bounds, false));
        next.subtitle_text = Some("字幕".into());
        assert!(controls.apply_status(next.clone(), bounds, false));
        next.subtitle_text = Some("字幕2".into());
        assert!(!controls.apply_status(next.clone(), bounds, true));
        next.phase = Phase::Paused;
        assert!(controls.apply_status(next, bounds, true));
    }
}
