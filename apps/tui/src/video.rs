mod render;
mod source;

use std::{
    cell::RefCell,
    convert::Infallible,
    ops::{Deref, DerefMut},
    path::PathBuf,
    pin::pin,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak, mpsc},
    task::{Context, Poll, Wake as TaskWake, Waker},
    thread,
};

use libmpv2::{Mpv, mpv_error};
use media_core::{
    playback::{
        Command, HardwareDecode, Mode, Phase, Picture, Status,
        session::{OutputGate, Update, Updates},
    },
    source::Source,
};
use media_mpv::{Job, Session, wake::Wake};
use mobile_client::preferences::Preferences;

use crate::{output, overlay::CaptionLayout};
use render::Renderer;
use source::Request;

const POOL_CAPACITY: usize = 3;
const POOL_SHRINK_MIN: usize = 256 * 1024;

thread_local! {
    static WORKERS: RefCell<Vec<thread::JoinHandle<()>>> = const { RefCell::new(Vec::new()) };
}

pub struct JoinOnExit;

pub fn join_workers() {
    for worker in WORKERS.take() {
        let _ = worker.join();
    }
}

pub(super) fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        let _ = unsafe { malloc_trim(0) };
    }
}

impl Drop for JoinOnExit {
    fn drop(&mut self) {
        join_workers();
    }
}

pub(crate) struct PixelPool {
    buffers: Mutex<Vec<Vec<u8>>>,
}

impl PixelPool {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            buffers: Mutex::new(Vec::with_capacity(POOL_CAPACITY)),
        })
    }

    pub(crate) fn acquire(self: &Arc<Self>, len: usize) -> FramePixels {
        let mut data = self
            .buffers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .unwrap_or_default();
        if data.len() != len {
            data.resize(len, 0);
        }
        if data.capacity() > len.saturating_mul(2).max(POOL_SHRINK_MIN) {
            data.shrink_to(len);
        }
        FramePixels { data, pool: Arc::downgrade(self) }
    }

    pub(crate) fn clear(&self) {
        self.buffers.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

pub struct FramePixels {
    data: Vec<u8>,
    pool: Weak<PixelPool>,
}

impl Deref for FramePixels {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.data
    }
}

impl DerefMut for FramePixels {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }
}

impl Drop for FramePixels {
    fn drop(&mut self) {
        let data = std::mem::take(&mut self.data);
        if data.capacity() == 0 {
            return;
        }
        if let Some(pool) = self.pool.upgrade() {
            let mut buffers = pool.buffers.lock().unwrap_or_else(PoisonError::into_inner);
            if buffers.len() < POOL_CAPACITY {
                buffers.push(data);
            }
        }
    }
}

struct OutputWaker(output::Wake);

impl TaskWake for OutputWaker {
    fn wake(self: Arc<Self>) {
        self.0.notify();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.notify();
    }
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub content: crate::overlay::VideoRect,
    pub rgb: FramePixels,
    pub caption: Option<crate::overlay::CaptionBounds>,
    pub blocks: Option<crate::overlay::blocks::Blocks>,
}

#[derive(Default)]
struct Pending {
    size: Option<[u32; 2]>,
    picture: Option<Picture>,
    timeline: Option<(i64, String)>,
    layers: Option<(bool, bool)>,
    layout: Option<(CaptionLayout, u64)>,
    caption_bottom: Option<f64>,
}

#[derive(Default)]
struct Surface {
    kitty: bool,
    wake: OnceLock<Arc<Wake>>,
    pending: Mutex<Pending>,
}

impl Surface {
    fn update(&self, change: impl FnOnce(&mut Pending)) {
        change(&mut self.pending.lock().unwrap_or_else(PoisonError::into_inner));
        if let Some(wake) = self.wake.get() {
            wake.request_render();
        }
    }

    fn take(&self) -> Pending {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

pub struct Player {
    commands: mpsc::Sender<Command>,
    updates: Updates<Frame>,
    waker: Waker,
    worker: thread::Thread,
    gate: OutputGate,
    surface: Arc<Surface>,
    revision: u64,
    resume: bool,
}

impl Player {
    pub fn from_json(
        value: &serde_json::Value,
        size: [u32; 2],
        kitty: bool,
        wake: output::Wake,
    ) -> Result<Self, String> {
        Self::open(Request::parse(value)?, size, kitty, wake)
    }

    pub fn file(
        path: PathBuf,
        size: [u32; 2],
        prefs: &Preferences,
        kitty: bool,
        wake: output::Wake,
    ) -> Result<Self, String> {
        Self::open(Request::file(path, prefs), size, kitty, wake)
    }

    fn open(request: Request, size: [u32; 2], kitty: bool, wake: output::Wake) -> Result<Self, String> {
        let (commands, receiver) = mpsc::channel();
        let (mut updates, reporter) = Updates::channel();
        let waker = Waker::from(Arc::new(OutputWaker(wake.clone())));
        let reporter = reporter.with_wake(wake.callback());
        let gate = OutputGate::default();
        gate.set_muted(request.muted);
        let surface = Arc::new(Surface { kitty, ..Default::default() });
        surface.update(|pending| pending.size = Some(size));
        let target = surface.clone();
        let output = gate.clone();
        let reporter = Arc::new(reporter);
        reporter.begin_attempt();
        let handle = thread::Builder::new()
            .name("tui-video".into())
            .spawn(move || {
                if let Err(error) = run(request, receiver, reporter.clone(), output, target) {
                    reporter.publish(
                        Some(Status { phase: Phase::Failed(error), ..Status::default() }),
                        None,
                    );
                    reporter.close();
                }
                drop(reporter);
                trim_heap();
            })
            .map_err(|_| "无法创建播放线程")?;
        let worker = handle.thread().clone();
        WORKERS.with_borrow_mut(|workers| {
            workers.retain(|worker| !worker.is_finished());
            workers.push(handle);
        });
        gate.wake_worker_on_change(worker.clone());
        updates.wake_worker_on_close(worker.clone());
        Ok(Self {
            commands,
            updates,
            waker,
            worker,
            gate,
            surface,
            revision: 0,
            resume: false,
        })
    }

    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            self.worker.unpark();
        }
    }

    pub fn seek(&mut self, position: f64) -> u64 {
        self.revision += 1;
        self.send(Command::SeekTo { position, revision: self.revision });
        self.revision
    }

    pub fn seek_revision(&self) -> u64 {
        self.revision
    }

    pub fn resuming(&self) -> bool {
        self.resume
    }

    pub fn set_playing(&mut self, status: &Status, playing: bool) {
        self.resume = playing
            && (status.phase == Phase::Ended || self.resume)
            && status.seek_revision < self.revision;
        if self.resume {
            return;
        }
        if playing && status.phase == Phase::Ended {
            self.revision += 1;
            self.send(Command::Replay { revision: self.revision });
        } else {
            self.send(Command::SetPaused(!playing));
        }
    }

    pub fn resize(&self, size: [u32; 2]) {
        self.surface.update(|pending| pending.size = Some(size));
    }

    pub fn set_picture(&self, picture: Picture) {
        self.surface.update(|pending| pending.picture = Some(picture));
    }

    pub fn set_visible(&self, visible: bool) {
        self.gate.set_video_visible(visible);
    }

    pub fn set_muted(&self, muted: bool) {
        self.gate.set_muted(muted);
    }

    pub fn set_overlay(&self, id: i64, timeline: String) {
        self.surface.update(|pending| pending.timeline = Some((id, timeline)));
    }

    pub fn set_layers(&self, danmaku: bool, subtitles: bool) {
        self.surface
            .update(|pending| pending.layers = Some((danmaku, subtitles)));
    }

    pub fn set_caption_bottom(&self, percent: f64) {
        self.surface.update(|pending| pending.caption_bottom = Some(percent));
    }

    pub fn set_layout(&self, layout: CaptionLayout, subjects: u64) {
        self.surface.update(|pending| pending.layout = Some((layout, subjects)));
    }

    pub fn poll(&mut self) -> Option<Update<Frame>> {
        let mut cx = Context::from_waker(&self.waker);
        let Poll::Ready(update) = pin!(self.updates.next()).poll(&mut cx) else {
            return None;
        };
        if self.resume
            && let Some(status) = update.as_ref().and_then(|u| u.status.as_ref())
            && status.seek_revision == self.revision
        {
            self.resume = false;
            self.send(Command::SetPaused(false));
        }
        update
    }
}

fn load_library() -> Result<(), String> {
    if let Some(path) = std::env::var_os("GILIGILI_BUNDLED_MPV").map(PathBuf::from)
        && path.is_absolute()
    {
        return unsafe { libmpv2_sys::load(&path) }
            .map(|_| ())
            .map_err(|_| "无法加载桌面版的 libmpv，请检查应用是否安装完整".into());
    }
    #[cfg(target_os = "macos")]
    let paths = [
        PathBuf::from("/opt/homebrew/lib/libmpv.2.dylib"),
        PathBuf::from("/usr/local/lib/libmpv.2.dylib"),
        PathBuf::from("libmpv.2.dylib"),
    ];
    #[cfg(windows)]
    let paths = [std::env::current_exe()
        .map_err(|_| "无法定位播放器")?
        .with_file_name("libmpv-2.dll")];
    #[cfg(not(any(target_os = "macos", windows)))]
    let paths = [PathBuf::from("libmpv.so.2")];
    for path in paths {
        if unsafe { libmpv2_sys::load(&path) }.is_ok() {
            return Ok(());
        }
    }
    Err("无法加载 libmpv 2，请安装或更新 mpv 软件包".into())
}

fn run(
    mut request: Request,
    commands: mpsc::Receiver<Command>,
    reporter: Arc<media_core::playback::session::Reporter<Frame>>,
    gate: OutputGate,
    surface: Arc<Surface>,
) -> Result<(), String> {
    request.check_files()?;
    load_library()?;
    if reporter.is_closed() {
        return Ok(());
    }
    let Request {
        media,
        options,
        title,
        agent,
        gain,
        silent_preview,
        limit,
        ..
    } = request;
    let online = matches!(media, Source::Online(_));
    let live = matches!(options.mode, Mode::Live { .. });
    let mut configured = Ok(());
    let mpv = Mpv::with_initializer(|init| {
        configured = (|| {
            media_mpv::configure(&init, &options.output, &agent, online, live, gain)?;
            init.set_option("vo", "libmpv")?;
            init.set_option("terminal", false)?;
            match init.set_option("clipboard-backends", "") {
                Ok(()) | Err(libmpv2::Error::Raw(mpv_error::OptionNotFound)) => {}
                Err(error) => return Err(error),
            }
            init.set_option("keepaspect", false)?;
            init.set_option("video-timing-offset", 0.020)?;
            init.set_option(
                "hwdec",
                match options.output.hardware {
                    HardwareDecode::Off => "no",
                    HardwareDecode::Auto | HardwareDecode::AutoCopy => "auto-copy",
                },
            )?;
            if options.mode.audio_only() {
                init.set_option("vid", "no")?;
            }
            if silent_preview {
                init.set_option("aid", "no")?;
                init.set_option("ao", "null")?;
                init.set_option("demuxer-max-back-bytes", "0")?;
            }
            if let Some(limit) = limit {
                init.set_option("end", limit.as_secs_f64().to_string().as_str())?;
            }
            if surface.kitty && matches!(media, Source::File(_)) {
                init.set_option("sub-visibility", true)?;
            }
            #[cfg(test)]
            init.set_option("ao", "null")?;
            Ok::<_, libmpv2::Error>(())
        })();
        Ok(())
    })
    .map_err(|e| format!("播放器初始化失败（{e}）"))?;
    let core = media_mpv::PlaybackCore::new(mpv)?;
    configured.map_err(|e| format!("播放器设置失败（{e}）"))?;
    let mpv = core.client();
    let mut session = Session::new(mpv, gain)?;
    let job = Job::<(), Frame, Infallible> {
        relay: (!live && online).then_some(adapter::playback_relay),
        media,
        options,
        initial_read_ahead: None,
        title,
        reporter,
        commands,
        gate,
    };
    session.play(job, |options, wake| {
        Renderer::new(mpv, wake, surface, options.mode.audio_only())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn pixel_pool_reuses_and_shrinks_oversized_buffers() {
        let pool = PixelPool::new();
        let first = pool.acquire(1024 * 1024);
        let ptr = first.as_ptr();
        drop(first);

        let second = pool.acquire(1024 * 1024);
        assert_eq!(second.as_ptr(), ptr);
        drop(second);

        let shrunk = pool.acquire(4096);
        assert_eq!(shrunk.len(), 4096);
        assert!(shrunk.data.capacity() <= POOL_SHRINK_MIN);
        drop(shrunk);

        pool.clear();
        assert!(pool.buffers.lock().unwrap_or_else(PoisonError::into_inner).is_empty());
    }

    #[test]
    fn output_waker_wakes_waiter_on_timer_expiry() -> std::io::Result<()> {
        let waiter = output::Waiter::new(&[])?;
        let output = output::Output::new();
        let waker = Waker::from(Arc::new(OutputWaker(waiter.wake())));
        let (mut updates, reporter) = Updates::<()>::channel();
        updates.limit_recovery(Instant::now() + Duration::from_millis(25));
        reporter.begin_attempt();

        let mut cx = Context::from_waker(&waker);
        assert!(matches!(pin!(updates.next()).poll(&mut cx), Poll::Pending));
        let start = Instant::now();
        let wait = waiter.wait(Some(Duration::from_secs(1)), &output)?;
        assert!(matches!(wait, output::Wait::Wake));
        assert!(start.elapsed() < Duration::from_millis(500));
        let Poll::Ready(Some(update)) = pin!(updates.next()).poll(&mut cx) else {
            return Err(std::io::Error::other("expected watchdog timeout update"));
        };
        assert!(matches!(update.status.map(|s| s.phase), Some(Phase::Failed(_))));
        Ok(())
    }

    #[test]
    fn output_waker_registers_timer_after_draining_initial_loading_status() -> std::io::Result<()> {
        let waiter = output::Waiter::new(&[])?;
        let output = output::Output::new();
        let waker = Waker::from(Arc::new(OutputWaker(waiter.wake())));
        let (mut updates, reporter) = Updates::<()>::channel();
        reporter.begin_attempt();
        reporter.publish(Some(Status { phase: Phase::Loading, ..Status::default() }), None);

        let mut cx = Context::from_waker(&waker);
        let first = pin!(updates.next()).poll(&mut cx);
        assert!(matches!(
            first,
            Poll::Ready(Some(update))
                if matches!(update.status.as_ref().map(|s| &s.phase), Some(Phase::Loading))
        ));

        updates.limit_recovery(Instant::now() + Duration::from_millis(25));
        reporter.begin_attempt();
        reporter.publish(Some(Status { phase: Phase::Loading, ..Status::default() }), None);
        let mut drained = 0usize;
        while let Poll::Ready(Some(update)) = pin!(updates.next()).poll(&mut cx) {
            assert!(matches!(update.status.map(|s| s.phase), Some(Phase::Loading)));
            drained += 1;
        }
        assert_eq!(drained, 1);

        let start = Instant::now();
        let wait = waiter.wait(Some(Duration::from_secs(1)), &output)?;
        assert!(matches!(wait, output::Wait::Wake));
        assert!(start.elapsed() < Duration::from_millis(500));
        let Poll::Ready(Some(update)) = pin!(updates.next()).poll(&mut cx) else {
            return Err(std::io::Error::other("expected watchdog timeout update"));
        };
        assert!(matches!(update.status.map(|s| s.phase), Some(Phase::Failed(_))));
        Ok(())
    }

    fn fixture() -> Request {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../desktop/media-mpv/src/playback/tests/mpeg4.avi");
        let mut request = Request::file(path, &Preferences::default());
        request.options.start.paused = true;
        request.options.output.hardware = HardwareDecode::Off;
        request
    }

    #[test]
    #[ignore = "requires libmpv 2"]
    fn exit_releases_current_and_replaced_players() -> Result<(), String> {
        let workers = JoinOnExit;
        let mut first = Player::open(fixture(), [240, 135], true, output::Wake::default())?;
        let surface = Arc::downgrade(&first.surface);
        let start = Instant::now();
        while first.poll().and_then(|update| update.frame).is_none() {
            if start.elapsed() > Duration::from_secs(5) {
                return Err("等待首帧超时".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        let second = Player::open(fixture(), [240, 135], true, output::Wake::default())?;
        let replacement = Arc::downgrade(&second.surface);
        drop(first);
        drop(second);
        drop(workers);
        assert!(surface.upgrade().is_none());
        assert!(replacement.upgrade().is_none());
        assert!(WORKERS.with_borrow(Vec::is_empty));
        Ok(())
    }

    #[test]
    #[ignore = "requires libmpv 2"]
    fn immediate_play_after_end_seek_resumes_at_latest_target() -> Result<(), String> {
        let _workers = JoinOnExit;
        let mut request = fixture();
        request.options.start.paused = false;
        let mut player = Player::open(request, [240, 135], false, output::Wake::default())?;
        let start = Instant::now();
        let mut target = None;
        let mut resumed = false;
        while start.elapsed() < Duration::from_secs(5) {
            let Some(status) = player.poll().and_then(|u| u.status) else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            if let Phase::Failed(message) = status.phase {
                return Err(message);
            }
            if let Some(revision) = target {
                if status.seek_revision == revision && status.phase == Phase::Playing {
                    assert!(status.position >= 0.12);
                    resumed = true;
                }
                if resumed && status.phase == Phase::Ended {
                    return Ok(());
                }
            } else if status.phase == Phase::Ended {
                player.seek(0.);
                player.set_playing(&status, true);
                assert!(player.resuming());
                player.set_playing(&status, false);
                assert!(!player.resuming());
                target = Some(player.seek(0.16));
                player.set_playing(&status, true);
            }
        }
        Err("片尾跳转恢复播放超时".into())
    }

    #[test]
    #[ignore = "requires libmpv 2"]
    fn audio_only_does_not_cover_the_artwork_with_a_blank_frame() -> Result<(), String> {
        let _workers = JoinOnExit;
        let mut request = fixture();
        request.options.mode = Mode::Audio;
        let mut player = Player::open(request, [240, 135], false, output::Wake::default())?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let Some(update) = player.poll() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            assert!(update.frame.is_none());
            if let Some(status) = update.status {
                match status.phase {
                    Phase::Failed(message) => return Err(message),
                    Phase::Paused => player.send(Command::SetPaused(false)),
                    Phase::Ended => return Ok(()),
                    _ => {}
                }
            }
        }
        Err("等待音频播放结束超时".into())
    }

    #[test]
    #[ignore = "requires libmpv 2"]
    fn paused_video_redraws_on_resize_and_resumes_to_completion() -> Result<(), String> {
        let _workers = JoinOnExit;
        let request = fixture();
        let mut player = Player::open(request, [240, 135], false, output::Wake::default())?;
        let start = Instant::now();
        let mut resized = false;
        let mut resumed = false;
        let mut status = Status::default();
        while start.elapsed() < Duration::from_secs(5) {
            let Some(update) = player.poll() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            if let Some(next) = update.status {
                if let Phase::Failed(message) = next.phase {
                    return Err(message);
                }
                status = next;
            }
            if let Some(frame) = update.frame {
                assert_eq!(frame.rgb.len(), (frame.width * frame.height * 3) as usize);
                if !resized {
                    assert!(status.phase == Phase::Paused);
                    assert!(status.info.as_ref().is_some_and(|info| info.audio.is_some()));
                    assert_eq!([frame.width, frame.height], [240, 135]);
                    resized = true;
                    player.resize([201, 137]);
                } else if !resumed && [frame.width, frame.height] == [201, 137] {
                    assert!(status.phase == Phase::Paused);
                    resumed = true;
                    player.send(Command::SetPaused(false));
                }
            }
            if status.phase == Phase::Ended && resumed {
                return Ok(());
            }
        }
        Err("等待暂停、重绘或播放结束超时".into())
    }
}
