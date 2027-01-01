use std::{
    cell::{Cell, RefCell},
    io::{self, Write},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::fd::{AsFd, BorrowedFd};
#[cfg(unix)]
use std::os::unix::net::UnixStream;

use crossterm::{cursor, event, queue, style::Print, terminal};
use ratatui_core::{
    backend::{Backend, ClearType, WindowSize},
    buffer::{Cell as BufferCell, CellWidth},
    layout::{Position, Size},
    style::{Color, Modifier},
};

const READY_POLL: Duration = Duration::from_millis(5);
const TAIL_POLL: Duration = Duration::from_millis(1).saturating_add(Duration::from_micros(20));
const IDLE_BUFFER_CAP: usize = 256 * 1024;
const IDLE_SHRINK_AFTER: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
pub struct Wake {
    #[cfg(unix)]
    inner: Option<Arc<WakePipe>>,
}

#[cfg(unix)]
struct WakePipe {
    read: UnixStream,
    write: UnixStream,
    pending: AtomicBool,
}

impl Wake {
    pub fn notify(&self) {
        #[cfg(unix)]
        if let Some(pipe) = &self.inner
            && !pipe.pending.swap(true, Ordering::AcqRel)
        {
            let _ = rustix::io::write(&pipe.write, &[1]);
        }
    }

    #[cfg(all(test, unix))]
    pub fn wait_for_notification(&self, timeout: Duration) -> io::Result<()> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let pipe = self
            .inner
            .as_ref()
            .ok_or_else(|| io::Error::other("missing wake pipe"))?;
        let mut fds = [PollFd::new(&pipe.read, PollFlags::IN)];
        let timeout = Timespec::try_from(timeout).map_err(io::Error::other)?;
        poll(&mut fds, Some(&timeout))?;
        if !fds[0].revents().contains(PollFlags::IN) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    pub fn callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let wake = self.clone();
        Arc::new(move || wake.notify())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Input,
    Wake,
    Closed,
}

pub struct Waiter {
    wake: Wake,
    #[cfg(unix)]
    dirty: Cell<bool>,
    #[cfg(unix)]
    check_input: Cell<bool>,
    #[cfg(unix)]
    winch: Arc<AtomicBool>,
    #[cfg(unix)]
    signals: Vec<signal_hook::SigId>,
}

impl Waiter {
    pub fn new(signals: &[i32]) -> io::Result<Self> {
        #[cfg(unix)]
        {
            if !signals.is_empty() {
                let _ = event::poll(Duration::ZERO);
            }
            let (read, write) = UnixStream::pair()?;
            read.set_nonblocking(true)?;
            write.set_nonblocking(true)?;
            let winch = Arc::new(AtomicBool::new(false));
            let mut registered = Vec::with_capacity(signals.len() + 1);
            for &signal in signals {
                registered.push(signal_hook::low_level::pipe::register(signal, write.try_clone()?)?);
                if signal == signal_hook::consts::SIGWINCH {
                    registered.push(signal_hook::flag::register(signal, winch.clone())?);
                }
            }
            Ok(Self {
                wake: Wake {
                    inner: Some(Arc::new(WakePipe { read, write, pending: AtomicBool::new(false) })),
                },
                dirty: Cell::new(false),
                check_input: Cell::new(false),
                winch,
                signals: registered,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = signals;
            Ok(Self { wake: Wake::default() })
        }
    }

    pub fn wake(&self) -> Wake {
        self.wake.clone()
    }

    pub fn clear(&self) {
        #[cfg(unix)]
        if let Some(pipe) = &self.wake.inner
            && (self.dirty.replace(false) || pipe.pending.load(Ordering::Acquire))
        {
            let mut buf = [0u8; 64];
            while matches!(rustix::io::read(&pipe.read, &mut buf), Ok(n) if n > 0) {}
            pipe.pending.store(false, Ordering::SeqCst);
        }
    }

    #[cfg(unix)]
    fn tty_readable(&self) -> bool {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let stdin = io::stdin();
        let stdin_fd = stdin.as_fd();
        let mut fds = [PollFd::new(&stdin_fd, PollFlags::IN)];
        let zero = Timespec { tv_sec: 0, tv_nsec: 0 };
        matches!(poll(&mut fds, Some(&zero)), Ok(n) if n > 0 && fds[0].revents().contains(PollFlags::IN))
    }

    pub fn poll_input(&self, coalesce: bool) -> io::Result<bool> {
        #[cfg(unix)]
        if self.wake.inner.is_some() {
            let had_winch = self.winch.swap(false, Ordering::AcqRel);
            if had_winch || self.tty_readable() {
                let ready = event::poll(READY_POLL)?;
                if ready || had_winch {
                    self.check_input.set(true);
                }
                return Ok(ready);
            }
            if !coalesce {
                return Ok(false);
            }
            let ready = event::poll(TAIL_POLL)?;
            self.check_input.set(ready);
            return Ok(ready);
        }
        #[cfg(not(unix))]
        let _ = coalesce;
        event::poll(Duration::ZERO)
    }

    pub fn wait(&self, timeout: Option<Duration>, output: &Output) -> io::Result<Wait> {
        #[cfg(unix)]
        if let Some(pipe) = &self.wake.inner {
            let had_winch = self.winch.swap(false, Ordering::AcqRel);
            if had_winch {
                if event::poll(READY_POLL)? {
                    self.check_input.set(true);
                    return Ok(Wait::Input);
                }
                self.check_input.set(true);
            } else if self.check_input.get() {
                let poll_timeout = if self.tty_readable() {
                    READY_POLL
                } else {
                    Duration::ZERO
                };
                if event::poll(poll_timeout)? {
                    self.check_input.set(true);
                    return Ok(Wait::Input);
                }
                self.check_input.set(false);
            }
            let out_fd = output.pending_fd();
            use rustix::event::{PollFd, PollFlags, Timespec, poll};
            let stdin = io::stdin();
            let stdin_fd = stdin.as_fd();
            let out_target = out_fd.unwrap_or(stdin_fd);
            let mut fds = [
                PollFd::new(&stdin_fd, PollFlags::IN),
                PollFd::new(&pipe.read, PollFlags::IN),
                PollFd::new(&out_target, PollFlags::OUT),
            ];
            let active = if out_fd.is_some() {
                &mut fds[..]
            } else {
                &mut fds[..2]
            };
            let ts = timeout.map(Timespec::try_from).transpose().map_err(io::Error::other)?;
            return match poll(active, ts.as_ref()) {
                Ok(0) => Ok(Wait::Wake),
                Err(rustix::io::Errno::INTR) => {
                    self.dirty.set(true);
                    if self.winch.swap(false, Ordering::AcqRel) {
                        if event::poll(READY_POLL)? {
                            self.check_input.set(true);
                            return Ok(Wait::Input);
                        }
                        self.check_input.set(true);
                    }
                    Ok(Wait::Wake)
                }
                Err(error) => Err(error.into()),
                Ok(_) => {
                    if active[1].revents().contains(PollFlags::IN) {
                        self.dirty.set(true);
                    }
                    let tty_revents = active[0].revents();
                    if tty_revents.intersects(PollFlags::HUP | PollFlags::NVAL)
                        && !tty_revents.contains(PollFlags::IN)
                    {
                        return Ok(Wait::Closed);
                    }
                    let had_winch = self.winch.swap(false, Ordering::AcqRel);
                    if tty_revents.contains(PollFlags::IN) || had_winch {
                        if event::poll(READY_POLL)? {
                            self.check_input.set(true);
                            return Ok(Wait::Input);
                        }
                        if had_winch {
                            self.check_input.set(true);
                        }
                    }
                    Ok(Wait::Wake)
                }
            };
        }
        #[cfg(not(unix))]
        let _ = output;
        let wait = timeout.unwrap_or(Duration::from_millis(20));
        if wait.is_zero() {
            return Ok(if event::poll(wait)? {
                Wait::Input
            } else {
                Wait::Wake
            });
        }
        let milliseconds = wait.as_millis().max(1) as u64;
        let rounding_slack = Duration::from_micros(20);
        Ok(if event::poll(Duration::from_millis(milliseconds) + rounding_slack)? {
            Wait::Input
        } else {
            Wait::Wake
        })
    }
}

#[cfg(unix)]
impl Drop for Waiter {
    fn drop(&mut self) {
        for id in self.signals.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

#[derive(Clone, Default)]
pub struct Batch(Rc<RefCell<Vec<u8>>>);

impl Batch {
    pub(crate) fn write_buf<T>(&mut self, reserve: usize, f: impl FnOnce(&mut Vec<u8>) -> T) -> T {
        let mut bytes = self.0.borrow_mut();
        if reserve > 0 {
            bytes.reserve(reserve);
        }
        f(&mut bytes)
    }

    pub fn sync<T>(&mut self, draw: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<T> {
        let (start, body) = self.write_buf(8, |bytes| {
            let start = bytes.len();
            bytes.extend_from_slice(b"\x1b[?2026h");
            (start, bytes.len())
        });
        let result = draw(self);
        self.write_buf(0, |bytes| {
            if bytes.len() == body {
                bytes.truncate(start);
            } else {
                bytes.extend_from_slice(b"\x1b[?2026l");
            }
        });
        result
    }
}

pub struct TermBackend<W: Write> {
    writer: W,
    cursor_hidden: Option<bool>,
    cursor_pos: Option<Position>,
    cached_size: Cell<Option<Size>>,
}

impl<W: Write> TermBackend<W> {
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            cursor_hidden: None,
            cursor_pos: None,
            cached_size: Cell::new(None),
        }
    }

    pub fn invalidate_size(&self) {
        self.cached_size.set(None);
    }

    pub fn reset_state(&mut self) {
        self.cursor_hidden = None;
        self.cursor_pos = None;
        self.cached_size.set(None);
    }
}

struct ChunkBuf<'a, W: Write> {
    buf: [u8; 8192],
    len: usize,
    writer: &'a mut W,
}

impl<'a, W: Write> ChunkBuf<'a, W> {
    fn new(writer: &'a mut W) -> Self {
        Self { buf: [0u8; 8192], len: 0, writer }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.len > 0 {
            self.writer.write_all(&self.buf[..self.len])?;
            self.len = 0;
        }
        Ok(())
    }

    fn ensure(&mut self, needed: usize) -> io::Result<()> {
        if self.len + needed > self.buf.len() {
            self.flush()?;
        }
        Ok(())
    }

    fn len(&self) -> usize {
        self.len
    }

    fn truncate(&mut self, len: usize) {
        self.len = len;
    }

    fn push(&mut self, byte: u8) -> io::Result<()> {
        if self.len == self.buf.len() {
            self.flush()?;
        }
        self.buf[self.len] = byte;
        self.len += 1;
        Ok(())
    }

    fn extend_from_slice(&mut self, slice: &[u8]) -> io::Result<()> {
        if self.len + slice.len() > self.buf.len() {
            self.flush()?;
            if slice.len() > self.buf.len() {
                return self.writer.write_all(slice);
            }
        }
        self.buf[self.len..self.len + slice.len()].copy_from_slice(slice);
        self.len += slice.len();
        Ok(())
    }
}

fn push_u8<W: Write>(buf: &mut ChunkBuf<'_, W>, n: u8) -> io::Result<()> {
    if n >= 100 {
        buf.extend_from_slice(&[b'0' + n / 100, b'0' + (n / 10) % 10, b'0' + n % 10])
    } else if n >= 10 {
        buf.extend_from_slice(&[b'0' + n / 10, b'0' + n % 10])
    } else {
        buf.push(b'0' + n)
    }
}

fn push_u32<W: Write>(buf: &mut ChunkBuf<'_, W>, mut n: u32) -> io::Result<()> {
    let mut digits = [0u8; 10];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    buf.extend_from_slice(&digits[i..])
}

fn push_move_to<W: Write>(
    buf: &mut ChunkBuf<'_, W>,
    last_row: Option<u16>,
    cursor_x: Option<u16>,
    x: u16,
    y: u16,
) -> io::Result<()> {
    if last_row == Some(y) {
        if x == 0 {
            return buf.push(b'\r');
        }
        if let Some(cx) = cursor_x
            && x > cx
        {
            let dx = x - cx;
            if dx == 1 {
                return buf.extend_from_slice(b"\x1b[C");
            }
            buf.extend_from_slice(b"\x1b[")?;
            push_u32(buf, u32::from(dx))?;
            return buf.push(b'C');
        }
    }
    if x == 0 && y == 0 {
        return buf.extend_from_slice(b"\x1b[H");
    }
    buf.extend_from_slice(b"\x1b[")?;
    push_u32(buf, u32::from(y) + 1)?;
    buf.push(b';')?;
    push_u32(buf, u32::from(x) + 1)?;
    buf.push(b'H')
}

fn push_sgr_param<W: Write>(buf: &mut ChunkBuf<'_, W>, param: &[u8], sep: &mut bool) -> io::Result<()> {
    if *sep {
        buf.push(b';')?;
    }
    *sep = true;
    buf.extend_from_slice(param)
}

fn push_color<W: Write>(
    buf: &mut ChunkBuf<'_, W>,
    color: Color,
    prefix: &[u8],
    reset: &[u8],
    sep: &mut bool,
) -> io::Result<()> {
    if *sep {
        buf.push(b';')?;
    }
    *sep = true;
    match color {
        Color::Reset => buf.extend_from_slice(reset),
        Color::Black => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;0")
        }
        Color::Red => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;1")
        }
        Color::Green => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;2")
        }
        Color::Yellow => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;3")
        }
        Color::Blue => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;4")
        }
        Color::Magenta => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;5")
        }
        Color::Cyan => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;6")
        }
        Color::Gray => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;7")
        }
        Color::DarkGray => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;8")
        }
        Color::LightRed => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;9")
        }
        Color::LightGreen => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;10")
        }
        Color::LightYellow => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;11")
        }
        Color::LightBlue => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;12")
        }
        Color::LightMagenta => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;13")
        }
        Color::LightCyan => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;14")
        }
        Color::White => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;15")
        }
        Color::Indexed(index) => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";5;")?;
            push_u8(buf, index)
        }
        Color::Rgb(r, g, b) => {
            buf.extend_from_slice(prefix)?;
            buf.extend_from_slice(b";2;")?;
            push_u8(buf, r)?;
            buf.push(b';')?;
            push_u8(buf, g)?;
            buf.push(b';')?;
            push_u8(buf, b)
        }
    }
}

fn push_modifier_diff<W: Write>(
    buf: &mut ChunkBuf<'_, W>,
    from: Modifier,
    to: Modifier,
    sep: &mut bool,
) -> io::Result<()> {
    let removed = from - to;
    if removed.contains(Modifier::REVERSED) {
        push_sgr_param(buf, b"27", sep)?;
    }
    let reset_intensity = removed.contains(Modifier::BOLD) || removed.contains(Modifier::DIM);
    if reset_intensity {
        push_sgr_param(buf, b"22", sep)?;
        if to.contains(Modifier::DIM) {
            push_sgr_param(buf, b"2", sep)?;
        }
        if to.contains(Modifier::BOLD) {
            push_sgr_param(buf, b"1", sep)?;
        }
    }
    if removed.contains(Modifier::ITALIC) {
        push_sgr_param(buf, b"23", sep)?;
    }
    if removed.contains(Modifier::UNDERLINED) {
        push_sgr_param(buf, b"24", sep)?;
    }
    if removed.contains(Modifier::CROSSED_OUT) {
        push_sgr_param(buf, b"29", sep)?;
    }
    if removed.contains(Modifier::HIDDEN) {
        push_sgr_param(buf, b"28", sep)?;
    }
    if removed.contains(Modifier::SLOW_BLINK) || removed.contains(Modifier::RAPID_BLINK) {
        push_sgr_param(buf, b"25", sep)?;
    }
    let added = to - from;
    if added.contains(Modifier::REVERSED) {
        push_sgr_param(buf, b"7", sep)?;
    }
    if added.contains(Modifier::BOLD) && !reset_intensity {
        push_sgr_param(buf, b"1", sep)?;
    }
    if added.contains(Modifier::ITALIC) {
        push_sgr_param(buf, b"3", sep)?;
    }
    if added.contains(Modifier::UNDERLINED) {
        push_sgr_param(buf, b"4", sep)?;
    }
    if added.contains(Modifier::DIM) && !reset_intensity {
        push_sgr_param(buf, b"2", sep)?;
    }
    if added.contains(Modifier::CROSSED_OUT) {
        push_sgr_param(buf, b"9", sep)?;
    }
    if added.contains(Modifier::HIDDEN) {
        push_sgr_param(buf, b"8", sep)?;
    }
    if added.contains(Modifier::SLOW_BLINK) {
        push_sgr_param(buf, b"5", sep)?;
    }
    if added.contains(Modifier::RAPID_BLINK) {
        push_sgr_param(buf, b"6", sep)?;
    }
    Ok(())
}

impl<W: Write> Backend for TermBackend<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a BufferCell)>,
    {
        let mut buf = ChunkBuf::new(&mut self.writer);
        let mut fg = Color::Reset;
        let mut bg = Color::Reset;
        let mut underline_color = Color::Reset;
        let mut modifier = Modifier::empty();
        let mut last_row: Option<u16> = None;
        let mut cursor_x: Option<u16> = None;
        let mut drew = false;
        for (x, y, cell) in content {
            drew = true;
            if !(last_row == Some(y) && cursor_x == Some(x)) {
                push_move_to(&mut buf, last_row, cursor_x, x, y)?;
            }
            let sym = cell.symbol();
            let solid_block = sym == "▀"
                && cell.fg == cell.bg
                && cell.bg != Color::Reset
                && cell.modifier.is_empty()
                && cell.underline_color == Color::Reset;
            let skip_fg = solid_block
                || (sym == " "
                    && !cell
                        .modifier
                        .intersects(Modifier::UNDERLINED | Modifier::CROSSED_OUT | Modifier::REVERSED)
                    && cell.underline_color == Color::Reset);
            let mod_changed = cell.modifier != modifier;
            let fg_changed = !skip_fg && cell.fg != fg;
            let bg_changed = cell.bg != bg;
            let ul_changed = cell.underline_color != underline_color;
            if mod_changed || fg_changed || bg_changed || ul_changed {
                buf.ensure(128)?;
                let sgr_start = buf.len();
                buf.extend_from_slice(b"\x1b[")?;
                let mut sep = false;
                if mod_changed {
                    push_modifier_diff(&mut buf, modifier, cell.modifier, &mut sep)?;
                    modifier = cell.modifier;
                }
                if fg_changed {
                    push_color(&mut buf, cell.fg, b"38", b"39", &mut sep)?;
                    fg = cell.fg;
                }
                if bg_changed {
                    push_color(&mut buf, cell.bg, b"48", b"49", &mut sep)?;
                    bg = cell.bg;
                }
                if ul_changed {
                    push_color(&mut buf, cell.underline_color, b"58", b"59", &mut sep)?;
                    underline_color = cell.underline_color;
                }
                if sep {
                    buf.push(b'm')?;
                } else {
                    buf.truncate(sgr_start);
                }
            }
            if solid_block {
                buf.push(b' ')?;
                last_row = Some(y);
                cursor_x = x.checked_add(1);
            } else {
                buf.extend_from_slice(sym.as_bytes())?;
                if sym.contains('\x1b') {
                    last_row = None;
                    cursor_x = None;
                } else {
                    last_row = Some(y);
                    let single_cell = (sym.len() == 1 && !sym.as_bytes()[0].is_ascii_control())
                        || sym == "▀"
                        || sym == "▄"
                        || (sym.chars().count() == 1
                            && !sym.chars().next().is_some_and(char::is_control)
                            && sym.cell_width() == 1);
                    cursor_x = single_cell.then(|| x.checked_add(1)).flatten();
                }
            }
        }
        if !drew {
            return Ok(());
        }
        if underline_color != Color::Reset {
            buf.extend_from_slice(b"\x1b[59;0m")?;
        } else {
            buf.extend_from_slice(b"\x1b[0m")?;
        }
        buf.flush()?;
        self.cursor_pos = None;
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        if self.cursor_hidden == Some(true) {
            return Ok(());
        }
        queue!(self.writer, cursor::Hide)?;
        self.cursor_hidden = Some(true);
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        if self.cursor_hidden == Some(false) {
            return Ok(());
        }
        queue!(self.writer, cursor::Show)?;
        self.cursor_hidden = Some(false);
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        let (x, y) = cursor::position()?;
        Ok(Position { x, y })
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let pos = position.into();
        if self.cursor_pos == Some(pos) {
            return Ok(());
        }
        queue!(self.writer, cursor::MoveTo(pos.x, pos.y))?;
        self.cursor_pos = Some(pos);
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.clear_region(ClearType::All)
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.cursor_pos = None;
        let kind = match clear_type {
            ClearType::All => terminal::ClearType::All,
            ClearType::AfterCursor => terminal::ClearType::FromCursorDown,
            ClearType::BeforeCursor => terminal::ClearType::FromCursorUp,
            ClearType::CurrentLine => terminal::ClearType::CurrentLine,
            ClearType::UntilNewLine => terminal::ClearType::UntilNewLine,
        };
        queue!(self.writer, terminal::Clear(kind))
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.cursor_pos = None;
        for _ in 0..n {
            queue!(self.writer, Print("\n"))?;
        }
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        if let Some(size) = self.cached_size.get() {
            return Ok(size);
        }
        let (width, height) = terminal::size()?;
        let size = Size::new(width, height);
        self.cached_size.set(Some(size));
        Ok(size)
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        let ws = terminal::window_size()?;
        Ok(WindowSize {
            columns_rows: Size { width: ws.columns, height: ws.rows },
            pixels: Size { width: ws.width, height: ws.height },
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

impl Write for Batch {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Output {
    batch: Batch,
    offset: usize,
    last_large: Option<Instant>,
    #[cfg(unix)]
    device: Option<std::fs::File>,
}

impl Output {
    pub fn new() -> Self {
        #[cfg(unix)]
        let device = {
            use rustix::{
                fs::{Mode, OFlags, open},
                termios::ttyname,
            };
            let flags = OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
            ttyname(io::stdout(), Vec::new())
                .and_then(|path| open(path, flags, Mode::empty()))
                .ok()
                .map(std::fs::File::from)
        };
        Self {
            batch: Batch::default(),
            offset: 0,
            last_large: None,
            #[cfg(unix)]
            device,
        }
    }

    pub fn writer(&self) -> Batch {
        self.batch.clone()
    }

    #[cfg(unix)]
    fn pending_fd(&self) -> Option<BorrowedFd<'_>> {
        (!self.batch.0.borrow().is_empty())
            .then(|| self.device.as_ref().map(AsFd::as_fd))
            .flatten()
    }

    pub fn drain(&mut self, budget: Duration) -> io::Result<bool> {
        let mut bytes = self.batch.0.borrow_mut();
        if bytes.is_empty() {
            if bytes.capacity() > IDLE_BUFFER_CAP
                && self.last_large.is_none_or(|at| at.elapsed() >= IDLE_SHRINK_AFTER)
            {
                bytes.shrink_to(IDLE_BUFFER_CAP);
                self.last_large = None;
            }
            return Ok(true);
        }
        #[cfg(unix)]
        if let Some(device) = &mut self.device {
            let deadline = Instant::now() + budget;
            while self.offset < bytes.len() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok(false);
                }
                match device.write(&bytes[self.offset..]) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(n) => self.offset += n,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        #[cfg(target_os = "macos")]
                        std::thread::sleep(Duration::from_micros(200));
                        #[cfg(not(target_os = "macos"))]
                        {
                            use rustix::event::{PollFd, PollFlags, Timespec, poll};
                            let mut fds = [PollFd::new(device, PollFlags::OUT)];
                            let timeout = Timespec::try_from(remaining).map_err(io::Error::other)?;
                            match poll(&mut fds, Some(&timeout)) {
                                Ok(0) => return Ok(false),
                                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                                Err(e) => return Err(e.into()),
                            }
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if self.offset == 0 {
            let mut out = io::stdout().lock();
            out.write_all(&bytes)?;
            out.flush()?;
        }
        let len = bytes.len();
        bytes.clear();
        self.offset = 0;
        if len > IDLE_BUFFER_CAP {
            self.last_large = Some(Instant::now());
        } else if bytes.capacity() > IDLE_BUFFER_CAP
            && self.last_large.is_none_or(|at| at.elapsed() >= IDLE_SHRINK_AFTER)
        {
            bytes.shrink_to(IDLE_BUFFER_CAP);
            self.last_large = None;
        }
        Ok(true)
    }

    pub fn abort(&mut self) {
        #[cfg(unix)]
        if self.offset > 0
            && let Some(tty) = &mut self.device
        {
            let _ = tty.write_all(b"\x18\x1b[?2026l");
        }
        let mut bytes = self.batch.0.borrow_mut();
        bytes.clear();
        if bytes.capacity() > IDLE_BUFFER_CAP {
            bytes.shrink_to(IDLE_BUFFER_CAP);
        }
        self.last_large = None;
        self.offset = 0;
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.offset > 0
            && let Some(tty) = &mut self.device
        {
            let _ = tty.write_all(b"\x18\x1b[?2026l");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_omits_empty_frames_and_closes_partial_writes() -> io::Result<()> {
        let mut batch = Batch::default();
        batch.sync(|_| Ok(()))?;
        assert!(batch.0.borrow().is_empty());

        batch.sync(|out| out.write_all(b"frame"))?;
        assert_eq!(batch.0.borrow().as_slice(), b"\x1b[?2026hframe\x1b[?2026l");

        batch.0.borrow_mut().clear();
        let err = batch.sync(|out| {
            out.write_all(b"part")?;
            Err::<(), _>(io::Error::other("stop"))
        });
        assert!(err.is_err());
        assert_eq!(batch.0.borrow().as_slice(), b"\x1b[?2026hpart\x1b[?2026l");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn wake_coalesces_notifications_until_cleared() -> io::Result<()> {
        let waiter = Waiter::new(&[])?;
        let wake = waiter.wake();
        let pipe = waiter
            .wake
            .inner
            .as_ref()
            .ok_or_else(|| io::Error::other("missing pipe"))?;
        wake.notify();
        wake.notify();
        wake.notify();
        let mut buf = [0u8; 8];
        let first = rustix::io::read(&pipe.read, &mut buf)?;
        assert_eq!(first, 1);
        assert_eq!(rustix::io::read(&pipe.read, &mut buf), Err(rustix::io::Errno::AGAIN));
        waiter.clear();
        wake.notify();
        wake.wait_for_notification(Duration::ZERO)?;
        waiter.clear();
        assert_eq!(
            wake.wait_for_notification(Duration::ZERO).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        Ok(())
    }

    #[test]
    fn term_backend_skips_empty_draws_and_deduplicates_cursor_and_sgr() -> io::Result<()> {
        let mut batch = Batch::default();
        let mut backend = TermBackend::new(batch.clone());

        batch.sync(|_| {
            backend.draw(std::iter::empty())?;
            backend.hide_cursor()?;
            Ok(())
        })?;
        assert_eq!(batch.0.borrow().as_slice(), b"\x1b[?2026h\x1b[?25l\x1b[?2026l");
        batch.0.borrow_mut().clear();

        batch.sync(|_| {
            backend.draw(std::iter::empty())?;
            backend.hide_cursor()?;
            Ok(())
        })?;
        assert!(batch.0.borrow().is_empty());

        let mut first = BufferCell::default();
        first
            .set_char('▀')
            .set_fg(Color::Rgb(1, 2, 3))
            .set_bg(Color::Rgb(4, 5, 6));
        let mut second = BufferCell::default();
        second
            .set_char('▀')
            .set_fg(Color::Rgb(7, 8, 9))
            .set_bg(Color::Rgb(4, 5, 6))
            .set_style(ratatui_core::style::Style::new().add_modifier(Modifier::BOLD));
        let mut third = BufferCell::default();
        third.set_char('x');
        third.underline_color = Color::Red;

        backend.draw([(0, 0, &first), (1, 0, &second), (5, 2, &third)].into_iter())?;
        assert_eq!(
            String::from_utf8_lossy(&batch.0.borrow()),
            "\x1b[H\x1b[38;2;1;2;3;48;2;4;5;6m▀\x1b[1;38;2;7;8;9m▀\x1b[3;6H\x1b[22;39;49;58;5;1mx\x1b[59;0m"
        );
        batch.0.borrow_mut().clear();

        backend.show_cursor()?;
        backend.set_cursor_position(Position::new(3, 4))?;
        backend.show_cursor()?;
        backend.set_cursor_position(Position::new(3, 4))?;
        assert_eq!(String::from_utf8_lossy(&batch.0.borrow()), "\x1b[?25h\x1b[5;4H");
        batch.0.borrow_mut().clear();

        backend.reset_state();
        backend.hide_cursor()?;
        assert_eq!(String::from_utf8_lossy(&batch.0.borrow()), "\x1b[?25l");
        Ok(())
    }

    #[test]
    fn term_backend_elides_solid_blocks_and_invisible_space_fg_safely() -> io::Result<()> {
        let batch = Batch::default();
        let mut backend = TermBackend::new(batch.clone());

        let mut visible = BufferCell::default();
        visible
            .set_char('A')
            .set_fg(Color::Rgb(1, 2, 3))
            .set_bg(Color::Rgb(4, 5, 6));
        let mut solid = BufferCell::default();
        solid
            .set_char('▀')
            .set_fg(Color::Rgb(9, 8, 7))
            .set_bg(Color::Rgb(9, 8, 7));
        let mut same_solid = BufferCell::default();
        same_solid
            .set_char('▀')
            .set_fg(Color::Rgb(9, 8, 7))
            .set_bg(Color::Rgb(9, 8, 7));
        let mut blank = BufferCell::default();
        blank
            .set_char(' ')
            .set_fg(Color::Rgb(99, 98, 97))
            .set_bg(Color::Rgb(9, 8, 7));
        let mut after_same_fg = BufferCell::default();
        after_same_fg
            .set_char('B')
            .set_fg(Color::Rgb(1, 2, 3))
            .set_bg(Color::Rgb(9, 8, 7));
        let mut after_new_fg = BufferCell::default();
        after_new_fg
            .set_char('C')
            .set_fg(Color::Rgb(99, 98, 97))
            .set_bg(Color::Rgb(9, 8, 7));

        backend.draw(
            [
                (0, 0, &visible),
                (1, 0, &solid),
                (2, 0, &same_solid),
                (3, 0, &blank),
                (4, 0, &after_same_fg),
                (5, 0, &after_new_fg),
            ]
            .into_iter(),
        )?;
        assert_eq!(
            String::from_utf8_lossy(&batch.0.borrow()),
            "\x1b[H\x1b[38;2;1;2;3;48;2;4;5;6mA\x1b[48;2;9;8;7m   B\x1b[38;2;99;98;97mC\x1b[0m"
        );
        batch.0.borrow_mut().clear();

        let mut reset_block = BufferCell::default();
        reset_block.set_char('▀');
        let mut underlined_space = BufferCell::default();
        underlined_space
            .set_char(' ')
            .set_fg(Color::Rgb(10, 20, 30))
            .set_style(ratatui_core::style::Style::new().add_modifier(Modifier::UNDERLINED));
        let mut reversed_space = BufferCell::default();
        reversed_space
            .set_char(' ')
            .set_fg(Color::Rgb(40, 50, 60))
            .set_style(ratatui_core::style::Style::new().add_modifier(Modifier::REVERSED));
        let mut crossed_space = BufferCell::default();
        crossed_space
            .set_char(' ')
            .set_fg(Color::Rgb(70, 80, 90))
            .set_style(ratatui_core::style::Style::new().add_modifier(Modifier::CROSSED_OUT));
        let mut ul_color_space = BufferCell::default();
        ul_color_space.set_char(' ').set_fg(Color::Rgb(11, 22, 33));
        ul_color_space.underline_color = Color::Blue;

        backend.draw(
            [
                (0, 0, &reset_block),
                (1, 0, &underlined_space),
                (2, 0, &reversed_space),
                (3, 0, &crossed_space),
                (4, 0, &ul_color_space),
            ]
            .into_iter(),
        )?;
        assert_eq!(
            String::from_utf8_lossy(&batch.0.borrow()),
            "\x1b[H▀\x1b[4;38;2;10;20;30m \x1b[24;7;38;2;40;50;60m \x1b[27;9;38;2;70;80;90m \x1b[29;38;2;11;22;33;58;5;4m \x1b[59;0m"
        );
        Ok(())
    }

    #[test]
    fn term_backend_emits_apc_graphics_cells_without_elision_or_corruption() -> io::Result<()> {
        let batch = Batch::default();
        let mut backend = TermBackend::new(batch.clone());

        let apc = "\x1b_Ga=d,d=I,i=7,q=2\x1b\\";
        let mut apc_only = BufferCell::default();
        apc_only.set_symbol(apc);
        backend.draw(std::iter::once((0, 0, &apc_only)))?;
        assert_eq!(String::from_utf8_lossy(&batch.0.borrow()), format!("\x1b[H{apc}\x1b[0m"));
        batch.0.borrow_mut().clear();

        let mut apc_prefixed_solid = BufferCell::default();
        apc_prefixed_solid
            .set_symbol(&format!("{apc}▀"))
            .set_fg(Color::Rgb(9, 8, 7))
            .set_bg(Color::Rgb(9, 8, 7));
        backend.draw(std::iter::once((2, 1, &apc_prefixed_solid)))?;
        assert_eq!(
            String::from_utf8_lossy(&batch.0.borrow()),
            format!("\x1b[2;3H\x1b[38;2;9;8;7;48;2;9;8;7m{apc}▀\x1b[0m")
        );
        Ok(())
    }

    #[test]
    fn term_backend_uses_relative_cursor_moves_safely() -> io::Result<()> {
        let batch = Batch::default();
        let mut backend = TermBackend::new(batch.clone());

        let mut a = BufferCell::default();
        a.set_char('A');
        let mut b = BufferCell::default();
        b.set_char('B');
        let mut c = BufferCell::default();
        c.set_char('C');
        let mut d = BufferCell::default();
        d.set_char('D');
        let mut wide = BufferCell::default();
        wide.set_char('中');
        let mut e = BufferCell::default();
        e.set_char('E');

        backend.draw(
            [
                (0, 0, &a),
                (3, 0, &b),
                (5, 0, &c),
                (0, 0, &d),
                (0, 1, &wide),
                (4, 1, &e),
            ]
            .into_iter(),
        )?;
        assert_eq!(
            String::from_utf8_lossy(&batch.0.borrow()),
            "\x1b[HA\x1b[2CB\x1b[CC\rD\x1b[2;1H中\x1b[2;5HE\x1b[0m"
        );
        Ok(())
    }
}
