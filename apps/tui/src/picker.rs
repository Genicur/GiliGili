use std::{
    fs::File,
    io::{self, Read},
    ops::ControlFlow,
    path::{Path, PathBuf, MAIN_SEPARATOR, is_separator},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
};

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use nsh_core::{
    ImageData,
    file_dialog::passes,
    picker::{FilePickRequest, PickRequest, PickedFile, finish_files},
    geometry::{DevicePixels, Size},
};
use nsh_platform_tui::HostChannel;
use ratatui_core::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use ui_model::design::theme::Palette;
use unicode_width::UnicodeWidthStr;
use ui_nsh::kit::files::{FileRequest, Paste, PasteRequest};

use crate::{
    output::Wake,
    palette::{Line, resize_notice},
};

type Job = Box<dyn FnOnce() + Send>;
type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "请指定可访问的常规文件，不支持软链接和设备";

#[derive(Default)]
struct PickerWorker {
    sender: Option<SyncSender<Job>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl PickerWorker {
    fn try_send(&mut self, job: Job) -> bool {
        if self.sender.is_none() {
            let (tasks, jobs) = mpsc::sync_channel::<Job>(1);
            let Ok(handle) = thread::Builder::new().name("tui-picker".into()).spawn(move || {
                for job in jobs {
                    job();
                }
            }) else {
                return false;
            };
            self.sender = Some(tasks);
            self.handle = Some(handle);
        }
        self.sender.as_ref().is_some_and(|tasks| tasks.try_send(job).is_ok())
    }

    fn join(&mut self) {
        self.sender = None;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PickerWorker {
    fn drop(&mut self) {
        self.join();
    }
}

pub struct Picker {
    incoming: Receiver<Prompt>,
    worker: PickerWorker,
    wake: Wake,
    dialog: Option<Prompt>,
}

enum Prompt {
    File(Box<Dialog>),
    Paste(PasteDialog),
}

impl Prompt {
    fn active(&self) -> bool {
        match self {
            Self::File(dialog) => dialog.request.active(),
            Self::Paste(dialog) => dialog.request.active(),
        }
    }
}

struct PasteDialog {
    request: PasteRequest,
    close: Job,
    area: Rect,
    message: &'static str,
}

enum Loaded {
    Entries(Vec<String>),
    Files(Vec<PickedFile>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Complete,
    Add,
    Cancel,
    Open,
}

struct Dialog {
    request: FileRequest,
    close: Job,
    line: Line,
    chosen: Vec<String>,
    entries: Vec<String>,
    selected: usize,
    offset: usize,
    buttons: Vec<(std::ops::Range<u16>, Button)>,
    area: Rect,
    message: &'static str,
    pending: Option<Receiver<Result<Loaded>>>,
}

impl Picker {
    pub fn install(host: &HostChannel, wake: Wake) -> io::Result<Self> {
        let (send, incoming) = mpsc::sync_channel(1);
        let paste = send.clone();
        let paste_wake = wake.clone();
        host.handle("giligili.pasteText", move |call| {
            let Some(request) = call.data().as_u64().and_then(PasteRequest::take) else {
                return call.reject("粘贴请求已失效");
            };
            let _ = paste.try_send(Prompt::Paste(PasteDialog {
                request,
                close: Box::new(move || call.resolve(serde_json::Value::Null)),
                area: Rect::default(),
                message: "",
            }));
            paste_wake.notify();
        });
        let pick_wake = wake.clone();
        host.handle("giligili.pickFiles", move |call| {
            let Some(request) = call.data().as_u64().and_then(FileRequest::take) else {
                return call.reject("文件选择请求已失效");
            };
            let _ = send.try_send(Prompt::File(Box::new(Dialog {
                request,
                close: Box::new(move || call.resolve(serde_json::Value::Null)),
                line: Line::default(),
                chosen: Vec::new(),
                entries: Vec::new(),
                selected: 0,
                offset: 0,
                buttons: Vec::new(),
                area: Rect::default(),
                message: "",
                pending: None,
            })));
            pick_wake.notify();
        });
        Ok(Self {
            incoming,
            worker: PickerWorker::default(),
            wake,
            dialog: None,
        })
    }

    pub fn shutdown(&mut self, host: &HostChannel) {
        host.remove_handler("giligili.pasteText");
        host.remove_handler("giligili.pickFiles");
        self.dialog = None;
        self.worker.join();
    }

    pub fn active(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn footer(&self) -> Option<(&'static str, &'static [&'static str])> {
        match self.dialog.as_ref()? {
            Prompt::File(_) => Some((" 文件 ", &["输入或粘贴路径", "Tab 补全", "↑ ↓ 选择", "Esc 取消"])),
            Prompt::Paste(_) => Some((" 粘贴 ", &["请使用终端的粘贴快捷键", "Esc 取消"])),
        }
    }

    fn finish(&mut self, files: Vec<PickedFile>) {
        if let Some(Prompt::File(dialog)) = self.dialog.take() {
            dialog.request.finish(files);
            (dialog.close)();
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(dialog) = self.dialog.as_mut() else {
            self.dialog = self.incoming.try_recv().ok().filter(Prompt::active);
            return self.active();
        };
        if !dialog.active() {
            self.dialog = None;
            return true;
        }
        let Prompt::File(dialog) = dialog else {
            return false;
        };
        let Some(pending) = dialog.pending.as_ref() else {
            return false;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("无法读取文件"),
        };
        dialog.pending = None;
        match result {
            Ok(Loaded::Entries(items)) => {
                dialog.entries = items;
                dialog.selected = 0;
                dialog.offset = 0;
                dialog.message = "";
                if dialog.entries.len() == 1 {
                    dialog.fill(0);
                }
            }
            Ok(Loaded::Files(files)) => self.finish(files),
            Err(error) => dialog.message = error,
        }
        true
    }

    pub fn handle_wheel(&mut self, column: u16, row: u16, delta: i16) -> bool {
        let Some(dialog) = self.dialog.as_mut() else {
            return false;
        };
        if let Prompt::File(d) = dialog
            && delta != 0
            && !d.area.is_empty()
            && d.area.contains((column, row).into())
        {
            d.step(isize::from(delta));
        }
        true
    }

    pub fn handle(&mut self, event: &Event) -> bool {
        if matches!(event, Event::FocusGained | Event::FocusLost | Event::Resize(..))
            || matches!(event, Event::Key(key) if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            return false;
        }
        let d = match self.dialog.as_mut() {
            Some(Prompt::Paste(dialog)) => {
                if let ControlFlow::Break(value) = dialog.handle(event)
                    && let Some(Prompt::Paste(done)) = self.dialog.take()
                {
                    done.request.finish(value);
                    (done.close)();
                }
                return true;
            }
            Some(Prompt::File(d)) => d,
            None => return false,
        };
        match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                use KeyCode::*;
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match (k.code, ctrl) {
                    (Esc, _) | (Char('['), true) => self.finish(Vec::new()),
                    _ if d.area.is_empty() || d.pending.is_some() => {}
                    (Up | BackTab, _) | (Char('p'), true) => d.step(-1),
                    (Down, _) | (Char('n'), true) => d.step(1),
                    (Tab | Enter, _) if !d.entries.is_empty() => d.fill(d.selected),
                    (Tab, _) => d.submit(&mut self.worker, &self.wake, true),
                    (Enter, _) => d.submit(&mut self.worker, &self.wake, false),
                    (Char('t'), true) if d.request.options.files.multiple() => d.add(),
                    (Backspace, _) if d.line.text.is_empty() && !d.chosen.is_empty() => {
                        if let Some(path) = d.chosen.pop() {
                            d.line.insert(&path);
                            d.reset();
                        }
                    }
                    _ if d.line.key(k.code, ctrl, k.modifiers) => d.reset(),
                    _ => {}
                }
            }
            Event::Paste(value) if !d.area.is_empty() && d.pending.is_none() => {
                let value = value.trim_end_matches(['\r', '\n']);
                if !valid_text(value) || value.len() + d.line.text.len() > 16384 {
                    d.message = "请粘贴单行路径";
                } else {
                    d.line.insert(value);
                    d.reset();
                }
            }
            Event::Mouse(m) if !d.area.is_empty() => {
                let a = d.area;
                let click = MouseEventKind::Down(MouseButton::Left);
                if !a.contains((m.column, m.row).into()) {
                    if m.kind == click {
                        self.finish(Vec::new());
                    }
                    return true;
                }
                match m.kind {
                    MouseEventKind::ScrollDown => d.step(1),
                    MouseEventKind::ScrollUp => d.step(-1),
                    kind if kind == click => {
                        let row = m.row - a.y;
                        let button = if m.row == a.bottom() - 1 {
                            d.buttons
                                .iter()
                                .find(|(range, _)| range.contains(&m.column))
                                .map(|(_, b)| *b)
                        } else if row == 0 && m.column >= a.right() - 4 {
                            Some(Button::Cancel)
                        } else {
                            None
                        };
                        match button {
                            Some(Button::Cancel) => self.finish(Vec::new()),
                            _ if d.pending.is_some() => {}
                            Some(Button::Complete) => d.submit(&mut self.worker, &self.wake, true),
                            Some(Button::Add) => d.add(),
                            Some(Button::Open) if d.entries.is_empty() => {
                                d.submit(&mut self.worker, &self.wake, false)
                            }
                            Some(Button::Open) => d.fill(d.selected),
                            None if row == 1 => {
                                d.line.click(usize::from(m.column.saturating_sub(a.x + 2)));
                            }
                            None if row >= 2 && m.row < a.bottom() - 2 => {
                                d.fill(d.offset + usize::from(row - 2));
                            }
                            None => {}
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        true
    }

    pub fn draw(&mut self, area: Rect, buffer: &mut Buffer, palette: Palette) -> Option<(u16, u16)> {
        let area = area.intersection(buffer.area);
        match self.dialog.as_mut()? {
            Prompt::File(dialog) => dialog.draw(area, buffer, palette),
            Prompt::Paste(dialog) => {
                dialog.draw(area, buffer, palette);
                None
            }
        }
    }
}

impl PasteDialog {
    fn handle(&mut self, event: &Event) -> ControlFlow<Option<String>> {
        match event {
            Event::Key(key)
                if key.kind != KeyEventKind::Release
                    && (key.code == KeyCode::Esc
                        || key.code == KeyCode::Char('[')
                            && key.modifiers.contains(KeyModifiers::CONTROL)) =>
            {
                ControlFlow::Break(None)
            }
            _ if self.area.is_empty() => ControlFlow::Continue(()),
            Event::Mouse(m)
                if m.kind == MouseEventKind::Down(MouseButton::Left)
                    && (!self.area.contains((m.column, m.row).into())
                        || m.row == self.area.y && m.column >= self.area.right().saturating_sub(4)
                        || self.area.height == 3 && m.row + 1 == self.area.bottom()) =>
            {
                ControlFlow::Break(None)
            }
            Event::Paste(text) => {
                let value = text.trim();
                if value.is_empty() || !valid_text(value) {
                    self.message = "请粘贴单行文字";
                } else if value.len() > 16384 {
                    self.message = "粘贴内容过长";
                } else {
                    return ControlFlow::Break(Some(value.to_owned()));
                }
                ControlFlow::Continue(())
            }
            _ => ControlFlow::Continue(()),
        }
    }

    fn draw(&mut self, area: Rect, buffer: &mut Buffer, palette: Palette) {
        let width = area.width.min(46);
        let height = area.height.min(3);
        if width < 23 || height < 3 {
            self.area = Rect::default();
            resize_notice(area, buffer, palette);
            return;
        }
        let x = area.x + (area.width - width) / 2;
        let y = area.y + (area.height - height) / 3;
        self.area = Rect::new(x, y, width, height);
        let base = palette.base;
        let rgb = Color::from_u32;
        let style = Style::new().fg(rgb(base.ink)).bg(rgb(base.popover));
        let muted = style.fg(rgb(base.muted));
        let title = match self.request.options {
            Paste::Search => "粘贴搜索词或链接",
            Paste::DeviceLogin => "粘贴登录二维码链接",
        };
        let hint = match self.request.options {
            _ if width < 38 => "Ctrl+Shift+V / ⌘V",
            Paste::Search => "Ctrl+Shift+V 或 ⌘V  填入搜索框",
            Paste::DeviceLogin => "Ctrl+Shift+V 或 ⌘V  识别待登录设备",
        };
        let (footer, footer_style) = if self.message.is_empty() {
            ("Esc 取消", muted)
        } else {
            (self.message, style.fg(rgb(palette.status.warning.ink)))
        };
        let rows = [
            (title, style.fg(rgb(palette.accent_ink)).add_modifier(Modifier::BOLD)),
            (hint, style.bg(rgb(base.chrome))),
            (footer, footer_style),
        ];
        for (row, (line, style)) in (y..self.area.bottom()).zip(rows) {
            if x > buffer.area.x && buffer[(x - 1, row)].symbol().width() > 1 {
                buffer[(x - 1, row)].set_char(' ');
            }
            for col in x..self.area.right() {
                buffer[(col, row)].reset();
                buffer[(col, row)].set_style(style);
            }
            let reserve = if row == y && width >= 6 { 5 } else { 2 };
            if width > reserve {
                buffer.set_stringn(x + 1, row, line, usize::from(width - reserve), style);
            }
        }
        if width >= 6 {
            buffer.set_string(self.area.right() - 3, y, "×", muted);
        }
    }
}

impl Dialog {
    fn reset(&mut self) {
        self.entries.clear();
        self.selected = 0;
        self.offset = 0;
        self.message = "";
    }

    fn step(&mut self, delta: isize) {
        if !self.entries.is_empty() {
            self.selected =
                (self.selected as isize + delta).rem_euclid(self.entries.len() as isize) as usize;
        }
    }

    fn fill(&mut self, index: usize) {
        if let Some(path) = self.entries.get(index) {
            self.line = Line::default();
            self.line.insert(path);
            self.reset();
        }
    }

    fn add(&mut self) {
        if !self.entries.is_empty() {
            self.fill(self.selected);
        }
        if self.line.text.is_empty() || self.line.text.ends_with(is_separator) {
            self.message = "请先指定文件";
        } else if self.chosen.len() >= self.request.options.files.limit as usize {
            self.message = "已达到选择上限";
        } else if self.chosen.contains(&self.line.text) {
            self.message = "该文件已在列表中";
        } else {
            self.chosen.push(std::mem::take(&mut self.line).text);
            self.reset();
        }
    }

    fn submit(&mut self, worker: &mut PickerWorker, wake: &Wake, suggest: bool) {
        let options = self.request.options.files.clone();
        let image = self.request.options.image;
        let line = self.line.text.clone();
        let mut paths = self.chosen.clone();
        if !suggest && !line.is_empty() && !paths.contains(&line) {
            paths.push(line.clone());
        }
        if !suggest && paths.is_empty() {
            self.message = "请输入文件路径";
            return;
        }
        let (done, pending) = mpsc::sync_channel(1);
        let wake = wake.clone();
        let job = move || {
            let result = if suggest {
                complete(&options, &line).map(Loaded::Entries)
            } else {
                load(&options, &paths).and_then(|files| {
                    if let Some(request) = image {
                        let file = files.into_iter().next().ok_or(INVALID)?;
                        return prepare_image(file, request).map(|file| Loaded::Files(vec![file]));
                    }
                    Ok(Loaded::Files(files))
                })
            };
            let _ = done.send(result);
            wake.notify();
        };
        self.reset();
        if worker.try_send(Box::new(job)) {
            self.pending = Some(pending);
        } else {
            self.message = "文件选择器忙，请稍后重试";
        }
    }

    fn draw(&mut self, area: Rect, buffer: &mut Buffer, palette: Palette) -> Option<(u16, u16)> {
        let width = area.width.saturating_sub(4).min(72);
        self.buttons.clear();
        let multiple = self.request.options.files.multiple();
        let min_width = if multiple { 21 } else { 16 };
        if width < min_width || area.height < 4 + u16::from(!self.entries.is_empty()) {
            self.area = Rect::default();
            resize_notice(area, buffer, palette);
            return None;
        }
        let height = area.height.min(4 + self.entries.len().min(8) as u16);
        let x = area.x + (area.width - width) / 2;
        let y = area.y + area.height.saturating_sub(12) / 4;
        let a = Rect::new(x, y, width, height);
        self.area = a;
        let base = palette.base;
        let rgb = Color::from_u32;
        let style = Style::new().fg(rgb(base.ink)).bg(rgb(base.popover));
        let accent = style.fg(rgb(palette.accent_ink)).add_modifier(Modifier::BOLD);
        let muted = style.fg(rgb(base.muted));
        let input = style.bg(rgb(base.chrome));
        let selected = style.bg(rgb(palette.accent.selection));
        let visible = usize::from(height - 4);
        self.offset = self
            .offset
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(visible));
        for row in y..a.bottom() {
            if buffer[(x - 1, row)].symbol().width() > 1 {
                buffer[(x - 1, row)].set_char(' ');
            }
            let bg = if row == y + 1 {
                input
            } else if row >= y + 2
                && row < a.bottom() - 2
                && self.offset + usize::from(row - y - 2) == self.selected
            {
                selected
            } else {
                style
            };
            for col in x..a.right() {
                let cell = &mut buffer[(col, row)];
                cell.reset();
                cell.set_style(bg);
            }
        }
        let options = &self.request.options.files;
        let title = options.filters.first().map_or("文件", |f| f.name.as_str());
        let heading = format!("选择{title}   ≤ {} MiB", options.size_limit().div_ceil(1024 * 1024));
        let heading = crate::palette::find::elide(&heading, usize::from(width - 5));
        buffer.set_stringn(x + 1, y, &heading, usize::from(width - 5), accent);
        buffer.set_string(a.right() - 3, y, "×", muted);
        let inner = usize::from(width - 3);
        let (text, cursor) = self.line.visible(inner);
        if text.is_empty() {
            buffer.set_stringn(
                x + 2,
                y + 1,
                " 输入或粘贴路径，支持 ~/ 和相对路径",
                inner,
                input.fg(rgb(base.muted)),
            );
        } else {
            buffer.set_stringn(x + 2, y + 1, text, inner, input);
        }
        for (i, entry) in self.entries.iter().enumerate().skip(self.offset).take(visible) {
            let bg = if i == self.selected { selected } else { style };
            let name = Path::new(entry)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let label = if entry.ends_with(is_separator) {
                format!("› {name}/")
            } else {
                format!("  {name}")
            };
            let label = crate::palette::find::elide(&label, inner);
            buffer.set_stringn(x + 1, y + 2 + (i - self.offset) as u16, &label, inner, bg);
        }
        let note = if self.pending.is_some() {
            "正在读取…".to_owned()
        } else if !self.message.is_empty() {
            self.message.to_owned()
        } else if !self.entries.is_empty() {
            format!("{} / {}    ↑↓ 选择   Enter 填入", self.selected + 1, self.entries.len())
        } else if let Some(last) = self.chosen.last() {
            format!("已选 {} / {}  ·  {}    退格可撤回", self.chosen.len(), options.limit, last)
        } else {
            options
                .filters
                .iter()
                .flat_map(|f| f.extensions.iter().cloned())
                .collect::<Vec<_>>()
                .join("  ")
        };
        let note_style = if self.message.is_empty() {
            muted
        } else {
            style.fg(rgb(palette.status.warning.ink))
        };
        let note = crate::palette::find::elide(&note, inner);
        buffer.set_stringn(x + 1, a.bottom() - 2, &note, inner, note_style);
        let compact = width < if multiple { 42 } else { 28 };
        let confirm = if self.entries.is_empty() {
            "打开"
        } else {
            "填入"
        };
        let mut col = x + 1;
        for (button, label, short) in [
            (Button::Complete, "Tab 补全", "补全"),
            (Button::Add, "Ctrl+T 添加", "添加"),
            (Button::Cancel, "Esc 取消", "取消"),
            (Button::Open, confirm, confirm),
        ] {
            if button == Button::Add && !multiple {
                continue;
            }
            let style = if button == Button::Open {
                col = a.right() - 5;
                accent
            } else {
                muted
            };
            let text = if compact { short } else { label };
            let (end, _) = buffer.set_stringn(col, a.bottom() - 1, text, text.width(), style);
            self.buttons.push((col..end, button));
            col = end.saturating_add(if compact { 1 } else { 3 });
        }
        Some((x + 2 + cursor as u16, y + 1))
    }
}

fn valid_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn expand(path: &str) -> Result<PathBuf> {
    if !valid_text(path) {
        return Err(INVALID);
    }
    let path = Path::new(path);
    let path = if let Ok(relative) = path.strip_prefix("~") {
        dirs::home_dir().ok_or(INVALID)?.join(relative)
    } else {
        path.to_owned()
    };
    let absolute = std::path::absolute(path).map_err(|_| INVALID)?;
    let mut clean = PathBuf::new();
    for part in absolute.components() {
        if part == std::path::Component::ParentDir {
            clean.pop();
        } else {
            clean.push(part);
        }
    }
    if ["/proc", "/sys", "/dev"].iter().any(|p| clean.starts_with(p)) {
        return Err(INVALID);
    }
    Ok(clean)
}

fn complete(request: &FilePickRequest, text: &str) -> Result<Vec<String>> {
    let (prefix, partial) = text.split_at(text.rfind(is_separator).map_or(0, |i| i + 1));
    let directory = expand(if prefix.is_empty() { "." } else { prefix })?;
    let mut matches = Vec::new();
    access::list(&directory, |name, folder| {
        if !valid_text(name)
            || name == "."
            || name == ".."
            || (name.starts_with('.') && !partial.starts_with('.'))
            || !name.starts_with(partial)
        {
            return ControlFlow::Continue(());
        }
        if folder || passes(&request.filters, Path::new(name)) {
            let mut entry = String::with_capacity(prefix.len() + name.len() + usize::from(folder));
            entry.push_str(prefix);
            entry.push_str(name);
            if folder {
                entry.push(MAIN_SEPARATOR);
            }
            matches.push(entry);
            if matches.len() >= 256 {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    })
    .map_err(|_| "无法打开目录，请检查路径与权限")?;
    if matches.is_empty() {
        return Err("没有匹配的文件或目录");
    }
    matches.sort_unstable();
    Ok(matches)
}

fn prepare_image(file: PickedFile, request: PickRequest) -> Result<PickedFile> {
    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, metadata::Orientation};
    use std::io::Cursor;
    const BAD: &str = "无法解码图片，请选择有效的 JPEG、PNG、WebP 或 GIF";
    const LARGE: &str = "图片分辨率过高，请先缩小再导入";
    let mut reader = ImageReader::new(Cursor::new(file.data.bytes()))
        .with_guessed_format()
        .map_err(|_| BAD)?;
    let format = reader.format().ok_or(BAD)?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(BAD);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|err| {
        if matches!(err, image::ImageError::Limits(_)) {
            LARGE
        } else {
            BAD
        }
    })?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > 24 * 1024 * 1024
        || decoder.total_bytes() > 96 * 1024 * 1024
    {
        return Err(LARGE);
    }
    let orientation = decoder.orientation().map_err(|_| BAD)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| BAD)?;
    image.apply_orientation(orientation);
    let size = Size::new(DevicePixels(image.width() as i32), DevicePixels(image.height() as i32));
    let target = request.scaled_size(size);
    if target == size && orientation == Orientation::NoTransforms {
        return Ok(PickedFile::new(file.name, format.to_mime_type(), file.data));
    }
    if target != size {
        image = image.thumbnail_exact(target.width.0 as u32, target.height.0 as u32);
    }
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image.into_rgba8())
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| BAD)?;
    Ok(PickedFile::new(file.name, "image/png", ImageData::new(output.into_inner())))
}

fn load(request: &FilePickRequest, paths: &[String]) -> Result<Vec<PickedFile>> {
    if paths.is_empty() || paths.len() > request.limit as usize {
        return Err("已超过选择数量上限");
    }
    let mut files = Vec::with_capacity(paths.len());
    for input in paths {
        let path = expand(input)?;
        if !passes(&request.filters, &path) {
            return Err("不支持此扩展名，请按提示选择文件");
        }
        let name = path.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
        let file = access::open(&path).map_err(|_| INVALID)?;
        let metadata = file.metadata().map_err(|_| INVALID)?;
        let limit = request.size_limit();
        if !metadata.is_file() {
            return Err(INVALID);
        }
        if metadata.len() > limit {
            return Err("文件过大，请选择较小的文件");
        }
        let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
        file.take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "无法读取文件")?;
        if bytes.len() as u64 > limit {
            return Err("文件过大，请选择较小的文件");
        }
        let mut file = PickedFile::default();
        file.name = name.to_owned();
        file.data = ImageData::new(bytes);
        file.last_modified = metadata.modified().ok();
        files.push(file);
    }
    Ok(finish_files(request, files))
}

#[cfg(unix)]
mod access {
    use super::*;
    use rustix::{
        fd::OwnedFd,
        fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat},
    };

    const FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);

    fn directory(path: &Path) -> io::Result<OwnedFd> {
        let flags = FLAGS | OFlags::DIRECTORY;
        let mut fd = rustix::fs::open("/", flags, Mode::empty())?;
        for component in path.iter().skip(1) {
            fd = openat(&fd, component, flags, Mode::empty())?;
        }
        Ok(fd)
    }

    pub fn open(path: &Path) -> io::Result<File> {
        let parent = directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let stat = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(openat(&parent, name, FLAGS, Mode::empty())?.into())
    }

    pub fn list(path: &Path, mut push: impl FnMut(&str, bool) -> ControlFlow<()>) -> io::Result<()> {
        for entry in Dir::new(directory(path)?)?.take(16384) {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            let flow = match entry.file_type() {
                FileType::Directory => push(name, true),
                FileType::RegularFile => push(name, false),
                _ => continue,
            };
            if flow.is_break() {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(not(unix))]
mod access {
    use super::*;

    fn check(path: &Path) -> io::Result<()> {
        for part in path.ancestors() {
            if part.symlink_metadata()?.is_symlink() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        Ok(())
    }

    pub fn open(path: &Path) -> io::Result<File> {
        check(path)?;
        if !path.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        File::open(path)
    }

    pub fn list(path: &Path, mut push: impl FnMut(&str, bool) -> ControlFlow<()>) -> io::Result<()> {
        check(path)?;
        for entry in std::fs::read_dir(path)?.take(16384) {
            let entry = entry?;
            let kind = entry.file_type()?;
            if (kind.is_dir() || kind.is_file())
                && let Some(name) = entry.file_name().to_str()
                && push(name, kind.is_dir()).is_break()
            {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, MouseEvent};
    use nsh_core::{
        element::{host_post, spawn, view},
        file_dialog::FileFilter,
        prelude::{component, IntoElement},
    };
    use nsh_platform_tui::{AppOptions, AppView, Root};
    use ratatui_core::{backend::TestBackend, terminal::Terminal};
    use std::time::{Duration, Instant};

    fn picker_dir() -> io::Result<tempfile::TempDir> {
        tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)
    }

    fn settings() -> FilePickRequest {
        FilePickRequest::default()
            .filter(FileFilter::new("设置", ["json"]))
            .max_size(16)
    }

    #[test]
    fn extension_size_count_and_name_are_checked_before_import() -> io::Result<()> {
        let tmp = picker_dir()?;
        let path = tmp.path().join("汉 字.JSON");
        let paths = [path.display().to_string()];
        std::fs::write(&path, b"{}")?;
        let files = load(&settings(), &paths).map_err(io::Error::other)?;
        assert_eq!(files[0].name, "汉 字.JSON");
        assert_eq!(files[0].data.bytes(), b"{}");
        assert!(load(&settings(), &[paths[0].clone(), paths[0].clone()]).is_err());
        assert!(load(&settings().max_size(1), &paths).is_err());
        let hidden = tmp.path().join(".hidden.json");
        std::fs::write(&hidden, b"{}")?;
        let rejected = tmp.path().join("file.txt");
        std::fs::write(&rejected, b"{}")?;
        assert!(load(&settings(), &[rejected.display().to_string()]).is_err());
        let dir = format!("{}{MAIN_SEPARATOR}", tmp.path().display());
        assert_eq!(complete(&settings(), &dir).map_err(io::Error::other)?, paths);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linked_files_linked_parents_and_pipes_are_not_read() -> io::Result<()> {
        use rustix::fs::{mkfifoat, CWD, Mode};
        use std::os::unix::fs::symlink;
        let tmp = picker_dir()?;
        let root = tmp.path();
        std::fs::write(root.join("valid.json"), b"{}")?;
        symlink(root.join("valid.json"), root.join("link.json"))?;
        symlink(root, root.join("loop"))?;
        mkfifoat(CWD, root.join("pipe.json"), Mode::RUSR)?;
        for name in ["link.json", "loop/valid.json", "pipe.json"] {
            assert!(load(&settings(), &[root.join(name).display().to_string()]).is_err());
        }
        Ok(())
    }

    #[component]
    fn PasteText() -> impl IntoElement {
        spawn(async move {
            for kind in [Paste::Search, Paste::DeviceLogin, Paste::DeviceLogin] {
                let value = ui_nsh::kit::files::paste(kind).await;
                host_post("paste.result", serde_json::json!(value));
            }
        });
        view()
    }

    #[test]
    fn paste_is_explicit_single_use_and_cancellable() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut options = AppOptions::default();
        options.data_dir = Some(tmp.path().join("app"));
        let mut view = AppView::new(options);
        let host = view.host();
        let (tx, rx) = mpsc::channel();
        host.handle("paste.result", move |mut call| {
            let _ = tx.send(call.take_data());
            call.resolve(serde_json::Value::Null);
        });
        let mut picker = Picker::install(&host, Wake::default())?;
        view.load(
            Root::of::<PasteText>()
                .capabilities_json(r#"{"host":["giligili.pasteText","paste.result"]}"#),
        )?;
        let palette = Palette::new(Default::default(), Default::default(), Default::default(), true);
        let wait = |picker: &mut Picker| -> io::Result<()> {
            let start = Instant::now();
            while !picker.active() {
                picker.poll();
                if start.elapsed() > Duration::from_secs(5) {
                    return Err(io::Error::other("等待粘贴请求超时"));
                }
                thread::sleep(Duration::from_millis(5));
            }
            for (w, h) in [(2, 1), (30, 4), (72, 10)] {
                let area = Rect::new(0, 0, w, h);
                let mut buffer = Buffer::empty(area);
                picker.draw(area, &mut buffer, palette);
                if w == 2 {
                    assert!(picker.handle(&Event::Paste("未显示时忽略".into())));
                    assert!(picker.active());
                } else if w == 72 {
                    assert!(buffer.content.iter().any(|c| c.symbol() == "粘"));
                }
            }
            Ok(())
        };
        wait(&mut picker)?;
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        assert!(picker.handle(&key(KeyCode::Enter)));
        assert!(picker.handle(&Event::Paste("多行\n文字".into())));
        assert!(picker.handle(&Event::Paste("a".repeat(16385))));
        assert!(picker.active() && rx.try_recv().is_err());
        assert!(picker.handle(&Event::Paste(" 中文搜索 🐈\r\n".into())));
        wait(&mut picker)?;
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).ok(),
            Some(serde_json::json!("中文搜索 🐈"))
        );
        assert!(picker.handle(&key(KeyCode::Esc)));
        wait(&mut picker)?;
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).ok(), Some(serde_json::Value::Null));
        let synthetic = "https://example.invalid/fixture";
        assert!(picker.handle(&Event::Paste(synthetic.into())));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).ok(),
            Some(serde_json::json!(synthetic))
        );
        assert!(!picker.active());
        assert!(!picker.handle(&Event::Paste("忽略".into())));
        view.stop();
        picker.shutdown(&host);
        Ok(())
    }

    fn picture(width: u32, height: u32) -> io::Result<Vec<u8>> {
        let mut bytes = io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, height, image::Rgba([63, 127, 191, 123]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .map_err(io::Error::other)?;
        Ok(bytes.into_inner())
    }

    #[test]
    fn pictures_respect_the_shared_limits_and_preserve_transparency() -> io::Result<()> {
        use mobile_client::preferences::appearance::{EDGE, Import};
        let mut request = PickRequest::default();
        request.max_dimension = Some(DevicePixels(EDGE as i32));
        let prepare = |bytes| {
            let file = PickedFile::new("测试.png", "image/png", ImageData::new(bytes));
            prepare_image(file, request)
        };
        assert!(prepare(vec![1, 2, 3]).is_err());
        assert!(prepare(picture(8193, 1)?).is_err());
        let bytes = picture(2 * EDGE, 12)?;
        assert!(Import::wallpaper(&bytes).is_err());
        let resized = prepare(bytes).map_err(io::Error::other)?;
        let (_, result) = Import::wallpaper(resized.data.bytes()).map_err(io::Error::other)?;
        assert_eq!((result.width, result.height), (EDGE, 6));
        assert_eq!(&result.pixels[..4], &[63, 127, 191, 123]);
        let small = picture(4, 4)?;
        assert_eq!(prepare(small.clone()).map_err(io::Error::other)?.data.bytes(), small);
        Ok(())
    }

    #[component]
    fn ChooseFile() -> impl IntoElement {
        spawn(async move {
            for _ in 0..2 {
                let items = ui_nsh::kit::files::pick(settings()).await;
                host_post("pick.result", serde_json::json!(items.first().map(|f| f.name.clone())));
            }
            let mut request = PickRequest::default();
            request.max_dimension = Some(DevicePixels(1024));
            let picture = ui_nsh::kit::files::pick_image("头像", request).await;
            host_post(
                "pick.result",
                serde_json::json!(picture.map(|f| (f.size.width.0, f.size.height.0))),
            );
        });
        view()
    }

    #[test]
    fn native_dialog_cancels_then_completes_without_reading_until_submit() -> io::Result<()> {
        let tmp = picker_dir()?;
        let mut options = AppOptions::default();
        options.data_dir = Some(tmp.path().join("app"));
        let mut view = AppView::new(options);
        let host = view.host();
        let (tx, rx) = mpsc::channel();
        host.handle("pick.result", move |mut call| {
            let _ = tx.send(call.take_data());
            call.resolve(serde_json::Value::Null);
        });
        let mut picker = Picker::install(&host, Wake::default())?;
        let mut terminal =
            Terminal::new(TestBackend::new(65, 18)).unwrap_or_else(|never| match never {});
        let root = Root::of::<ChooseFile>()
            .capabilities_json(r#"{"host":["giligili.pickFiles","pick.result"]}"#);
        view.load(root)?;
        let mut wait = |picker: &mut Picker, until: fn(&Picker) -> bool| -> io::Result<()> {
            let start = Instant::now();
            loop {
                picker.poll();
                terminal
                    .draw(|frame| {
                        let area = frame.area();
                        view.render(frame, area);
                        picker.draw(
                            area,
                            frame.buffer_mut(),
                            Palette::new(
                                Default::default(),
                                Default::default(),
                                Default::default(),
                                true,
                            ),
                        );
                    })
                    .unwrap_or_else(|never| match never {});
                if until(picker) {
                    return Ok(());
                }
                if start.elapsed() > Duration::from_secs(5) {
                    return Err(io::Error::other("等待选择器响应超时"));
                }
                thread::sleep(Duration::from_millis(5));
            }
        };
        let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        wait(&mut picker, Picker::active)?;
        let palette = Palette::new(Default::default(), Default::default(), Default::default(), true);
        let click = |column, row| {
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        assert!(picker.handle(&Event::Paste("保留.json".into())));
        for (width, height) in [(19, 10), (65, 3)] {
            let area = Rect::new(0, 0, width, height);
            let mut buf = Buffer::empty(area);
            assert!(picker.draw(area, &mut buf, palette).is_none());
            assert!(buf.content.iter().any(|c| c.symbol() == "放"));
            assert!(picker.handle(&click(0, 0)));
            assert!(picker.handle(&Event::Paste("忽略".into())));
            assert!(picker.handle(&key(KeyCode::Enter)));
            assert!(
                matches!(&picker.dialog, Some(Prompt::File(d)) if d.line.text == "保留.json" && d.pending.is_none())
            );
        }
        for width in [20, 65] {
            let area = Rect::new(0, 0, width, 10);
            let mut buf = Buffer::empty(area);
            assert!(picker.draw(area, &mut buf, palette).is_some());
            let Some(Prompt::File(d)) = &picker.dialog else {
                return Err(io::ErrorKind::NotFound.into());
            };
            let row = d.area.bottom() - 1;
            let cancel = (0..width)
                .find(|&x| buf[(x, row)].symbol() == "取")
                .ok_or_else(|| io::Error::other("未显示取消操作"))?;
            assert!(
                d.buttons
                    .iter()
                    .any(|(range, button)| *button == Button::Cancel && range.contains(&cancel))
            );
            if width == 65 {
                assert!(picker.handle(&click(cancel, row)));
            }
        }
        wait(&mut picker, Picker::active)?;
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).ok(), Some(serde_json::Value::Null));
        for name in ["测试A.json", "测试B.json"] {
            std::fs::write(tmp.path().join(name), b"{}")?;
        }
        picker.handle(&Event::Paste(tmp.path().join("测试").display().to_string()));
        picker.handle(&key(KeyCode::Tab));
        wait(
            &mut picker,
            |p| matches!(&p.dialog, Some(Prompt::File(d)) if d.entries.len() == 2),
        )?;
        let Some(Prompt::File(file)) = &picker.dialog else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let area = file.area;
        picker.handle(&Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x + 2,
            row: area.y + 3,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(picker.active() && rx.try_recv().is_err());
        std::fs::write(tmp.path().join("测试B.json"), [0u8; 17])?;
        picker.handle(&key(KeyCode::Enter));
        wait(
            &mut picker,
            |p| matches!(&p.dialog, Some(Prompt::File(d)) if !d.message.is_empty()),
        )?;
        std::fs::write(tmp.path().join("测试B.json"), b"{}")?;
        picker.handle(&key(KeyCode::Enter));
        wait(&mut picker, |p| !p.active())?;
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).ok(),
            Some(serde_json::json!("测试B.json"))
        );
        wait(&mut picker, Picker::active)?;
        let path = tmp.path().join("头像.png");
        std::fs::write(&path, b"not an image")?;
        picker.handle(&Event::Paste(path.display().to_string()));
        picker.handle(&key(KeyCode::Enter));
        wait(
            &mut picker,
            |p| matches!(&p.dialog, Some(Prompt::File(d)) if !d.message.is_empty()),
        )?;
        std::fs::write(&path, picture(24, 2048)?)?;
        picker.handle(&key(KeyCode::Enter));
        wait(&mut picker, |p| !p.active())?;
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).ok(),
            Some(serde_json::json!([12, 1024]))
        );
        view.stop();
        picker.shutdown(&host);
        Ok(())
    }
}
