use std::cell::RefCell;
use std::collections::VecDeque;
use std::env;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::ZlibEncoder};
use ratatui_core::{buffer::Buffer, layout::Rect, style::Color};
use tempfile::TempPath;

use crate::output::Batch;

pub(crate) trait ByteSink {
    fn write_buf<T>(&mut self, reserve: usize, f: impl FnOnce(&mut Vec<u8>) -> T) -> T;
}

impl ByteSink for Batch {
    fn write_buf<T>(&mut self, reserve: usize, f: impl FnOnce(&mut Vec<u8>) -> T) -> T {
        Batch::write_buf(self, reserve, f)
    }
}

impl ByteSink for Vec<u8> {
    fn write_buf<T>(&mut self, reserve: usize, f: impl FnOnce(&mut Vec<u8>) -> T) -> T {
        if reserve > 0 {
            self.reserve(reserve);
        }
        f(self)
    }
}

pub fn supports_kitty() -> bool {
    let term = env::var("TERM").unwrap_or_default();
    if term == "dumb"
        || term.starts_with("screen")
        || term.starts_with("tmux")
        || env::var_os("TMUX").is_some()
        || env::var_os("STY").is_some()
    {
        return false;
    }
    ghostty()
        || term == "xterm-kitty"
        || env::var("TERM_PROGRAM").as_deref() == Ok("kitty")
        || env::var_os("KITTY_WINDOW_ID").is_some()
}

fn cell_pixels_from_window(width: u16, height: u16, columns: u16, rows: u16) -> (u32, u32) {
    if width == 0 || height == 0 || columns == 0 || rows == 0 {
        return (8, 16);
    }
    (
        (u32::from(width) / u32::from(columns)).max(1),
        (u32::from(height) / u32::from(rows)).max(1),
    )
}

pub fn cell_pixels() -> (u32, u32) {
    crossterm::terminal::window_size()
        .map(|size| cell_pixels_from_window(size.width, size.height, size.columns, size.rows))
        .unwrap_or((8, 16))
}

fn ghostty() -> bool {
    env::var("TERM").as_deref() == Ok("xterm-ghostty")
        || env::var("TERM_PROGRAM").as_deref() == Ok("ghostty")
        || env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
}

fn local() -> bool {
    env::var_os("SSH_CONNECTION").is_none() && env::var_os("SSH_TTY").is_none()
}

fn local_file_graphics() -> bool {
    local()
        && (ghostty()
            || env::var_os("KITTY_PID").is_some()
            || env::var("TERM").as_deref() == Ok("xterm-kitty")
            || env::var("TERM_PROGRAM").as_deref() == Ok("kitty")
            || env::var_os("KITTY_WINDOW_ID").is_some())
}

pub fn video_limits(kitty: bool) -> ([u32; 2], u64) {
    if !kitty {
        ([480, 270], 20)
    } else if local_file_graphics() {
        ([1280, 720], 30)
    } else {
        ([768, 432], 24)
    }
}

struct BlocksFrameCache {
    key: (u64, Rect, Rect),
    cells: Vec<(Color, Color)>,
}

pub struct Graphics {
    kitty: bool,
    id: u32,
    stored: Option<(u64, u32, u32)>,
    visible: Option<Rect>,
    local: bool,
    stalled: Option<(Instant, Instant)>,
    file_backoff_until: Option<Instant>,
    blocks_cache: Option<BlocksFrameCache>,
}

impl Graphics {
    pub fn new(kitty: bool) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0x0100_0000);
        Self {
            kitty,
            id: NEXT.fetch_add(2, Ordering::Relaxed),
            stored: None,
            visible: None,
            local: local_file_graphics(),
            stalled: None,
            file_backoff_until: None,
            blocks_cache: None,
        }
    }

    #[cfg(test)]
    pub fn draw(&self, area: Rect, buffer: &mut Buffer, width: u32, height: u32, rgb: &[u8]) {
        if area.is_empty() || !valid(width, height, rgb) {
            return;
        }
        let visible = area.intersection(buffer.area);
        if visible.is_empty() {
            return;
        }
        if self.kitty {
            clear_kitty_cells(visible, buffer);
            return;
        }
        BLOCKS_TMP.with_borrow_mut(|cells| {
            compute_blocks_cells(area, visible, width, height, rgb, cells);
            write_blocks_cells(visible, buffer, cells);
        });
    }

    pub fn draw_cached(
        &mut self,
        area: Rect,
        buffer: &mut Buffer,
        serial: u64,
        width: u32,
        height: u32,
        rgb: &[u8],
    ) {
        if area.is_empty() || !valid(width, height, rgb) {
            return;
        }
        let visible = area.intersection(buffer.area);
        if visible.is_empty() {
            return;
        }
        if self.kitty {
            clear_kitty_cells(visible, buffer);
            return;
        }
        let key = (serial, area, visible);
        let cache = self.blocks_cache.get_or_insert_with(|| BlocksFrameCache {
            key: (u64::MAX, Rect::default(), Rect::default()),
            cells: Vec::new(),
        });
        if cache.key != key {
            compute_blocks_cells(area, visible, width, height, rgb, &mut cache.cells);
            cache.key = key;
        }
        write_blocks_cells(visible, buffer, &cache.cells);
    }

    pub fn invalidate_placement(&mut self) {
        self.visible = None;
    }

    pub fn retry_deadline(&self) -> Option<Instant> {
        self.stalled.map(|(_, next_retry)| next_retry)
    }

    pub fn present(
        &mut self,
        writer: &mut impl ByteSink,
        area: Rect,
        serial: u64,
        width: u32,
        height: u32,
        rgb: &[u8],
    ) -> io::Result<()> {
        if !self.kitty {
            return Ok(());
        }
        if area.is_empty() || !valid(width, height, rgb) {
            return self.clear(writer);
        }
        let frame = (serial, width, height);
        if self.stored == Some(frame) && self.visible == Some(area) {
            return Ok(());
        }
        if self.stored == Some(frame) {
            let id = self.id;
            writer.write_buf(112, |buf| {
                let _ = write!(
                    buf,
                    "\x1b7\x1b[{};{}H\x1b_Ga=p,i={},p=1,C=1,q=2,z=-1073741825,c={},r={};\x1b\\\x1b8",
                    u32::from(area.y) + 1,
                    u32::from(area.x) + 1,
                    id,
                    area.width,
                    area.height,
                );
            });
            self.visible = Some(area);
            return Ok(());
        }
        let mut use_file =
            self.local && (self.stored.is_some() || UPLOADS.with_borrow_mut(Uploads::confirmed));
        if use_file && UPLOADS.with_borrow_mut(Uploads::full) {
            let now = Instant::now();
            if self.file_backoff_until.is_some_and(|until| now < until) {
                self.stalled = None;
                use_file = false;
            } else {
                let (since, next_retry) =
                    self.stalled.get_or_insert((now, now + Duration::from_millis(50)));
                let deadline = *since + Duration::from_millis(300);
                if now < deadline {
                    *next_retry = (now + Duration::from_millis(50)).min(deadline);
                    return Ok(());
                }
                self.stalled = None;
                use_file = false;
                if UPLOADS.with_borrow(|uploads| uploads.confirmed) {
                    self.file_backoff_until = Some(now + Duration::from_secs(1));
                } else {
                    self.local = false;
                    UPLOADS.with_borrow_mut(|uploads| uploads.queue.clear());
                }
            }
        } else {
            self.stalled = None;
            self.file_backoff_until = None;
        }
        let path = if use_file {
            match UPLOADS.with_borrow_mut(|queue| queue.enqueue(rgb)) {
                Ok(path) => Some(path),
                Err(_) => {
                    self.local = false;
                    None
                }
            }
        } else {
            None
        };
        let previous = self.stored.map(|_| self.id);
        let id = if previous.is_some() { self.id ^ 1 } else { self.id };
        let mut compressed = false;
        let payload_len = if path.is_some() {
            0
        } else if !self.local {
            ZLIB_BUF.with_borrow_mut(|zlib| {
                zlib.clear();
                let mut encoder = ZlibEncoder::new(&mut *zlib, Compression::fast());
                if encoder.write_all(rgb).is_ok() && encoder.finish().is_ok() && zlib.len() < rgb.len() {
                    compressed = true;
                    zlib.len()
                } else {
                    rgb.len()
                }
            })
        } else {
            rgb.len()
        };
        let reserve = if let Some(path) = &path {
            160 + path.len()
        } else {
            let chunks = payload_len.div_ceil(3072);
            payload_len.div_ceil(3) * 4 + chunks * 14 + 196
        };
        writer.write_buf(reserve, |buf| -> io::Result<()> {
            write!(
                buf,
                "\x1b7\x1b[{};{}H\x1b_Ga=T,i={},p=1,C=1,q=2,z=-1073741825,f=24,s={width},v={height},c={},r={}",
                u32::from(area.y) + 1,
                u32::from(area.x) + 1,
                id,
                area.width,
                area.height,
            )?;
            if let Some(path) = &path {
                write!(buf, ",t=t;{path}\x1b\\")?;
            } else if compressed {
                ZLIB_BUF.with_borrow(|zlib| transmit_into(buf, zlib, true))?;
            } else {
                transmit_into(buf, rgb, false)?;
            }
            if let Some(prev) = previous {
                write!(buf, "\x1b_Ga=d,d=I,i={prev},q=2;\x1b\\")?;
            }
            buf.extend_from_slice(b"\x1b8");
            Ok(())
        })?;
        self.id = id;
        self.stored = Some(frame);
        self.visible = Some(area);
        Ok(())
    }

    pub fn clear(&mut self, writer: &mut impl ByteSink) -> io::Result<()> {
        self.stalled = None;
        self.blocks_cache = None;
        if self.stored.is_some() {
            let id = self.id;
            writer.write_buf(40, |buf| {
                let _ = write!(buf, "\x1b_Ga=d,d=I,i={id},q=2;\x1b\\");
            });
            self.stored = None;
            self.visible = None;
        }
        Ok(())
    }
}

fn clear_kitty_cells(visible: Rect, buffer: &mut Buffer) {
    for y in visible.top()..visible.bottom() {
        for x in visible.left()..visible.right() {
            buffer[(x, y)].reset();
        }
    }
}

fn compute_blocks_cells(
    area: Rect,
    visible: Rect,
    width: u32,
    height: u32,
    rgb: &[u8],
    out: &mut Vec<(Color, Color)>,
) {
    out.clear();
    out.reserve(usize::from(visible.width) * usize::from(visible.height));
    let src_w = width as usize;
    let src_h = height as usize;
    let dst_w = usize::from(area.width);
    let dst_h = usize::from(area.height) * 2;
    let stride = src_w * 3;
    X_SPANS.with_borrow_mut(|spans| {
        spans.clear();
        for x in visible.left()..visible.right() {
            let dx = usize::from(x - area.x);
            let x0 = dx * src_w / dst_w;
            let x1 = ((dx + 1) * src_w / dst_w).max(x0 + 1).min(src_w);
            spans.push((x0, x1));
        }
        for y in visible.top()..visible.bottom() {
            let top_row = 2 * usize::from(y - area.y);
            let top_y0 = top_row * src_h / dst_h;
            let top_y1 = ((top_row + 1) * src_h / dst_h).max(top_y0 + 1).min(src_h);
            let bot_row = top_row + 1;
            let bot_y0 = bot_row * src_h / dst_h;
            let bot_y1 = ((bot_row + 1) * src_h / dst_h).max(bot_y0 + 1).min(src_h);
            for &(x0, x1) in spans.iter() {
                let fg = box_average(rgb, stride, x0, x1, top_y0, top_y1);
                let bg = box_average(rgb, stride, x0, x1, bot_y0, bot_y1);
                out.push((fg, bg));
            }
        }
    });
}

fn write_blocks_cells(visible: Rect, buffer: &mut Buffer, cells: &[(Color, Color)]) {
    let mut iter = cells.iter().copied();
    for y in visible.top()..visible.bottom() {
        for x in visible.left()..visible.right() {
            if let Some((fg, bg)) = iter.next() {
                let cell = &mut buffer[(x, y)];
                cell.reset();
                cell.set_char('▀').set_fg(fg).set_bg(bg);
            }
        }
    }
}

thread_local! {
    static X_SPANS: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    #[cfg(test)]
    static BLOCKS_TMP: RefCell<Vec<(Color, Color)>> = const { RefCell::new(Vec::new()) };
    static ZLIB_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static UPLOADS: RefCell<Uploads> = const {
        RefCell::new(Uploads { queue: VecDeque::new(), confirmed: false })
    };
}

fn box_average(rgb: &[u8], stride: usize, x0: usize, x1: usize, y0: usize, y1: usize) -> Color {
    let mut r = 0u64;
    let mut g = 0u64;
    let mut b = 0u64;
    for sy in y0..y1 {
        let row = &rgb[sy * stride + x0 * 3..sy * stride + x1 * 3];
        for &[pr, pg, pb] in row.as_chunks::<3>().0 {
            r += u64::from(pr);
            g += u64::from(pg);
            b += u64::from(pb);
        }
    }
    let count = ((x1 - x0) * (y1 - y0)) as u64;
    let half = count / 2;
    Color::Rgb(
        ((r + half) / count) as u8,
        ((g + half) / count) as u8,
        ((b + half) / count) as u8,
    )
}

struct Uploads {
    queue: VecDeque<TempPath>,
    confirmed: bool,
}

impl Uploads {
    fn reap(&mut self) {
        let before = self.queue.len();
        self.queue.retain(|path| path.exists());
        if self.queue.len() < before {
            self.confirmed = true;
        }
    }

    fn confirmed(&mut self) -> bool {
        self.reap();
        self.confirmed
    }

    fn full(&mut self) -> bool {
        self.reap();
        self.queue.len() >= 3
    }

    fn enqueue(&mut self, rgb: &[u8]) -> io::Result<String> {
        let mut file = create_temp_file()?;
        file.write_all(rgb)?;
        let path = STANDARD.encode(file.path().as_os_str().as_encoded_bytes());
        self.queue.push_back(file.into_temp_path());
        Ok(path)
    }
}

fn create_temp_file() -> io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("tty-graphics-protocol-");
    #[cfg(target_os = "linux")]
    if let Ok(file) = builder.tempfile_in("/dev/shm") {
        return Ok(file);
    }
    builder.tempfile_in(env::temp_dir())
}

impl Drop for Uploads {
    fn drop(&mut self) {
        for millis in [1, 2, 4, 8, 16, 32] {
            if self.queue.back().is_none_or(|path| !path.exists()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(millis));
        }
    }
}

fn valid(width: u32, height: u32, rgb: &[u8]) -> bool {
    (1..=4096).contains(&width)
        && (1..=4096).contains(&height)
        && rgb.len() == (width * height * 3) as usize
}

fn transmit_into(buf: &mut Vec<u8>, payload: &[u8], compressed: bool) -> io::Result<()> {
    let chunks = payload.chunks(3072);
    let count = chunks.len();
    for (i, data) in chunks.enumerate() {
        if i > 0 {
            buf.extend_from_slice(b"\x1b_G");
        } else if compressed {
            buf.extend_from_slice(b",t=d,o=z,");
        } else {
            buf.extend_from_slice(b",t=d,");
        }
        buf.extend_from_slice(if i + 1 == count { b"m=0;" } else { b"m=1;" });
        let start = buf.len();
        let encoded_len = data.len().div_ceil(3) * 4;
        buf.resize(start + encoded_len, 0);
        let len = STANDARD
            .encode_slice(data, &mut buf[start..start + encoded_len])
            .map_err(io::Error::other)?;
        buf.truncate(start + len);
        buf.extend_from_slice(b"\x1b\\");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset_uploads() {
        UPLOADS.with_borrow_mut(|uploads| {
            uploads.queue.clear();
            uploads.confirmed = false;
        });
    }

    #[test]
    fn a_moved_or_restored_frame_reappears_without_resending_steady_frames() -> io::Result<()> {
        let mut graphics = Graphics::new(true);
        graphics.local = false;
        let mut output = Vec::new();
        let area = Rect::new(3, 4, 20, 6);
        let pixels = [1, 2, 3].repeat(1025);
        graphics.present(&mut output, area, 1, 41, 25, &pixels)?;
        let commands = String::from_utf8(output).map_err(io::Error::other)?;
        assert!(commands.contains("\x1b[5;4H"));
        assert!(commands.contains(",t=d,o=z,m=0;"));

        let mut output = Vec::new();
        graphics.present(&mut output, area, 1, 41, 25, &pixels)?;
        assert!(output.is_empty());

        let previous = graphics.id;
        let moved = Rect { x: 1, ..area };
        graphics.present(&mut output, moved, 1, 41, 25, &pixels)?;
        assert_eq!(graphics.id, previous);
        assert_eq!(
            output,
            format!(
                "\x1b7\x1b[5;2H\x1b_Ga=p,i={previous},p=1,C=1,q=2,z=-1073741825,c=20,r=6;\x1b\\\x1b8"
            )
            .as_bytes()
        );

        output.clear();
        graphics.invalidate_placement();
        graphics.present(&mut output, moved, 1, 41, 25, &pixels)?;
        assert_eq!(graphics.id, previous);
        assert_eq!(
            output,
            format!(
                "\x1b7\x1b[5;2H\x1b_Ga=p,i={previous},p=1,C=1,q=2,z=-1073741825,c=20,r=6;\x1b\\\x1b8"
            )
            .as_bytes()
        );

        output.clear();
        graphics.present(&mut output, moved, 2, 41, 25, &pixels)?;
        assert!(output.starts_with(b"\x1b7\x1b[5;2H"));
        assert_ne!(graphics.id, previous);
        assert!(
            output.ends_with(format!("\x1b\\\x1b_Ga=d,d=I,i={previous},q=2;\x1b\\\x1b8").as_bytes())
        );

        output.clear();
        graphics.clear(&mut output)?;
        assert_eq!(output, format!("\x1b_Ga=d,d=I,i={},q=2;\x1b\\", graphics.id).as_bytes());
        output.clear();
        graphics.present(&mut output, moved, 2, 41, 25, &pixels)?;
        assert!(!output.is_empty());
        Ok(())
    }

    #[test]
    fn full_upload_queue_keeps_the_previous_image_until_the_reader_catches_up() -> io::Result<()> {
        reset_uploads();
        let mut graphics = Graphics::new(true);
        graphics.local = true;
        let mut output = Vec::new();
        let area = Rect::new(1, 1, 4, 4);
        graphics.present(&mut output, area, 1, 1, 1, &[0; 3])?;
        let stored = graphics.stored;
        for _ in 0..3 {
            let file = tempfile::NamedTempFile::new()?.into_temp_path();
            UPLOADS.with_borrow_mut(|uploads| uploads.queue.push_back(file));
        }
        output.clear();
        graphics.present(&mut output, area, 2, 1, 1, &[0; 3])?;
        reset_uploads();
        assert!(output.is_empty());
        assert_eq!(graphics.stored, stored);
        graphics.local = false;
        graphics.present(&mut output, area, 3, 1, 1, &[0; 3])?;
        assert_eq!(graphics.stored, Some((3, 1, 1)));
        assert_eq!(graphics.visible, Some(area));
        Ok(())
    }

    #[test]
    fn clearing_a_stalled_frame_cancels_its_retry() -> io::Result<()> {
        reset_uploads();
        let mut graphics = Graphics::new(true);
        graphics.local = true;
        let mut output = Vec::new();
        let area = Rect::new(1, 1, 4, 4);
        graphics.present(&mut output, area, 1, 1, 1, &[0; 3])?;
        for _ in 0..3 {
            let file = tempfile::NamedTempFile::new()?.into_temp_path();
            UPLOADS.with_borrow_mut(|uploads| uploads.queue.push_back(file));
        }
        graphics.present(&mut output, area, 2, 1, 1, &[0; 3])?;
        reset_uploads();
        assert!(graphics.retry_deadline().is_some());
        graphics.clear(&mut output)?;
        assert!(graphics.retry_deadline().is_none());
        Ok(())
    }

    #[test]
    fn long_reader_stall_only_falls_back_until_an_upload_slot_is_free() -> io::Result<()> {
        reset_uploads();
        let mut graphics = Graphics::new(true);
        graphics.local = true;
        let mut output = Vec::new();
        let area = Rect::new(1, 1, 4, 4);
        graphics.present(&mut output, area, 1, 1, 1, &[0; 3])?;
        for _ in 0..3 {
            let file = tempfile::NamedTempFile::new()?.into_temp_path();
            UPLOADS.with_borrow_mut(|uploads| uploads.queue.push_back(file));
        }
        UPLOADS.with_borrow_mut(|uploads| uploads.confirmed = true);
        let past = Instant::now() - Duration::from_secs(1);
        graphics.stalled = Some((past, past));
        output.clear();
        graphics.present(&mut output, area, 2, 1, 1, &[0; 3])?;
        assert!(output.windows(4).any(|w| w == b"m=0;"));
        assert!(graphics.retry_deadline().is_none());
        assert!(graphics.local);
        UPLOADS.with_borrow(|uploads| std::fs::remove_file(&uploads.queue[1]))?;
        output.clear();
        graphics.present(&mut output, area, 3, 1, 1, &[0; 3])?;
        let confirmed = UPLOADS.with_borrow(|uploads| uploads.confirmed);
        reset_uploads();
        assert!(output.windows(4).any(|w| w == b"t=t;"));
        assert!(graphics.stalled.is_none());
        assert!(confirmed);
        Ok(())
    }

    #[test]
    fn stall_retry_deadline_advances_and_unconfirmed_fallback_disables_local_files() -> io::Result<()> {
        reset_uploads();
        let mut graphics = Graphics::new(true);
        graphics.local = true;
        let mut output = Vec::new();
        let area = Rect::new(1, 1, 4, 4);
        graphics.present(&mut output, area, 1, 1, 1, &[0; 3])?;
        let mut paths = Vec::new();
        for _ in 0..3 {
            let file = tempfile::NamedTempFile::new()?.into_temp_path();
            paths.push(file.to_path_buf());
            UPLOADS.with_borrow_mut(|uploads| uploads.queue.push_back(file));
        }
        output.clear();
        let before = Instant::now();
        graphics.present(&mut output, area, 2, 1, 1, &[0; 3])?;
        assert!(output.is_empty());
        let first_deadline = graphics
            .retry_deadline()
            .ok_or_else(|| io::Error::other("missing deadline"))?;
        assert!(first_deadline > before);

        let earlier = Instant::now() - Duration::from_millis(80);
        graphics.stalled = Some((earlier, earlier + Duration::from_millis(50)));
        let now_before = Instant::now();
        graphics.present(&mut output, area, 2, 1, 1, &[0; 3])?;
        assert!(output.is_empty());
        let second_deadline = graphics
            .retry_deadline()
            .ok_or_else(|| io::Error::other("missing deadline"))?;
        assert!(second_deadline > now_before);
        assert!(second_deadline <= earlier + Duration::from_millis(300));

        let expired = Instant::now() - Duration::from_millis(350);
        graphics.stalled = Some((expired, expired + Duration::from_millis(50)));
        graphics.present(&mut output, area, 2, 1, 1, &[0; 3])?;
        assert!(graphics.retry_deadline().is_none());
        assert!(!graphics.local);
        assert!(output.windows(4).any(|w| w == b"m=0;"));
        for path in &paths {
            assert!(!path.exists(), "temp file was not unlinked: {}", path.display());
        }
        reset_uploads();
        Ok(())
    }

    #[test]
    fn blocks_draw_cached_reuses_cells_for_matching_serial_and_area() {
        let mut graphics = Graphics::new(false);
        let area = Rect::new(0, 0, 2, 1);
        let mut buf1 = Buffer::empty(area);
        let red = [200, 10, 20].repeat(4);
        graphics.draw_cached(area, &mut buf1, 7, 2, 2, &red);
        assert_eq!(buf1[(0, 0)].fg, Color::Rgb(200, 10, 20));
        assert_eq!(buf1[(1, 0)].bg, Color::Rgb(200, 10, 20));

        let mut buf2 = Buffer::empty(area);
        let blue = [10, 20, 200].repeat(4);
        graphics.draw_cached(area, &mut buf2, 7, 2, 2, &blue);
        assert_eq!(buf2[(0, 0)].fg, Color::Rgb(200, 10, 20));
        assert_eq!(buf2[(1, 0)].bg, Color::Rgb(200, 10, 20));

        let mut buf3 = Buffer::empty(area);
        graphics.draw_cached(area, &mut buf3, 8, 2, 2, &blue);
        assert_eq!(buf3[(0, 0)].fg, Color::Rgb(10, 20, 200));
        assert_eq!(buf3[(1, 0)].bg, Color::Rgb(10, 20, 200));
    }

    #[test]
    fn ssh_direct_transfer_compresses_with_zlib_and_round_trips() -> io::Result<()> {
        use std::io::Read;
        let mut graphics = Graphics::new(true);
        graphics.local = false;
        let mut output = Vec::new();
        let area = Rect::new(0, 0, 10, 5);
        let pixels = [12, 34, 56].repeat(41 * 25);
        graphics.present(&mut output, area, 1, 41, 25, &pixels)?;
        let commands = String::from_utf8(output).map_err(io::Error::other)?;
        assert!(commands.contains(",t=d,o=z,"));
        let mut b64 = String::new();
        for part in commands.split("\x1b_G").skip(1) {
            if let Some(body) = part.split("\x1b\\").next()
                && let Some((_, data)) = body.split_once(';')
            {
                b64.push_str(data);
            }
        }
        let compressed = STANDARD.decode(b64).map_err(io::Error::other)?;
        assert!(compressed.len() < pixels.len());
        let mut decoder = flate2::read::ZlibDecoder::new(compressed.as_slice());
        let mut decoded = Vec::new();
        decoder.read_to_end(&mut decoded)?;
        assert_eq!(decoded, pixels);
        Ok(())
    }

    #[test]
    fn confirmed_file_transfer_uses_temp_file_after_clear() -> io::Result<()> {
        reset_uploads();
        let mut graphics = Graphics::new(true);
        graphics.local = true;
        let area = Rect::new(1, 1, 4, 4);
        let mut output = Vec::new();
        graphics.present(&mut output, area, 1, 1, 1, &[0; 3])?;
        assert!(output.windows(4).any(|w| w == b"t=d,"));

        output.clear();
        graphics.present(&mut output, area, 2, 1, 1, &[0; 3])?;
        assert!(output.windows(4).any(|w| w == b"t=t;"));
        UPLOADS.with_borrow(|uploads| {
            if let Some(path) = uploads.queue.front() {
                let _ = std::fs::remove_file(path);
            }
        });

        output.clear();
        graphics.clear(&mut output)?;
        output.clear();
        graphics.present(&mut output, area, 3, 1, 1, &[0; 3])?;
        reset_uploads();
        assert!(output.windows(4).any(|w| w == b"t=t;"));
        Ok(())
    }

    #[test]
    fn half_blocks_use_both_rows_and_clip_without_stretching() {
        let area = Rect::new(1, 1, 2, 1);
        let mut buffer = Buffer::empty(Rect::new(2, 1, 2, 1));
        let pixels = [0, 0, 0, 100, 120, 140, 0, 0, 0, 70, 80, 90];
        Graphics::new(false).draw(area, &mut buffer, 2, 2, &pixels);
        assert_eq!(buffer[(2, 1)].symbol(), "▀");
        assert_eq!(buffer[(2, 1)].fg, Color::Rgb(100, 120, 140));
        assert_eq!(buffer[(2, 1)].bg, Color::Rgb(70, 80, 90));
        assert_eq!(buffer[(3, 1)].symbol(), " ");
        Graphics::new(true).draw(area, &mut buffer, 2, 2, &pixels);
        assert_eq!(buffer[(2, 1)].bg, Color::Reset);
        assert_eq!(buffer[(2, 1)].symbol(), " ");
    }

    #[test]
    fn half_blocks_box_average_checkerboard_and_handle_odd_dimensions() {
        let mut pixels = Vec::with_capacity(4 * 4 * 3);
        for y in 0..4 {
            for x in 0..4 {
                if (x + y) % 2 == 0 {
                    pixels.extend_from_slice(&[200, 100, 0]);
                } else {
                    pixels.extend_from_slice(&[0, 100, 200]);
                }
            }
        }
        let area = Rect::new(0, 0, 2, 1);
        let mut buffer = Buffer::empty(area);
        Graphics::new(false).draw(area, &mut buffer, 4, 4, &pixels);
        for x in 0..2 {
            assert_eq!(buffer[(x, 0)].symbol(), "▀");
            assert_eq!(buffer[(x, 0)].fg, Color::Rgb(100, 100, 100));
            assert_eq!(buffer[(x, 0)].bg, Color::Rgb(100, 100, 100));
        }

        let odd_pixels = [
            10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160, 170, 180, 190, 200,
            210, 220, 230, 240, 250, 250, 250,
        ];
        let odd_area = Rect::new(0, 0, 2, 2);
        let mut odd_buf = Buffer::empty(Rect::new(0, 0, 1, 2));
        Graphics::new(false).draw(odd_area, &mut odd_buf, 3, 3, &odd_pixels);
        assert_eq!(odd_buf[(0, 0)].fg, Color::Rgb(10, 20, 30));
        assert_eq!(odd_buf[(0, 0)].bg, Color::Rgb(10, 20, 30));
        assert_eq!(odd_buf[(0, 1)].fg, Color::Rgb(100, 110, 120));
        assert_eq!(odd_buf[(0, 1)].bg, Color::Rgb(190, 200, 210));

        let asym_area = Rect::new(0, 0, 2, 1);
        let mut asym_buf = Buffer::empty(asym_area);
        Graphics::new(false).draw(asym_area, &mut asym_buf, 3, 3, &odd_pixels);
        assert_eq!(asym_buf[(0, 0)].fg, Color::Rgb(10, 20, 30));
        assert_eq!(asym_buf[(0, 0)].bg, Color::Rgb(145, 155, 165));
        assert_eq!(asym_buf[(1, 0)].fg, Color::Rgb(55, 65, 75));
        assert_eq!(asym_buf[(1, 0)].bg, Color::Rgb(190, 198, 205));
    }

    #[test]
    fn cell_pixels_uses_floor_division_and_handles_zero_fallback() {
        assert_eq!(cell_pixels_from_window(1605, 965, 160, 48), (10, 20));
        assert_eq!(cell_pixels_from_window(1600, 960, 160, 48), (10, 20));
        assert_eq!(cell_pixels_from_window(10, 10, 80, 24), (1, 1));
        assert_eq!(cell_pixels_from_window(0, 960, 80, 24), (8, 16));
        assert_eq!(cell_pixels_from_window(1600, 0, 80, 24), (8, 16));
        assert_eq!(cell_pixels_from_window(1600, 960, 0, 24), (8, 16));
        assert_eq!(cell_pixels_from_window(1600, 960, 80, 0), (8, 16));
    }
}
