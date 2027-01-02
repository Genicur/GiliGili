use crate::palette::{Action, CommandContext, Hints, Palette, Playback, find};
use mobile_client::preferences::appearance::{Appearance, AppearanceMode};
use ui_model::design::theme::Palette as Theme;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::collections::HashSet;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode as K, KeyEvent, KeyEventKind, KeyModifiers as Mod, MouseButton as Button,
    MouseEventKind as Mouse,
};
use nsh_platform_tui::{
    AppView, CursorStyle, HostChannel, Input, Modifiers, MouseButton, MouseInput, MouseKind,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default, Clone, Deserialize)]
#[serde(default)]
pub struct Page {
    pub back: bool,
    pub detail: bool,
    pub reading: bool,
    pub live: bool,
    pub mini: bool,
    pub scan: bool,
    scan_id: u64,
    pub panel: bool,
    pub readonly_panel: bool,
    pub drawer: bool,
    pub can_theater: bool,
    pub can_sidebar: bool,
    pub tooltip: Option<String>,
    pub preview_playing: bool,
    pub search_filters: bool,
    pub preview: bool,
    pub history_batch: bool,
    pub blocking: bool,
    pub gallery: bool,
    pub find: bool,
    pub finding: bool,
    pub jump: Option<String>,
    pub rail: Vec<String>,
    pub label: String,
    pub query: String,
    pub search_tabs: Vec<String>,
    pub search_tab: usize,
    pub notice: Option<String>,
    pub card: Option<crate::palette::Card>,
    pub index: usize,
    pub count: usize,
    theme: Appearance,
    seed: Option<[u8; 3]>,
}

#[derive(Default)]
struct SearchHints {
    current: Option<String>,
    due: Option<Instant>,
    id: u64,
    result: Arc<Mutex<Option<Hints>>>,
}

impl SearchHints {
    fn install(host: &HostChannel, wake: crate::output::Wake) -> Self {
        let hints = Self::default();
        let result = hints.result.clone();
        host.handle("giligili.terminalHints", move |mut call| {
            if let Ok(hints) = serde_json::from_value::<Hints>(call.take_data()) {
                let mut pending = result.lock().unwrap_or_else(|e| e.into_inner());
                if pending.as_ref().is_none_or(|previous| previous.id <= hints.id) {
                    *pending = Some(hints);
                    wake.notify();
                }
            }
            call.resolve(Value::Null);
        });
        hints
    }

    fn remove(&mut self, host: &HostChannel, remove: &str) -> io::Result<bool> {
        let Some(term) = self.current.as_deref() else {
            return Ok(false);
        };
        self.id = self.id.wrapping_add(1);
        self.due = None;
        host.send(
            "giligili.terminalHints",
            json!({"id": self.id, "term": term, "remove": remove}),
        )
        .map_err(io::Error::other)?;
        Ok(true)
    }

    fn poll(&mut self, palette: Option<&mut Palette>, host: &HostChannel) -> bool {
        let term = palette.as_deref().and_then(Palette::hint_term);
        let now = Instant::now();
        if self.current.as_deref() != term {
            self.id = self.id.wrapping_add(1);
            if self.current.is_some() && self.due.is_none() {
                let _ = host.send("giligili.terminalHints", json!({"id": self.id}));
            }
            self.current = term.map(str::to_owned);
            self.due = term.map(|word| {
                if word.is_empty() {
                    now
                } else {
                    now + Duration::from_millis(220)
                }
            });
        }
        if let Some(term) = term
            && self.due.is_some_and(|due| due <= now)
        {
            self.due = None;
            let _ = host.send("giligili.terminalHints", json!({"id": self.id, "term": term}));
        }
        if term.is_some()
            && let Some(palette) = palette
            && let Some(hints) = self.result.lock().unwrap_or_else(|e| e.into_inner()).take()
            && hints.id == self.id
        {
            palette.set_hints(hints);
            return true;
        }
        false
    }
}

const QUIT_CONFIRM: Duration = Duration::from_millis(2500);

#[derive(Default)]
struct Scan {
    id: u64,
    enabled: bool,
    dismissing: bool,
}

impl Scan {
    fn start(&mut self) {
        self.id += 1;
        self.enabled = true;
        self.dismissing = false;
    }

    fn start_dismissing(&mut self) {
        self.id += 1;
        self.enabled = true;
        self.dismissing = true;
    }

    fn sync(&mut self, page: &mut Page) {
        if self.dismissing && (!page.panel || page.scan_id == self.id) {
            self.dismissing = false;
        }
        let panel_blocks = page.panel && !self.dismissing;
        if !page.detail
            || page.mini
            || page.live
            || panel_blocks
            || page.gallery
            || page.reading
            || page.blocking
            || (page.scan_id == self.id && !page.scan)
        {
            self.enabled = false;
            self.dismissing = false;
        }
        page.scan &= self.enabled && page.scan_id == self.id;
    }
}

fn scan_command(key: KeyEvent) -> Option<&'static str> {
    if key.kind == KeyEventKind::Release || !key.modifiers.difference(Mod::SHIFT).is_empty() {
        return None;
    }
    let code = match key.code {
        K::Char(c) if key.modifiers.contains(Mod::SHIFT) => K::Char(c.to_ascii_uppercase()),
        other => other,
    };
    match code {
        K::Left | K::Char('h') => Some("back"),
        K::Right | K::Char('l') => Some("forward"),
        K::Up | K::Char('k') => Some("earlier"),
        K::Down | K::Char('j') => Some("later"),
        _ if key.kind == KeyEventKind::Repeat => None,
        K::Home | K::Char('g') => Some("first"),
        K::End | K::Char('G') => Some("last"),
        K::Char(n @ '0'..='9') => {
            const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
            Some(DIGITS[usize::from(n as u8 - b'0')])
        }
        K::Enter => Some("confirm"),
        K::Esc | K::Char('q' | 'S') => Some("cancel"),
        K::Char(' ') => Some("toggle"),
        _ => None,
    }
}

#[derive(Default)]
struct ScanKeys(HashSet<K>);

impl ScanKeys {
    fn suppress(&mut self, key: &KeyEvent, scanning: bool) -> bool {
        let code = match key.code {
            K::Char(c) => K::Char(c.to_ascii_lowercase()),
            code => code,
        };
        if key.kind != KeyEventKind::Repeat {
            self.0.remove(&code);
        }
        if scanning && key.kind != KeyEventKind::Release && repeatable(key, false) {
            self.0.insert(code);
        }
        !scanning && key.kind == KeyEventKind::Repeat && self.0.contains(&code)
    }
}

fn footer_click(event: &Event, full: bool, height: u16) -> bool {
    !full
        && matches!(event, Event::Mouse(mouse)
        if mouse.row == height.saturating_sub(1) && mouse.kind == Mouse::Down(Button::Left))
}

fn hint_key(hints: &[(std::ops::Range<u16>, char)], column: u16) -> Option<Event> {
    let ch = hints
        .iter()
        .find_map(|(range, binding)| range.contains(&column).then_some(*binding))?;
    let code = match ch {
        '\x1b' => K::Esc,
        '\t' => K::Tab,
        '\r' => K::Enter,
        '↑' => K::Up,
        '↓' => K::Down,
        '←' => K::Left,
        '→' => K::Right,
        c => K::Char(c),
    };
    Some(Event::Key(KeyEvent::new(code, Mod::NONE)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receive {
    None,
    Status,
    Immediate,
}

pub struct Controls {
    pub palette: Option<Palette>,
    host: HostChannel,
    quit: Arc<AtomicBool>,
    state: Arc<Mutex<Option<Page>>>,
    pub page: Page,
    search: SearchHints,
    finder: find::Finder,
    pub hint_hover: Option<u16>,
    pub hints: Vec<(std::ops::Range<u16>, char)>,
    pub theme: Theme,
    fullscreen: Arc<AtomicBool>,
    last_full: bool,
    help: Arc<AtomicBool>,
    pub playing: bool,
    pub editing: bool,
    pub tab: bool,
    pending_blur: bool,
    scan: Scan,
    scan_keys: ScanKeys,
    pending_g: Option<Instant>,
    pending_quit: Option<Instant>,
    right_held: bool,
    pointer: bool,
}

impl Controls {
    pub fn new(
        host: &HostChannel,
        quit: Arc<AtomicBool>,
        query: String,
        wake: crate::output::Wake,
    ) -> Self {
        let state = Arc::new(Mutex::new(None));
        let update = state.clone();
        let state_wake = wake.clone();
        let initial = Mutex::new(Some(query).filter(|q| !q.is_empty()));
        host.handle("giligili.terminalState", move |mut call| {
            if let Ok(page) = serde_json::from_value(call.take_data()) {
                *update.lock().unwrap_or_else(|e| e.into_inner()) = Some(page);
                if let Some(term) = initial.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = call.sender().send("giligili.terminal", json!({"search": term}));
                }
                state_wake.notify();
            }
            call.resolve(Value::Null);
        });
        let fullscreen = Arc::new(AtomicBool::new(false));
        let full = fullscreen.clone();
        let full_wake = wake.clone();
        host.handle("giligili.fullscreen", move |call| {
            full.store(call.data().as_bool().unwrap_or(false), Ordering::Release);
            full_wake.notify();
            call.resolve(Value::Null);
        });
        let help = Arc::new(AtomicBool::new(false));
        let opened = help.clone();
        let help_wake = wake.clone();
        host.handle("giligili.terminalHelp", move |call| {
            opened.store(true, Ordering::Release);
            help_wake.notify();
            call.resolve(Value::Null);
        });
        let exit = quit.clone();
        let exit_wake = wake.clone();
        host.handle("giligili.finish", move |call| {
            exit.store(true, Ordering::Release);
            exit_wake.notify();
            call.resolve(Value::Null);
        });
        Self {
            palette: None,
            hints: Vec::new(),
            hint_hover: None,
            search: SearchHints::install(host, wake.clone()),
            finder: find::Finder::install(host, wake),
            page: Page::default(),
            theme: Theme::new(Default::default(), Default::default(), Default::default(), true),
            host: host.clone(),
            quit,
            state,
            fullscreen,
            last_full: false,
            help,
            playing: false,
            editing: false,
            tab: false,
            pending_blur: false,
            scan: Scan::default(),
            scan_keys: ScanKeys::default(),
            pending_g: None,
            pending_quit: None,
            right_held: false,
            pointer: false,
        }
    }

    pub fn pending_g(&self) -> bool {
        self.pending_g.is_some()
    }

    pub fn pending_quit(&self) -> bool {
        self.pending_quit.is_some()
    }

    pub fn scanning(&self) -> bool {
        self.scan.enabled
    }

    pub fn flush_blur(&mut self, view: &mut AppView) {
        if std::mem::take(&mut self.pending_blur) {
            view.set_focused(false);
            view.set_focused(true);
        }
    }

    fn set_tab(&mut self, active: bool) {
        if self.tab != active {
            self.tab = active;
            let _ = self.send("giligili.terminal", json!({"tab": active}));
        }
    }

    fn exit_tab(&mut self, view: &mut AppView) {
        if self.tab {
            self.tab = false;
            self.pending_blur = false;
            let _ = self.send("giligili.terminal", json!({"tab": false}));
            view.set_focused(false);
            view.set_focused(true);
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let pending_g = self.pending_g.map(|time| time + Duration::from_secs(1));
        let pending_quit = self.pending_quit.map(|time| time + QUIT_CONFIRM);
        [self.search.due, pending_g, pending_quit].into_iter().flatten().min()
    }

    pub fn receive(&mut self) -> Receive {
        if self.help.swap(false, Ordering::AcqRel) && !self.scan.enabled {
            self.pending_quit = None;
            self.palette = Some(self.commands(true));
            return Receive::Immediate;
        }
        let mut immediate = self.search.poll(self.palette.as_mut(), &self.host);
        immediate |= self.finder.poll(&mut self.palette, &self.host, self.page.find);
        if self
            .pending_g
            .is_some_and(|time| time.elapsed() >= Duration::from_secs(1))
        {
            self.pending_g = None;
            immediate = true;
        }
        if self.pending_quit.is_some_and(|time| time.elapsed() >= QUIT_CONFIRM) {
            self.pending_quit = None;
            immediate = true;
        }
        let full = self.full();
        if self.last_full != full {
            self.last_full = full;
            immediate = true;
        }
        let pending = self.state.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(mut page) = pending else {
            return if immediate {
                Receive::Immediate
            } else {
                Receive::None
            };
        };
        self.scan.sync(&mut page);
        if self.page.theme != page.theme || self.page.seed != page.seed {
            let appearance = page.theme;
            let dark = appearance.mode != AppearanceMode::Light;
            self.theme = appearance.palette(page.seed, dark);
        }
        if self.tab
            && (self.page.detail != page.detail
                || self.page.panel != page.panel
                || self.page.label != page.label)
        {
            self.tab = false;
            self.pending_blur = true;
            let _ = self.send("giligili.terminal", json!({"tab": false}));
        }
        if page.blocking || !page.detail {
            self.pending_quit = None;
        }
        if page.blocking {
            self.palette = None;
            self.pending_g = None;
        }
        self.page = page;
        self.last_full = self.full();
        if immediate {
            Receive::Immediate
        } else {
            Receive::Status
        }
    }

    fn palette_playback(&self) -> Playback {
        if self.page.gallery {
            Playback::Gallery
        } else if self.page.preview {
            Playback::Preview
        } else if self.page.history_batch {
            Playback::HistoryBatch
        } else if self.page.reading && !self.page.mini {
            Playback::Reading
        } else if !self.playing {
            Playback::Idle
        } else if self.page.mini {
            if self.page.live {
                Playback::MiniLive
            } else {
                Playback::Mini
            }
        } else if self.page.live {
            Playback::Live
        } else {
            Playback::Video
        }
    }

    fn direct_playback(&self) -> Playback {
        if self.page.panel {
            Playback::Idle
        } else {
            self.palette_playback()
        }
    }

    fn quick_search(&self, term: &str) -> Palette {
        Palette::search(self.palette_playback(), term)
            .with_categories(&self.page.search_tabs, self.page.search_tab)
    }

    fn commands(&self, help: bool) -> Palette {
        let playback = self.palette_playback();
        Palette::commands_for(CommandContext {
            playing: playback,
            help,
            rail: &self.page.rail,
            reading: self.page.reading && self.page.mini,
            storyboard: playback == Playback::Video && !self.page.blocking,
            card: self.page.card.as_ref(),
            find: self.page.find,
            finding: self.page.finding,
        })
    }

    pub fn full(&self) -> bool {
        self.fullscreen.load(Ordering::Acquire) && !self.page.mini
    }

    fn send(&self, channel: &str, value: impl Into<Value>) -> io::Result<bool> {
        self.host.send(channel, value.into()).map_err(io::Error::other)?;
        Ok(true)
    }

    fn card(&self, action: &str, id: &str) -> io::Result<bool> {
        self.send("giligili.terminal", json!({"card": action, "id": id}))
    }

    fn key(&self, key: &str) -> io::Result<bool> {
        self.send("giligili.key", key)?;
        if matches!(key, "ok" | "right") {
            self.send("giligili.keyUp", key)?;
        }
        Ok(true)
    }

    fn navigate(&self, key: &str) -> io::Result<bool> {
        if self.page.panel && matches!(key, "nextTab" | "previousTab") {
            return self.key(key);
        }
        if key == "refresh" && (self.page.history_batch || self.page.preview) {
            return Ok(true);
        }
        if key == "refresh" && !self.page.mini {
            return self.shortcut("secondary-r");
        }
        self.send("giligili.terminal", key)
    }

    fn dismiss_player_modal(&mut self) -> io::Result<()> {
        if self.page.panel && self.page.detail && !self.page.mini {
            self.send("giligili.terminal", "dismissModal")?;
        }
        Ok(())
    }

    fn can_scan(&self) -> bool {
        !self.tab && !self.editing && !self.page.blocking && self.direct_playback() == Playback::Video
    }

    fn start_scan_from_palette(&mut self) -> io::Result<bool> {
        if self.palette_playback() != Playback::Video || self.page.blocking {
            return Ok(false);
        }
        self.pending_g = None;
        self.pending_quit = None;
        self.hints.clear();
        if self.page.panel {
            self.dismiss_player_modal()?;
            self.scan.start_dismissing();
        } else {
            self.scan.start();
        }
        self.send("giligili.terminal", json!({"scan": "start", "scan_id": self.scan.id}))
    }

    fn scan_action(&mut self, action: &str) -> io::Result<bool> {
        match action {
            "start" => {
                if !self.can_scan() {
                    return Ok(false);
                }
                self.pending_g = None;
                self.hints.clear();
                self.scan.start();
            }
            "cancel" | "confirm" => {
                self.scan.enabled = false;
                self.page.scan = false;
            }
            "toggle" => return self.key("toggle"),
            _ => {}
        }
        self.send("giligili.terminal", json!({"scan": action, "scan_id": self.scan.id}))
    }

    fn shortcut(&self, key: &str) -> io::Result<bool> {
        if self.page.panel
            && key.starts_with("secondary-")
            && key.ends_with(|ch: char| ch.is_ascii_digit())
        {
            return self.key(key);
        }
        self.send("giligili.shortcut", key)
    }

    pub fn keyboard_event(&mut self, event: &Event, blocked: bool) -> io::Result<bool> {
        let text = blocked || self.editing || self.palette.is_some();
        let player =
            !text && !self.tab && !self.scan.enabled && self.direct_playback() == Playback::Video;
        if self.right_held {
            let cancel = match event {
                Event::Key(k) => {
                    k.kind == KeyEventKind::Press && !matches!(k.code, K::Right | K::Modifier(_))
                }
                Event::Mouse(m) => matches!(m.kind, Mouse::Down(_)),
                _ => false,
            };
            if matches!(event, Event::FocusLost) {
                self.right_held = false;
            } else if cancel || !player {
                self.right_held = false;
                self.send("giligili.keyUp", "cancel")?;
            }
        }
        let Event::Key(key) = event else {
            return Ok(false);
        };
        if self.scan_keys.suppress(key, self.scan.enabled) {
            return Ok(true);
        }
        if key.kind == KeyEventKind::Release {
            if key.code == K::Right && std::mem::take(&mut self.right_held) {
                self.send("giligili.keyUp", "right")?;
            }
            return Ok(true);
        }
        if matches!(key.code, K::Modifier(_)) {
            return Ok(true);
        }
        if player && key.code == K::Right {
            if key.kind == KeyEventKind::Repeat && (!self.right_held || !key.modifiers.is_empty()) {
                return Ok(true);
            }
            if key.modifiers.is_empty() {
                self.pending_g = None;
                self.right_held = true;
                return self.key("forwardDown");
            }
        }
        Ok(key.kind == KeyEventKind::Repeat && !repeatable(key, text))
    }

    pub fn handle_wheel(
        &mut self,
        view: &mut AppView,
        column: u16,
        row: u16,
        mods: Mod,
        delta: i16,
        height: u16,
    ) -> io::Result<bool> {
        if delta == 0 {
            return Ok(false);
        }
        self.flush_blur(view);
        self.editing = view.cursor_style() == CursorStyle::Bar;
        if self.editing {
            self.pending_quit = None;
        }
        if self.scan.enabled {
            self.scan_action("cancel")?;
        }
        if let Some(palette) = self.palette.as_mut() {
            palette.handle_wheel(column, row, delta);
            return Ok(true);
        }
        if self.page.jump.is_some() && !self.editing {
            self.send("giligili.terminal", json!({"jump":"cancel"}))?;
            if row == height.saturating_sub(1) {
                return Ok(true);
            }
        }
        self.pointer = true;
        self.hint_hover =
            ((!self.full() || self.pending_quit()) && row == height.saturating_sub(1)).then_some(column);
        let mut input = MouseInput::default();
        input.column = column;
        input.row = row;
        input.modifiers = modifiers(mods);
        input.kind = MouseKind::Wheel { x: 0, y: delta };
        view.handle(Input::Mouse(input));
        Ok(true)
    }

    pub fn handle(&mut self, view: &mut AppView, event: Event, height: u16) -> io::Result<bool> {
        self.flush_blur(view);
        if self.pointer && matches!(&event, Event::Key(_) | Event::Paste(_)) {
            let mut leave = MouseInput::default();
            leave.row = height;
            view.handle(Input::Mouse(leave));
            self.pointer = false;
            self.hint_hover = None;
        }
        self.editing = view.cursor_style() == CursorStyle::Bar;
        if self.editing {
            self.pending_quit = None;
        }
        let footer = footer_click(&event, self.full() && !self.pending_quit(), height);
        if self.scan.enabled && !interrupt(&event) {
            match &event {
                Event::Key(key) => {
                    return match scan_command(*key) {
                        Some(action) => self.scan_action(action),
                        None => Ok(false),
                    };
                }
                Event::Paste(_) => return Ok(false),
                Event::Mouse(_) if footer => {
                    if !self.page.scan {
                        return Ok(false);
                    }
                }
                Event::Mouse(m)
                    if matches!(
                        m.kind,
                        Mouse::Down(_)
                            | Mouse::ScrollUp
                            | Mouse::ScrollDown
                            | Mouse::ScrollLeft
                            | Mouse::ScrollRight
                    ) =>
                {
                    self.scan_action("cancel")?;
                }
                Event::FocusLost => {
                    self.scan.enabled = false;
                    self.page.scan = false;
                }
                _ => {}
            }
        }
        if let Some(palette) = self.palette.as_mut()
            && !matches!(event, Event::FocusLost | Event::FocusGained | Event::Resize(..))
        {
            let passive = matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Release)
                || matches!(&event, Event::Mouse(m) if matches!(m.kind, Mouse::Up(_)));
            let moved = matches!(&event, Event::Mouse(m) if m.kind == Mouse::Moved);
            let before = moved.then(|| palette.hover_state());
            let Some(action) = palette.handle(event) else {
                if passive {
                    return Ok(false);
                }
                return Ok(before.is_none_or(|state| state != palette.hover_state()));
            };
            let Some(prior) = self.palette.take() else {
                return Ok(false);
            };
            return match action {
                Action::Find(seed) if self.page.find => {
                    self.palette = Some(Palette::find(self.palette_playback(), &seed));
                    Ok(true)
                }
                Action::RepeatFind(previous) if self.page.finding => {
                    self.send(find::CHANNEL, json!({"previous": previous}))
                }
                Action::Hit(hit) if self.page.find => {
                    self.exit_tab(view);
                    self.send(find::CHANNEL, prior.selection(&hit))
                }
                Action::Find(_) | Action::RepeatFind(_) | Action::Hit(_) => Ok(true),
                Action::RemoveHistory(remove) => {
                    self.palette = Some(prior);
                    self.search.remove(&self.host, &remove)
                }
                Action::Dismiss => Ok(true),
                Action::Quit => {
                    self.quit.store(true, Ordering::Relaxed);
                    Ok(false)
                }
                Action::Search(term) if term.is_empty() => {
                    self.palette = Some(self.quick_search(&self.page.query));
                    Ok(true)
                }
                Action::Search(term) => {
                    self.send("giligili.terminal", prior.search_request(&term, false))
                }
                Action::Settings(term) => self.send("giligili.terminal", json!({"settingsQuery":term})),
                Action::Card(action, id) => self.card(action, &id),
                Action::Seek { seconds, relative }
                    if self.playing && !self.page.blocking && !self.page.live =>
                {
                    self.dismiss_player_modal()?;
                    self.send("giligili.terminal", json!({"seek": seconds, "relative": relative}))
                }
                Action::Speed(rate) if self.playing && !self.page.blocking && !self.page.live => {
                    self.dismiss_player_modal()?;
                    self.send("giligili.terminal", json!({"speed": rate}))
                }
                Action::Volume(level) if self.playing && !self.page.blocking => {
                    self.dismiss_player_modal()?;
                    self.send("giligili.terminal", json!({"volume": level}))
                }
                Action::Seek { .. } | Action::Speed(_) | Action::Volume(_) => Ok(true),
                Action::FullSearch(term) => {
                    self.send("giligili.terminal", prior.search_request(&term, true))
                }
                Action::Navigate(route) => {
                    if matches!(route, "mini" | "screenshot" | "locate") {
                        self.dismiss_player_modal()?;
                    }
                    self.navigate(route)
                }
                Action::Shortcut("secondary-f") => self.navigate("fullSearch"),
                Action::Shortcut(key) => {
                    if !key.starts_with("secondary-") {
                        self.dismiss_player_modal()?;
                    }
                    self.shortcut(key)
                }
                Action::Press(K::Char('S'), Mod::SHIFT) => self.start_scan_from_palette(),
                Action::Press(code, modifiers) => {
                    self.handle(view, Event::Key(KeyEvent::new(code, modifiers)), height)
                }
                Action::Key(key) => {
                    if matches!(
                        key,
                        "toggle" | "play" | "pause" | "forward" | "rewind" | "volumeUp" | "volumeDown"
                    ) {
                        self.dismiss_player_modal()?;
                    }
                    self.key(key)
                }
            };
        }
        if self.page.jump.is_some() && !self.editing && !interrupt(&event) {
            match event {
                Event::Key(k) if k.kind != KeyEventKind::Press || matches!(k.code, K::Modifier(_)) => {
                    return Ok(true);
                }
                Event::Key(k) => {
                    let key = match k.code {
                        K::Char(ch)
                            if k.modifiers.difference(Mod::SHIFT).is_empty()
                                && ch.is_ascii_alphabetic() =>
                        {
                            if k.modifiers.contains(Mod::SHIFT) {
                                ch.to_ascii_uppercase()
                            } else {
                                ch
                            }
                            .to_string()
                        }
                        K::Tab if self.page.mini => return self.navigate("miniCorner"),
                        K::Backspace if self.page.jump.as_deref() != Some("") => "erase".into(),
                        _ => "cancel".into(),
                    };
                    return self.send("giligili.terminal", json!({"jump":key}));
                }
                Event::Mouse(m) if !matches!(m.kind, Mouse::Moved | Mouse::Up(_)) => {
                    self.send("giligili.terminal", json!({"jump":"cancel"}))?;
                    if m.row == height.saturating_sub(1) {
                        return Ok(true);
                    }
                }
                Event::Paste(_) => return Ok(true),
                _ => {}
            }
        }
        if let Event::Paste(text) = &event
            && !self.editing
            && !self.page.panel
            && !self.page.blocking
            && !self.page.history_batch
            && text.len() <= 4096
            && app_core::links::LinkTarget::parse(text).is_some()
        {
            self.palette = Some(self.quick_search(text.trim()));
            return Ok(true);
        }
        if let Event::Key(key) = event {
            if key.kind == KeyEventKind::Release {
                return Ok(false);
            }
            let ctrl = key.modifiers.intersects(Mod::CONTROL | Mod::SUPER);
            if !self.editing {
                let playing = self.playing && !self.page.mini;
                let g = self
                    .pending_g
                    .take()
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(1));
                let quit_armed = self.pending_quit.take().is_some_and(|t| t.elapsed() < QUIT_CONFIRM);
                if self.page.blocking
                    && !interrupt(&event)
                    && (ctrl
                        || matches!(key.code, K::Char(ch) if !matches!(ch,'h' | 'j' | 'k' | 'l' | 'H' | ' ')))
                {
                    return Ok(false);
                }
                if ctrl {
                    match key.code {
                        K::Char('k' | 'p') => {
                            self.palette = Some(self.commands(false));
                            return Ok(true);
                        }
                        K::Char('d' | 'u') if !self.page.panel && !playing && !self.page.reading => {
                            return self.navigate(if key.code == K::Char('d') {
                                "halfDown"
                            } else {
                                "halfUp"
                            });
                        }
                        K::Char('d') => return self.key("pageDown"),
                        K::Char('u') => return self.key("pageUp"),
                        K::Char('o') => return self.navigate("historyBack"),
                        K::Char('i') => return self.navigate("forward"),
                        K::Char('f') if !self.page.preview && !self.page.history_batch => {
                            return self.navigate("fullSearch");
                        }
                        K::Char(ch @ ('1'..='9' | 'r' | 'b' | ',')) => {
                            return self.shortcut(&format!("secondary-{ch}"));
                        }
                        _ => {}
                    }
                } else if !key.modifiers.contains(Mod::ALT) {
                    match key.code {
                        K::Tab | K::BackTab => self.set_tab(true),
                        K::Esc if quit_armed => return Ok(true),
                        K::Esc if g => return Ok(true),
                        K::Esc if self.tab => {
                            self.exit_tab(view);
                            return Ok(true);
                        }
                        K::Char('q') => {
                            if !self.playing || quit_armed {
                                self.quit.store(true, Ordering::Relaxed);
                                return Ok(false);
                            }
                            self.pending_g = None;
                            self.exit_tab(view);
                            self.pending_quit = Some(Instant::now());
                            return Ok(true);
                        }
                        K::Char('H') => return self.navigate("historyBack"),
                        K::Esc | K::Backspace => return self.navigate("back"),
                        K::Char('L') => return self.navigate("forward"),
                        K::Char('g') if !g && !playing && !self.page.panel && !self.page.reading => {
                            self.exit_tab(view);
                            self.pending_g = Some(Instant::now());
                            return Ok(true);
                        }
                        K::Char('g') if !playing => {
                            if self.page.panel || self.page.reading {
                                return self.key("first");
                            }
                            return self.navigate("first");
                        }
                        K::Home => {
                            if playing || self.page.panel || self.page.reading {
                                return self.key("first");
                            }
                            return self.navigate("first");
                        }
                        K::Char('G') | K::End => {
                            if playing || self.page.panel || self.page.reading {
                                return self.key("last");
                            }
                            return self.navigate("last");
                        }
                        K::Char('t' | 'T') if g && !playing => {
                            return self.navigate(if key.code == K::Char('t') {
                                "nextTab"
                            } else {
                                "previousTab"
                            });
                        }
                        K::Char(ch @ ('r' | '+' | '=' | '-')) if self.page.gallery => {
                            return self.key(&ch.to_string());
                        }
                        K::Char('[' | ']') if self.page.gallery => {
                            return self.key(if key.code == K::Char('[') {
                                "pageUp"
                            } else {
                                "pageDown"
                            });
                        }
                        K::Char(';') if self.page.find => {
                            self.exit_tab(view);
                            self.page.jump = Some(String::new());
                            return self.navigate("jump");
                        }
                        K::Char('r') => return self.navigate("refresh"),
                        K::Char('f' | 'F')
                            if self.page.find && (!self.page.mini || key.code == K::Char('F')) =>
                        {
                            self.exit_tab(view);
                            self.palette = Some(Palette::find(self.palette_playback(), ""));
                            return Ok(true);
                        }
                        K::Char('n' | 'N') if self.page.finding => {
                            self.exit_tab(view);
                            return self
                                .send(find::CHANNEL, json!({"previous": key.code == K::Char('N')}));
                        }
                        K::Char('F') if playing && !self.page.live && !self.page.panel => {
                            return self.navigate("locate");
                        }
                        K::Char('S') => return self.scan_action("start"),
                        K::Char('s') if key.modifiers.contains(Mod::SHIFT) => {
                            return self.scan_action("start");
                        }
                        K::Char('s') if self.playing && !self.page.live && !self.page.panel => {
                            return self.navigate("screenshot");
                        }
                        K::Right if playing && key.modifiers.contains(Mod::SHIFT) => {
                            return self.shortcut("shift-right");
                        }
                        K::Char('P') if self.page.mini && !self.page.blocking => {
                            return self.navigate("miniCorner");
                        }
                        K::Char(ch @ ('+' | '-' | '=')) if self.page.mini && !self.page.blocking => {
                            return self.navigate(match ch {
                                '+' => "miniLarger",
                                '-' => "miniSmaller",
                                _ => "miniAuto",
                            });
                        }
                        K::Char('p')
                            if self.playing
                                && (!self.page.panel || self.page.mini)
                                && !self.page.blocking =>
                        {
                            return self.navigate("mini");
                        }
                        K::Char('-')
                            if playing && !self.page.panel && !self.page.gallery && !self.tab =>
                        {
                            return self.key("volumeDown");
                        }
                        K::Char('=' | '+')
                            if playing && !self.page.panel && !self.page.gallery && !self.tab =>
                        {
                            return self.key("volumeUp");
                        }
                        K::Char('/') if !self.page.preview && !self.page.history_batch => {
                            self.palette = Some(self.quick_search(&self.page.query));
                            return Ok(true);
                        }
                        K::Char(':') | K::Char('?') => {
                            self.palette = Some(self.commands(key.code == K::Char('?')));
                            return Ok(true);
                        }
                        K::Char('a') if self.page.history_batch && !self.page.panel => {
                            return self.key("all");
                        }
                        K::Char('i') if self.page.preview => return self.navigate("back"),
                        K::Char('y') if self.page.preview => return self.key("copy"),
                        K::Char('u') if self.page.preview => return self.key("author"),
                        K::Char('o') if self.page.reading && !self.page.panel => {
                            return self.key("sort");
                        }
                        K::Char('o')
                            if !playing
                                && !self.page.panel
                                && !self.page.reading
                                && self.page.search_filters =>
                        {
                            self.exit_tab(view);
                            return self.navigate("searchFilters");
                        }
                        K::Char(' ') if self.tab => {}
                        K::Char(' ') if self.page.preview => return self.key("toggle"),
                        K::Char(' ') if self.page.history_batch && !self.page.panel => {
                            return self.key("ok");
                        }
                        K::Char(' ') if self.playing && !self.page.panel => {
                            return self.key("toggle");
                        }
                        K::Char(' ') => return self.key("ok"),
                        K::Char(ch @ '0'..='9') if playing && !self.page.live => {
                            return self.shortcut(&ch.to_string());
                        }
                        K::Char(ch @ '1'..='9') => return self.shortcut(&format!("secondary-{ch}")),
                        K::Char(']') if !playing || self.page.drawer => {
                            return self.navigate("nextTab");
                        }
                        K::Char('[') if !playing || self.page.drawer => {
                            return self.navigate("previousTab");
                        }
                        K::Char('x') => return self.key("menu"),
                        K::Char(ch @ ('i' | 'v' | 'u' | 'y'))
                            if !playing && !self.page.panel && !self.tab =>
                        {
                            if let Some(Action::Card(action, id)) =
                                self.page.card.as_ref().and_then(|card| card.shortcut(ch))
                            {
                                return self.card(action, &id);
                            }
                            return Ok(false);
                        }
                        K::Char('h' | 'j' | 'k' | 'l') => {
                            self.exit_tab(view);
                            return self.key(match key.code {
                                K::Char('h') => "left",
                                K::Char('j') => "down",
                                K::Char('k') => "up",
                                _ => "right",
                            });
                        }
                        K::Char(ch) if self.playing && (!self.page.panel || ch == 'I' || ch == 'b') => {
                            let chord = if ch.is_ascii_uppercase() {
                                format!("shift-{}", ch.to_ascii_lowercase())
                            } else {
                                ch.to_string()
                            };
                            if mobile_client::preferences::keyboard::resolve(&chord).is_some() {
                                return self.shortcut(&chord);
                            }
                        }
                        _ if self.tab => {}
                        K::Left => return self.key(if playing { "rewind" } else { "left" }),
                        K::Right => return self.key(if playing { "forward" } else { "right" }),
                        K::Up => return self.key(if playing { "volumeUp" } else { "up" }),
                        K::Down => return self.key(if playing { "volumeDown" } else { "down" }),
                        K::PageUp => return self.key("pageUp"),
                        K::PageDown => return self.key("pageDown"),
                        K::Enter => return self.key("ok"),
                        _ => {}
                    }
                }
            }
        }
        if matches!(event, Event::FocusGained | Event::FocusLost) {
            self.send("giligili.terminalFocus", matches!(event, Event::FocusGained))?;
        }
        if matches!(event, Event::FocusLost) {
            self.send("giligili.keyUp", "cancel")?;
        }
        let prior_hover = self.hint_hover;
        if let Event::Mouse(mouse) = event {
            self.pointer = !matches!(mouse.kind, Mouse::Down(_) | Mouse::Drag(_));
            self.hint_hover = ((!self.full() || self.pending_quit())
                && mouse.row == height.saturating_sub(1))
            .then_some(mouse.column);
            if footer {
                let Some(key) = hint_key(&self.hints, mouse.column) else {
                    return Ok(false);
                };
                return self.handle(view, key, height);
            }
            if matches!(mouse.kind, Mouse::Down(_)) {
                self.pending_g = None;
                self.pending_quit = None;
                self.exit_tab(view);
            }
        }
        let passive = matches!(event,Event::Mouse(mouse) if mouse.kind==Mouse::Moved);
        if let Some(input) = translate(event) {
            view.handle(input);
        }
        Ok(!passive || self.hint_hover != prior_hover)
    }
}

fn repeatable(key: &KeyEvent, text: bool) -> bool {
    match key.code {
        K::Left | K::Right | K::Up | K::Down | K::PageUp | K::PageDown => true,
        K::Backspace | K::Delete => text,
        K::Char(c) if key.modifiers.intersects(Mod::CONTROL | Mod::SUPER) => {
            matches!(c, 'd' | 'u') || text && matches!(c, 'w' | 'h' | 'f' | 'b' | 'n' | 'p' | 'j' | 'k')
        }
        K::Char(c) => text || matches!(c, 'h' | 'j' | 'k' | 'l' | '-' | '=' | '+'),
        _ => false,
    }
}

pub fn interrupt(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind != KeyEventKind::Release
        && key.code == K::Char('c')
        && key.modifiers == Mod::CONTROL)
}

#[cfg(unix)]
pub fn suspend(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind != KeyEventKind::Release
        && key.code == K::Char('z')
        && key.modifiers == Mod::CONTROL)
}

fn modifiers(keys: Mod) -> Modifiers {
    Modifiers {
        ctrl: keys.contains(Mod::CONTROL),
        alt: keys.contains(Mod::ALT),
        shift: keys.contains(Mod::SHIFT),
        cmd: keys.contains(Mod::SUPER),
        ..Default::default()
    }
}

fn button(button: Button) -> MouseButton {
    match button {
        Button::Left => MouseButton::Left,
        Button::Right => MouseButton::Right,
        Button::Middle => MouseButton::Middle,
    }
}

fn translate(event: Event) -> Option<Input> {
    Some(match event {
        Event::Key(KeyEvent { code, modifiers: mods, kind, .. }) => {
            let key = match code {
                K::Char(c) => c.to_string(),
                K::Tab | K::BackTab => "Tab".into(),
                K::Esc => "Escape".into(),
                K::Enter => "Enter".into(),
                K::Backspace => "Backspace".into(),
                K::Delete => "Delete".into(),
                K::Home => "Home".into(),
                K::End => "End".into(),
                K::Left => "ArrowLeft".into(),
                K::Right => "ArrowRight".into(),
                K::Up => "ArrowUp".into(),
                K::Down => "ArrowDown".into(),
                K::PageUp => "PageUp".into(),
                K::PageDown => "PageDown".into(),
                K::F(n) => format!("F{n}"),
                _ => return None,
            };
            let mut modifiers = modifiers(mods);
            modifiers.shift |= code == K::BackTab;
            match kind {
                KeyEventKind::Repeat => Input::KeyRepeat { key, modifiers },
                _ => Input::Key {
                    key,
                    modifiers,
                    release: kind == KeyEventKind::Release,
                },
            }
        }
        Event::Mouse(mouse) => {
            let mut input = MouseInput::default();
            input.column = mouse.column;
            input.row = mouse.row;
            input.modifiers = modifiers(mouse.modifiers);
            input.kind = match mouse.kind {
                Mouse::Down(b) => MouseKind::Down(button(b)),
                Mouse::Up(b) => MouseKind::Up(button(b)),
                Mouse::Drag(_) | Mouse::Moved => MouseKind::Move,
                Mouse::ScrollUp => MouseKind::Wheel { x: 0, y: -1 },
                Mouse::ScrollDown => MouseKind::Wheel { x: 0, y: 1 },
                Mouse::ScrollRight => MouseKind::Wheel { x: 1, y: 0 },
                Mouse::ScrollLeft => MouseKind::Wheel { x: -1, y: 0 },
            };
            Input::Mouse(input)
        }
        Event::Paste(text) => Input::Paste(text),
        Event::Resize(..) => return None,
        Event::FocusGained => Input::Focus(true),
        Event::FocusLost => Input::Focus(false),
    })
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;

    #[test]
    fn scan_repeats_end_with_the_physical_key() {
        let mut keys = ScanKeys::default();
        for code in [
            K::Left,
            K::Right,
            K::Up,
            K::Down,
            K::Char('h'),
            K::Char('j'),
            K::Char('k'),
            K::Char('l'),
        ] {
            let event = |kind| KeyEvent::new_with_kind(code, Mod::NONE, kind);
            assert!(!keys.suppress(&event(KeyEventKind::Press), true));
            assert!(!keys.suppress(&event(KeyEventKind::Repeat), true));
            assert!(keys.suppress(&event(KeyEventKind::Repeat), false));
            assert!(!keys.suppress(&KeyEvent::new(K::Esc, Mod::NONE), false));
            assert!(keys.suppress(&event(KeyEventKind::Repeat), false));
            assert!(!keys.suppress(&event(KeyEventKind::Release), false));
            assert!(!keys.suppress(&event(KeyEventKind::Repeat), false));
            assert!(!keys.suppress(&event(KeyEventKind::Press), true));
            assert!(!keys.suppress(&event(KeyEventKind::Press), false));
            assert!(!keys.suppress(&event(KeyEventKind::Repeat), false));
        }
    }

    #[test]
    fn scan_footer_clicks_use_key_bindings_and_leave_blank_space_inert() {
        let click = |kind, row| {
            Event::Mouse(crossterm::event::MouseEvent { kind, column: 1, row, modifiers: Mod::NONE })
        };
        let left = Mouse::Down(Button::Left);
        assert!(footer_click(&click(left, 28), false, 29));
        assert!(!footer_click(&click(left, 27), false, 29));
        assert!(!footer_click(&click(left, 28), true, 29));
        assert!(!footer_click(&click(Mouse::ScrollDown, 28), false, 29));
        for (binding, action) in [
            ('h', "back"),
            ('l', "forward"),
            ('j', "later"),
            ('k', "earlier"),
            ('3', "3"),
            ('g', "first"),
            ('G', "last"),
            (' ', "toggle"),
            ('\r', "confirm"),
            ('\x1b', "cancel"),
        ] {
            let hints = [(1..3, binding)];
            let mapped = match hint_key(&hints, 1) {
                Some(Event::Key(key)) => scan_command(key),
                _ => None,
            };
            assert_eq!(mapped, Some(action));
            assert_eq!(hint_key(&hints, 3), None);
        }
    }

    #[test]
    fn scan_accepts_only_its_own_keys_and_repeats_navigation() {
        let plain = |key| scan_command(KeyEvent::new(key, Mod::NONE));
        for (arrow, letter, direction) in [
            (K::Left, 'h', "back"),
            (K::Right, 'l', "forward"),
            (K::Up, 'k', "earlier"),
            (K::Down, 'j', "later"),
        ] {
            for code in [arrow, K::Char(letter)] {
                assert_eq!(plain(code), Some(direction));
                let repeat = KeyEvent::new_with_kind(code, Mod::NONE, KeyEventKind::Repeat);
                assert_eq!(scan_command(repeat), Some(direction));
            }
        }
        for (code, action) in [
            (K::Home, "first"),
            (K::Char('g'), "first"),
            (K::End, "last"),
            (K::Char('G'), "last"),
            (K::Enter, "confirm"),
            (K::Char(' '), "toggle"),
            (K::Char('S'), "cancel"),
            (K::Char('q'), "cancel"),
            (K::Esc, "cancel"),
        ] {
            assert_eq!(plain(code), Some(action));
            assert_eq!(
                scan_command(KeyEvent::new_with_kind(code, Mod::NONE, KeyEventKind::Repeat)),
                None
            );
        }
        for digit in '0'..='9' {
            assert_eq!(plain(K::Char(digit)), Some(digit.to_string().as_str()));
        }
        for code in [K::Char('f'), K::Char('s'), K::Char('/'), K::Tab] {
            assert_eq!(plain(code), None);
        }
        assert_eq!(scan_command(KeyEvent::new(K::Char('s'), Mod::SHIFT)), Some("cancel"));
        assert_eq!(scan_command(KeyEvent::new(K::Right, Mod::CONTROL)), None);
        assert_eq!(
            scan_command(KeyEvent::new_with_kind(K::Right, Mod::NONE, KeyEventKind::Release)),
            None
        );
    }

    #[test]
    fn scan_survives_old_replies_but_cannot_reopen_after_cancel_or_navigation() {
        let mut page = Page { detail: true, ..Page::default() };
        let mut scan = Scan::default();
        scan.start();
        scan.sync(&mut page);
        assert!(scan.enabled && !page.scan);
        page.scan_id = scan.id;
        page.scan = true;
        scan.sync(&mut page);
        assert!(scan.enabled && page.scan);
        page.scan = false;
        scan.sync(&mut page);
        assert!(!scan.enabled);
        page.scan = true;
        scan.sync(&mut page);
        assert!(!scan.enabled && !page.scan);
        scan.start();
        page.scan = true;
        scan.sync(&mut page);
        assert!(scan.enabled && !page.scan);
        page.scan_id = scan.id;
        scan.sync(&mut page);
        assert!(!scan.enabled);
        scan.start();
        page.mini = true;
        scan.sync(&mut page);
        assert!(!scan.enabled);
    }

    #[test]
    fn held_shortcuts_do_not_repeat_outside_text_inputs() {
        for code in [K::Char(' '), K::Char('s'), K::Char('q'), K::Backspace] {
            let key = KeyEvent::new_with_kind(code, Mod::NONE, KeyEventKind::Repeat);
            assert!(!repeatable(&key, false));
            assert!(repeatable(&key, true));
        }
        for code in [K::Enter, K::Esc, K::Tab] {
            let key = KeyEvent::new_with_kind(code, Mod::NONE, KeyEventKind::Repeat);
            assert!(!repeatable(&key, false));
            assert!(!repeatable(&key, true));
        }
        for code in [K::Char('j'), K::Down, K::Left, K::PageUp] {
            assert!(repeatable(&KeyEvent::new(code, Mod::NONE), false));
        }
    }

    #[test]
    fn fullscreen_changes_wake_immediately_and_take_priority_over_status() {
        let view = nsh_platform_tui::AppView::new(nsh_platform_tui::AppOptions::default());
        let host = view.host();
        let quit = Arc::new(AtomicBool::new(false));
        let mut controls = Controls::new(&host, quit, String::new(), crate::output::Wake::default());
        assert_eq!(controls.receive(), Receive::None);
        for fullscreen in [true, false] {
            controls.fullscreen.store(fullscreen, Ordering::Release);
            assert_eq!(controls.receive(), Receive::Immediate);
            controls.fullscreen.store(fullscreen, Ordering::Release);
            assert_eq!(controls.receive(), Receive::None);
        }
        *controls.state.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Page { label: "直播".to_owned(), ..Page::default() });
        assert_eq!(controls.receive(), Receive::Status);
        assert_eq!(controls.page.label, "直播");
        assert_eq!(controls.receive(), Receive::None);

        *controls.state.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Page { label: "番剧".to_owned(), ..Page::default() });
        controls.fullscreen.store(true, Ordering::Release);
        assert_eq!(controls.receive(), Receive::Immediate);
        assert_eq!(controls.page.label, "番剧");
    }

    struct EchoHost {
        view: nsh_platform_tui::AppView,
        screen: crate::tests::Screen,
        controls: Controls,
        rx: std::sync::mpsc::Receiver<Value>,
    }

    impl EchoHost {
        fn new() -> io::Result<Self> {
            use nsh_core::prelude::{IntoElement, component, host_post, on_host_event, view};

            #[component]
            fn EchoFixture() -> impl IntoElement {
                for channel in ["giligili.terminal", "giligili.shortcut", "giligili.key"] {
                    on_host_event(channel, move |value| {
                        host_post("test.echo", json!([channel, value]));
                    });
                }
                view()
            }

            let mut view = nsh_platform_tui::AppView::new(nsh_platform_tui::AppOptions::default());
            let host = view.host();
            let (tx, rx) = std::sync::mpsc::channel();
            host.handle("test.echo", move |call| {
                let _ = tx.send(call.data().clone());
                call.resolve(Value::Null);
            });
            view.load(nsh_platform_tui::Root::of::<EchoFixture>().capabilities_json(
                r#"{"host":["giligili.terminal","giligili.shortcut","giligili.key","giligili.keyUp","test.echo"]}"#,
            ))?;
            let mut screen = crate::tests::Screen::new(&mut view, 80, 24);
            screen.draw(&mut view);
            let quit = Arc::new(AtomicBool::new(false));
            let controls = Controls::new(&host, quit, String::new(), crate::output::Wake::default());
            Ok(Self { view, screen, controls, rx })
        }

        fn press(&mut self, code: K, mods: Mod) -> io::Result<bool> {
            self.controls
                .handle(&mut self.view, Event::Key(KeyEvent::new(code, mods)), 30)
        }

        fn collect(mut self, expected: usize) -> Vec<Value> {
            let mut events = Vec::new();
            self.screen
                .until(&mut self.view, "keyboard events echoed by the host", |_| {
                    events.extend(self.rx.try_iter());
                    events.len() >= expected
                });
            self.view.stop();
            events.extend(self.rx.try_iter());
            events
        }
    }

    impl Drop for EchoHost {
        fn drop(&mut self) {
            self.view.stop();
        }
    }

    #[test]
    fn navigation_playback_and_gallery_keys_reach_the_correct_host_channel() -> io::Result<()> {
        let mut harness = EchoHost::new()?;
        harness.controls.playing = true;
        harness.controls.page.detail = true;
        harness.controls.page.back = true;

        harness.press(K::Char('H'), Mod::SHIFT)?;
        harness.press(K::Char('o'), Mod::CONTROL)?;
        harness.press(K::Char('L'), Mod::SHIFT)?;
        harness.press(K::Char('g'), Mod::NONE)?;
        harness.press(K::Home, Mod::NONE)?;
        harness.press(K::Char('G'), Mod::SHIFT)?;
        harness.controls.page.gallery = true;
        harness.press(K::Char('['), Mod::NONE)?;
        harness.press(K::Char(']'), Mod::NONE)?;

        let expected = [
            json!(["giligili.terminal", "historyBack"]),
            json!(["giligili.terminal", "historyBack"]),
            json!(["giligili.terminal", "forward"]),
            json!(["giligili.shortcut", "g"]),
            json!(["giligili.key", "first"]),
            json!(["giligili.key", "last"]),
            json!(["giligili.key", "pageUp"]),
            json!(["giligili.key", "pageDown"]),
        ];
        assert_eq!(harness.collect(expected.len()), expected);
        Ok(())
    }

    #[test]
    fn quit_separates_from_back_and_confirms_during_playback() -> io::Result<()> {
        let mut view = nsh_platform_tui::AppView::new(nsh_platform_tui::AppOptions::default());
        let host = view.host();
        let quit = Arc::new(AtomicBool::new(false));
        let mut controls =
            Controls::new(&host, quit.clone(), String::new(), crate::output::Wake::default());
        let press = |code| Event::Key(KeyEvent::new(code, Mod::NONE));

        controls.page.back = true;
        controls.playing = false;
        controls.handle(&mut view, press(K::Char('q')), 30)?;
        assert!(quit.load(Ordering::Relaxed));

        quit.store(false, Ordering::Relaxed);
        controls.playing = true;
        controls.page.detail = true;
        controls.handle(&mut view, press(K::Char('q')), 30)?;
        assert!(!quit.load(Ordering::Relaxed));
        assert!(controls.pending_quit());

        controls.handle(&mut view, press(K::Esc), 30)?;
        assert!(!controls.pending_quit());
        assert!(!quit.load(Ordering::Relaxed));

        controls.handle(&mut view, press(K::Char('q')), 30)?;
        assert!(controls.pending_quit());
        controls.handle(&mut view, press(K::Char('q')), 30)?;
        assert!(quit.load(Ordering::Relaxed));

        quit.store(false, Ordering::Relaxed);
        controls.page.mini = true;
        controls.handle(&mut view, press(K::Char('q')), 30)?;
        assert!(!quit.load(Ordering::Relaxed));
        assert!(controls.pending_quit());
        controls.handle(&mut view, press(K::Char('q')), 30)?;
        assert!(quit.load(Ordering::Relaxed));
        Ok(())
    }

    #[test]
    fn palette_scope_survives_overlay_panel_and_mini_reading() {
        let view = nsh_platform_tui::AppView::new(nsh_platform_tui::AppOptions::default());
        let host = view.host();
        let quit = Arc::new(AtomicBool::new(false));
        let mut controls = Controls::new(&host, quit, String::new(), crate::output::Wake::default());
        controls.playing = true;
        controls.page.detail = true;
        controls.page.panel = true;
        assert_eq!(controls.palette_playback(), Playback::Video);
        assert_eq!(controls.direct_playback(), Playback::Idle);
        controls.page.mini = true;
        controls.page.reading = true;
        assert_eq!(controls.palette_playback(), Playback::Mini);
        controls.page.live = true;
        assert_eq!(controls.palette_playback(), Playback::MiniLive);
        controls.playing = false;
        controls.page.mini = false;
        assert_eq!(controls.palette_playback(), Playback::Reading);
    }

    #[test]
    fn search_is_blocked_during_preview_and_history_batch() -> io::Result<()> {
        let mut harness = EchoHost::new()?;

        harness.controls.page.preview = true;
        harness.press(K::Char('/'), Mod::NONE)?;
        assert!(harness.controls.palette.is_none());
        harness.press(K::Char('f'), Mod::CONTROL)?;
        assert!(harness.controls.palette.is_none());

        harness.controls.page.preview = false;
        harness.controls.page.history_batch = true;
        harness.press(K::Char('/'), Mod::NONE)?;
        assert!(harness.controls.palette.is_none());
        harness.press(K::Char('f'), Mod::CONTROL)?;
        assert!(harness.controls.palette.is_none());

        harness.controls.page.history_batch = false;
        harness.press(K::Char('f'), Mod::CONTROL)?;
        harness.press(K::Char('/'), Mod::NONE)?;
        assert!(harness.controls.palette.is_some());
        assert_eq!(harness.collect(1), [json!(["giligili.terminal", "fullSearch"])]);
        Ok(())
    }

    #[test]
    fn handle_wheel_steps_palette_by_multi_notch_delta() -> io::Result<()> {
        let mut view = nsh_platform_tui::AppView::new(nsh_platform_tui::AppOptions::default());
        let host = view.host();
        let quit = Arc::new(AtomicBool::new(false));
        let mut controls = Controls::new(&host, quit, String::new(), crate::output::Wake::default());
        let mut palette = Palette::commands(Playback::Idle, false, &[]);
        let area = ratatui_core::layout::Rect::new(0, 0, 80, 24);
        let mut buffer = ratatui_core::buffer::Buffer::empty(area);
        palette.draw(area, &mut buffer, controls.theme);
        controls.palette = Some(palette);

        let before = controls.palette.as_ref().map(|p| p.hover_state().0);
        assert_eq!(before, Some(0));
        assert!(controls.handle_wheel(&mut view, 20, 10, Mod::NONE, 4, 24)?);
        let after_down = controls.palette.as_ref().map(|p| p.hover_state().0);
        assert_eq!(after_down, Some(4));
        assert!(controls.handle_wheel(&mut view, 20, 10, Mod::NONE, -2, 24)?);
        let after_up = controls.palette.as_ref().map(|p| p.hover_state().0);
        assert_eq!(after_up, Some(2));
        Ok(())
    }
}
