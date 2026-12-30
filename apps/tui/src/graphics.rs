use std::cell::RefCell;
use std::collections::VecDeque;
use std::env;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use ratatui_core::{buffer::Buffer, layout::Rect, style::Color};
use tempfile::TempPath;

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

pub fn cell_pixels() -> (u32, u32) {
    if let Ok(size) = crossterm::terminal::window_size()
        && size.columns != 0
        && size.rows != 0
    {
        let width = u32::from(size.width).div_ceil(u32::from(size.columns));
        let height = u32::from(size.height).div_ceil(u32::from(size.rows));
        if width > 0 && height > 0 {
            return (width, height);
        }
    }
    (8, 16)
}

fn ghostty() -> bool {
    env::var("TERM").as_deref() == Ok("xterm-ghostty")
        || env::var("TERM_PROGRAM").as_deref() == Ok("ghostty")
}

fn local() -> bool {
    env::var_os("SSH_CONNECTION").is_none() && env::var_os("SSH_TTY").is_none()
}

fn local_kitty() -> bool {
    cfg!(target_os = "linux") && local() && env::var_os("KITTY_PID").is_some() && !ghostty()
}

pub fn video_limits(kitty: bool) -> ([u32; 2], u64) {
    if !kitty {
        ([480, 270], 20)
    } else if local_kitty() || (local() && ghostty()) {
        ([1280, 720], 30)
    } else {
        ([768, 432], 24)
    }
}

pub struct Graphics {
    kitty: bool,
    id: u32,
    visible: Option<(Rect, u64, u32, u32)>,
    rgb: Vec<u8>,
    local: bool,
    stalled: Option<Instant>,
}

impl Graphics {
    pub fn new(kitty: bool) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0x0100_0000);
        Self {
            kitty,
            id: NEXT.fetch_add(2, Ordering::Relaxed),
            visible: None,
            rgb: Vec::new(),
            local: local_kitty(),
            stalled: None,
        }
    }

    pub fn draw(&self, area: Rect, buffer: &mut Buffer, width: u32, height: u32, rgba: &[u8]) {
        if area.is_empty() || !valid(width, height, rgba) {
            return;
        }
        let visible = area.intersection(buffer.area);
        let sample = |x: u16, y: u32| {
            let col = (2 * u32::from(x - area.x) + 1) * width / (2 * u32::from(area.width));
            let row = (2 * y + 1) * height / (4 * u32::from(area.height));
            let offset = (row * width + col) as usize * 4;
            Color::Rgb(rgba[offset], rgba[offset + 1], rgba[offset + 2])
        };
        for y in visible.top()..visible.bottom() {
            let row = 2 * u32::from(y - area.y);
            for x in visible.left()..visible.right() {
                let cell = &mut buffer[(x, y)];
                cell.reset();
                if !self.kitty {
                    cell.set_char('▀').set_fg(sample(x, row)).set_bg(sample(x, row + 1));
                }
            }
        }
    }

    pub fn retry_deadline(&self) -> Option<Instant> {
        self.stalled.map(|at| at + Duration::from_millis(50))
    }

    pub fn present(
        &mut self,
        writer: &mut impl Write,
        area: Rect,
        serial: u64,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> io::Result<()> {
        if !self.kitty {
            return Ok(());
        }
        if area.is_empty() || !valid(width, height, rgba) {
            return self.clear(writer);
        }
        let key = (area, serial, width, height);
        if self.visible == Some(key) {
            return Ok(());
        }
        let mut use_file = self.local && self.visible.is_some();
        if use_file && UPLOADS.with_borrow_mut(Uploads::full) {
            if self.stalled.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(300) {
                return Ok(());
            }
            use_file = false;
        } else {
            self.stalled = None;
        }
        self.rgb.resize(rgba.len() / 4 * 3, 0);
        let (rgb, _) = self.rgb.as_chunks_mut::<3>();
        for (out, src) in rgb.iter_mut().zip(rgba.as_chunks::<4>().0) {
            out.copy_from_slice(&src[..3]);
        }
        let path = if use_file {
            match UPLOADS.with_borrow_mut(|queue| queue.enqueue(&self.rgb)) {
                Ok(path) => Some(path),
                Err(_) => {
                    self.local = false;
                    None
                }
            }
        } else {
            None
        };
        let id = if self.visible.is_some() {
            self.id ^ 1
        } else {
            self.id
        };
        write!(
            writer,
            "\x1b7\x1b[{};{}H\x1b_Ga=T,i={},p=1,C=1,q=2,z=-1073741825,f=24,s={width},v={height},c={},r={}",
            u32::from(area.y) + 1,
            u32::from(area.x) + 1,
            id,
            area.width,
            area.height,
        )?;
        if let Some(path) = path {
            write!(writer, ",t=t;{path}\x1b\\")?;
        } else {
            transmit(writer, &self.rgb)?;
        }
        self.clear(writer)?;
        writer.write_all(b"\x1b8")?;
        self.id = id;
        self.visible = Some(key);
        Ok(())
    }

    pub fn clear(&mut self, writer: &mut impl Write) -> io::Result<()> {
        if self.visible.is_some() {
            write!(writer, "\x1b_Ga=d,d=I,i={},q=2;\x1b\\", self.id)?;
            self.visible = None;
        }
        Ok(())
    }
}

thread_local! {
    static UPLOADS: RefCell<Uploads> = const { RefCell::new(Uploads(VecDeque::new())) };
}

struct Uploads(VecDeque<TempPath>);

impl Uploads {
    fn full(&mut self) -> bool {
        self.0.retain(|path| path.exists());
        self.0.len() >= 3
    }

    fn enqueue(&mut self, rgb: &[u8]) -> io::Result<String> {
        let mut file = tempfile::Builder::new()
            .prefix("tty-graphics-protocol-")
            .tempfile_in("/dev/shm")?;
        file.write_all(rgb)?;
        let path = STANDARD.encode(file.path().as_os_str().as_encoded_bytes());
        self.0.push_back(file.into_temp_path());
        Ok(path)
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        for millis in [1, 2, 4, 8, 16, 32] {
            if self.0.back().is_none_or(|path| !path.exists()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(millis));
        }
    }
}

fn valid(width: u32, height: u32, rgba: &[u8]) -> bool {
    (1..=4096).contains(&width)
        && (1..=4096).contains(&height)
        && rgba.len() == (width * height * 4) as usize
}

fn transmit(writer: &mut impl Write, rgb: &[u8]) -> io::Result<()> {
    let mut encoded = [0u8; 4096];
    let chunks = rgb.chunks(3072);
    let count = chunks.len();
    for (i, data) in chunks.enumerate() {
        if i > 0 {
            writer.write_all(b"\x1b_G")?;
        } else {
            writer.write_all(b",t=d,")?;
        }
        writer.write_all(if i + 1 == count { b"m=0;" } else { b"m=1;" })?;
        let len = STANDARD.encode_slice(data, &mut encoded).map_err(io::Error::other)?;
        writer.write_all(&encoded[..len])?;
        writer.write_all(b"\x1b\\")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_or_restored_frame_reappears_without_resending_steady_frames() -> io::Result<()> {
        let mut graphics = Graphics::new(true);
        graphics.local = false;
        let mut output = Vec::new();
        let area = Rect::new(3, 4, 20, 6);
        let pixels = [1, 2, 3, 0].repeat(1025);
        graphics.present(&mut output, area, 1, 41, 25, &pixels)?;
        let commands = String::from_utf8(output).map_err(io::Error::other)?;
        assert!(commands.contains("\x1b[5;4H"));
        assert!(commands.contains(&format!("m=1;{}\x1b\\\x1b_Gm=0;AQID\x1b\\", "AQID".repeat(1024))));

        let mut output = Vec::new();
        graphics.present(&mut output, area, 1, 41, 25, &pixels)?;
        assert!(output.is_empty());
        let previous = graphics.id;
        let moved = Rect { x: 1, ..area };
        graphics.present(&mut output, moved, 1, 41, 25, &pixels)?;
        assert!(output.starts_with(b"\x1b7\x1b[5;2H"));
        assert_ne!(graphics.id, previous);
        assert!(
            output.ends_with(
                format!("m=0;AQID\x1b\\\x1b_Ga=d,d=I,i={previous},q=2;\x1b\\\x1b8").as_bytes()
            )
        );
        output.clear();
        graphics.clear(&mut output)?;
        assert_eq!(output, format!("\x1b_Ga=d,d=I,i={},q=2;\x1b\\", graphics.id).as_bytes());
        output.clear();
        graphics.present(&mut output, moved, 1, 41, 25, &pixels)?;
        assert!(!output.is_empty());
        Ok(())
    }

    #[test]
    fn full_upload_queue_keeps_the_previous_image_until_the_reader_catches_up() -> io::Result<()> {
        let mut graphics = Graphics::new(true);
        graphics.local = true;
        let mut output = Vec::new();
        let area = Rect::new(1, 1, 4, 4);
        graphics.present(&mut output, area, 1, 1, 1, &[0; 4])?;
        let visible = graphics.visible;
        for _ in 0..3 {
            let file = tempfile::NamedTempFile::new()?.into_temp_path();
            UPLOADS.with_borrow_mut(|queue| queue.0.push_back(file));
        }
        output.clear();
        graphics.present(&mut output, area, 2, 1, 1, &[0; 4])?;
        UPLOADS.with_borrow_mut(|queue| queue.0.clear());
        assert!(output.is_empty());
        assert_eq!(graphics.visible, visible);
        graphics.local = false;
        graphics.present(&mut output, area, 3, 1, 1, &[0; 4])?;
        assert_eq!(graphics.visible, Some((area, 3, 1, 1)));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn long_reader_stall_only_falls_back_until_an_upload_slot_is_free() -> io::Result<()> {
        let mut graphics = Graphics::new(true);
        graphics.local = true;
        let mut output = Vec::new();
        let area = Rect::new(1, 1, 4, 4);
        graphics.present(&mut output, area, 1, 1, 1, &[0; 4])?;
        for _ in 0..3 {
            let file = tempfile::NamedTempFile::new()?.into_temp_path();
            UPLOADS.with_borrow_mut(|queue| queue.0.push_back(file));
        }
        graphics.stalled = Some(Instant::now() - Duration::from_secs(1));
        output.clear();
        graphics.present(&mut output, area, 2, 1, 1, &[0; 4])?;
        assert!(output.windows(4).any(|w| w == b"m=0;"));
        UPLOADS.with_borrow(|queue| std::fs::remove_file(&queue.0[1]))?;
        output.clear();
        graphics.present(&mut output, area, 3, 1, 1, &[0; 4])?;
        UPLOADS.with_borrow_mut(|queue| queue.0.clear());
        assert!(output.windows(4).any(|w| w == b"t=t;"));
        assert!(graphics.stalled.is_none());
        Ok(())
    }

    #[test]
    fn half_blocks_use_both_rows_and_clip_without_stretching() {
        let area = Rect::new(1, 1, 2, 1);
        let mut buffer = Buffer::empty(Rect::new(2, 1, 2, 1));
        let pixels = [0, 0, 0, 0, 100, 120, 140, 0, 0, 0, 0, 0, 70, 80, 90, 0];
        Graphics::new(false).draw(area, &mut buffer, 2, 2, &pixels);
        assert_eq!(buffer[(2, 1)].symbol(), "▀");
        assert_eq!(buffer[(2, 1)].fg, Color::Rgb(100, 120, 140));
        assert_eq!(buffer[(2, 1)].bg, Color::Rgb(70, 80, 90));
        assert_eq!(buffer[(3, 1)].symbol(), " ");
        Graphics::new(true).draw(area, &mut buffer, 2, 2, &pixels);
        assert_eq!(buffer[(2, 1)].bg, Color::Reset);
        assert_eq!(buffer[(2, 1)].symbol(), " ");
    }
}
