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

use crossterm::event;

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
    tty: Option<std::fs::File>,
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
                let _ = event::poll(Duration::from_millis(1));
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
            use rustix::fs::{Mode, OFlags, open};
            let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
            let tty = open("/dev/tty", flags, Mode::empty()).ok().map(std::fs::File::from);
            Ok(Self {
                wake: Wake {
                    inner: Some(Arc::new(WakePipe { read, write, pending: AtomicBool::new(false) })),
                },
                tty,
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

    pub fn wait(&self, timeout: Option<Duration>, output: &Output) -> io::Result<Wait> {
        #[cfg(unix)]
        if let Some(pipe) = &self.wake.inner {
            let poll_crossterm = || event::poll(Duration::from_millis(1) + Duration::from_micros(20));
            if self.check_input.get() || self.winch.swap(false, Ordering::AcqRel) {
                if poll_crossterm()? {
                    self.check_input.set(true);
                    return Ok(Wait::Input);
                }
                self.check_input.set(false);
            }
            let out_fd = output.pending_fd();
            if timeout == Some(Duration::ZERO) && out_fd.is_none() {
                return Ok(Wait::Wake);
            }
            use rustix::event::{PollFd, PollFlags, Timespec, poll};
            let stdin = io::stdin();
            let tty_fd = self.tty.as_ref().map_or_else(|| stdin.as_fd(), AsFd::as_fd);
            let mut fds = Vec::with_capacity(3);
            fds.push(PollFd::new(&tty_fd, PollFlags::IN));
            fds.push(PollFd::new(&pipe.read, PollFlags::IN));
            if let Some(fd) = &out_fd {
                fds.push(PollFd::new(fd, PollFlags::OUT));
            }
            let ts = timeout.map(Timespec::try_from).transpose().map_err(io::Error::other)?;
            return match poll(&mut fds, ts.as_ref()) {
                Ok(0) => Ok(Wait::Wake),
                Err(rustix::io::Errno::INTR) => {
                    self.dirty.set(true);
                    if self.winch.swap(false, Ordering::AcqRel) && poll_crossterm()? {
                        self.check_input.set(true);
                        return Ok(Wait::Input);
                    }
                    Ok(Wait::Wake)
                }
                Err(error) => Err(error.into()),
                Ok(_) => {
                    if fds[1].revents().contains(PollFlags::IN) {
                        self.dirty.set(true);
                    }
                    let tty_revents = fds[0].revents();
                    if tty_revents.intersects(PollFlags::HUP | PollFlags::NVAL)
                        && !tty_revents.contains(PollFlags::IN)
                    {
                        return Ok(Wait::Closed);
                    }
                    if (tty_revents.contains(PollFlags::IN) || self.winch.swap(false, Ordering::AcqRel))
                        && poll_crossterm()?
                    {
                        self.check_input.set(true);
                        return Ok(Wait::Input);
                    }
                    Ok(Wait::Wake)
                }
            };
        }
        #[cfg(not(unix))]
        let _ = output;
        let wait = timeout.unwrap_or(Duration::from_millis(20));
        if wait.is_zero() {
            return Ok(Wait::Wake);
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
    pub fn sync<T>(&mut self, draw: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<T> {
        let start = self.0.borrow().len();
        self.write_all(b"\x1b[?2026h")?;
        let body = self.0.borrow().len();
        let result = draw(self);
        let mut bytes = self.0.borrow_mut();
        if bytes.len() == body {
            bytes.truncate(start);
        } else {
            bytes.extend_from_slice(b"\x1b[?2026l");
        }
        result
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
        bytes.clear();
        self.offset = 0;
        Ok(true)
    }

    pub fn abort(&mut self) {
        #[cfg(unix)]
        if self.offset > 0
            && let Some(tty) = &mut self.device
        {
            let _ = tty.write_all(b"\x18\x1b[?2026l");
        }
        self.batch.0.borrow_mut().clear();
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
        let waiter = Waiter::new(&[signal_hook::consts::SIGUSR1, signal_hook::consts::SIGUSR2])?;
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
        assert!(rustix::io::read(&pipe.read, &mut buf).is_err());
        waiter.clear();
        wake.notify();
        let second = rustix::io::read(&pipe.read, &mut buf)?;
        assert_eq!(second, 1);
        Ok(())
    }
}
