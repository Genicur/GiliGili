use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use nsh_core::clipboard::ClipboardBackend;
use nsh_platform_tui::HostChannel;
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use ui_model::export;

static SENSITIVE: AtomicBool = AtomicBool::new(false);
static MEDIA: OnceLock<PathBuf> = OnceLock::new();
static WORKERS: Mutex<Vec<thread::JoinHandle<()>>> = Mutex::new(Vec::new());

pub(crate) fn track_exit_worker(handle: thread::JoinHandle<()>) {
    let mut workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    workers.retain(|worker| !worker.is_finished());
    workers.push(handle);
}

pub fn shutdown(host: &HostChannel) {
    for name in [
        "giligili.getEnvironment",
        "giligili.codecs",
        "giligili.secure",
        "giligili.clearAppData",
        "giligili.downloadNetwork",
        "giligili.exportSettings",
        "giligili.saveMedia",
    ] {
        host.remove_handler(name);
    }
    host.remove_open_url_handler();
}

pub fn join_workers() {
    let workers = std::mem::take(&mut *WORKERS.lock().unwrap_or_else(|e| e.into_inner()));
    for handle in workers {
        let _ = handle.join();
    }
}

pub fn sensitive() -> bool {
    SENSITIVE.load(Ordering::Acquire)
}

pub fn capabilities() -> String {
    let mut capabilities = json!({
        "host": [
            "giligili.environment", "giligili.getEnvironment", "giligili.codecs",
            "giligili.key", "giligili.keyUp", "giligili.shortcut", "giligili.fullscreen",
            "giligili.canBack", "giligili.finish", "giligili.secure", "giligili.exportSettings",
            "giligili.clearAppData", "giligili.saveMedia", "giligili.videoEvent",
            "giligili.downloadNetwork", "giligili.terminal", "giligili.terminalState",
            "giligili.terminalHelp", "giligili.terminalHints", crate::palette::find::CHANNEL,
            "giligili.terminalFocus", "giligili.terminalClosed", "giligili.terminalCell",
            "giligili.pickFiles", "giligili.pasteText"
        ],
        "clipboard": true,
        "openUrl": {"schemes": ["https"]},
        "network": {"hosts": ["hdslb.com", "*.hdslb.com"]}
    });
    if let Some(media) = MEDIA.get() {
        capabilities["fs"] = json!({"read": [media]});
    }
    capabilities.to_string()
}

pub fn prepare(data_dir: &Path, cache_dir: &Path) -> io::Result<()> {
    for root in [data_dir, cache_dir] {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(root.join("giligili"))?;
    }

    mobile_client::set_roots(data_dir.into(), cache_dir.into())?;
    ui_nsh::set_bootstrap(|req| {
        Box::pin(mobile_client::open_from_launch(req.params, req.offline, req.offline_replay))
    });
    if mobile_client::maintenance::run_pending_reset().map_err(io::Error::other)? {
        for path in [data_dir.join("nsh"), cache_dir.join("nsh")] {
            if let Err(error) = fs::remove_dir_all(path)
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(error);
            }
        }
    }
    Ok(())
}

pub fn install(
    host: &HostChannel,
    data_dir: &Path,
    cache_dir: &Path,
    kitty: bool,
    wake: crate::output::Wake,
) -> io::Result<()> {
    let files = data_dir.to_str().ok_or_else(|| io::Error::other("无效的数据目录"))?;
    let cache = cache_dir.to_str().ok_or_else(|| io::Error::other("无效的缓存目录"))?;
    let media = storage::offline::media_root().map_err(io::Error::other)?;
    let _ = MEDIA.set(media);
    let environment = json!({
        "files": files, "cache": cache, "tv": false, "device_kind": "tablet",
        "terminal_cell": crate::graphics::cell_pixels(),
        "smallest_width_dp": 600, "secure_storage": true, "offline": true,
        "online_audio": true, "playback_tuning": true, "flv": true, "incoming": true,
        "clipboard": true, "screenshot": true, "caption_drag": kitty,
        "super_resolution": false, "embedded_webview": false, "update_check": false
    });
    host.send("giligili.environment", environment.clone())
        .map_err(io::Error::other)?;
    host.handle("giligili.getEnvironment", move |call| {
        let mut current = environment.clone();
        current["terminal_cell"] = json!(crate::graphics::cell_pixels());
        call.resolve(current);
    });
    host.handle("giligili.codecs", |call| {
        call.resolve(json!(["video/avc", "video/hevc", "video/av01"]));
    });
    host.handle("giligili.secure", move |call| {
        let Some(active) = call.data().as_bool() else {
            return call.reject("无效的隐私保护状态");
        };
        SENSITIVE.store(active, Ordering::Release);
        wake.notify();
        call.resolve(json!("privacy-shield"));
    });
    host.handle("giligili.clearAppData", |call| call.resolve(Value::Bool(true)));

    let network = LazyWorker::new("tui-network", 1, false);
    host.handle("giligili.downloadNetwork", move |call| {
        let _ = network.try_send(Box::new(move |run| {
            let kind = if run { download_network() } else { "unknown" };
            call.resolve(json!(kind));
        }));
    });
    let jobs = LazyWorker::new("tui-export", 8, true);
    let settings = jobs.clone();
    host.handle("giligili.exportSettings", move |mut call| {
        let Value::String(text) = call.take_data() else {
            return call.reject("无效的设置备份");
        };
        let _ = settings.try_send(Box::new(move |run| {
            if !run {
                return call.reject("导出任务繁忙，请稍后重试");
            }
            let name = format!("GiliGili-{}", export::format_timestamp(export::now()));
            match downloads().and_then(|dir| save(&dir, &name, "json", text.as_bytes())) {
                Ok(path) => call.resolve(Value::String(path.display().to_string())),
                Err(_) => call.reject("无法写入下载目录"),
            }
        }));
    });
    let staging = data_dir.join("giligili/data/exports");
    host.handle("giligili.saveMedia", move |call| {
        let staging = staging.clone();
        let _ = jobs.try_send(Box::new(move |run| {
            if !run {
                return call.reject("导出任务繁忙，请稍后重试");
            }
            match downloads().and_then(|dir| save_media(call.data(), &staging, &dir)) {
                Ok(path) => {
                    call.resolve(json!({"ok": true, "message": format!("已保存至 {}", path.display())}))
                }
                Err(_) => call.reject("无法导出媒体"),
            }
        }));
    });
    let browser = LazyWorker::new("tui-browser", 1, false);
    host.handle_open_url(move |request| {
        let Some(url) = app_core::https_url(request.url()) else {
            return request.decline();
        };
        let _ = browser.try_send(Box::new(move |run| {
            if !run {
                return request.decline();
            }
            let browser = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            let ok = Command::new(browser)
                .arg(url.as_str())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok();
            request.answer(ok);
        }));
    });
    Ok(())
}

type Job = Box<dyn FnOnce(bool) + Send>;

#[derive(Clone)]
struct LazyWorker {
    name: &'static str,
    capacity: usize,
    join_on_exit: bool,
    sender: Arc<Mutex<Option<mpsc::SyncSender<Job>>>>,
}

impl LazyWorker {
    fn new(name: &'static str, capacity: usize, join_on_exit: bool) -> Self {
        Self {
            name,
            capacity,
            join_on_exit,
            sender: Arc::new(Mutex::new(None)),
        }
    }

    fn try_send(&self, job: Job) -> bool {
        let mut guard = self.sender.lock().unwrap_or_else(|e| e.into_inner());
        let sender = match guard.as_ref() {
            Some(sender) => sender,
            None => {
                let Ok(sender) = worker(self.name, self.capacity, self.join_on_exit) else {
                    drop(guard);
                    job(false);
                    return false;
                };
                guard.insert(sender)
            }
        };
        match sender.try_send(job) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) => {
                drop(guard);
                job(false);
                false
            }
        }
    }
}

fn worker(name: &str, capacity: usize, join_on_exit: bool) -> io::Result<mpsc::SyncSender<Job>> {
    let (jobs, work) = mpsc::sync_channel::<Job>(capacity);
    let handle = thread::Builder::new().name(name.into()).spawn(move || {
        for job in work {
            job(true);
        }
    })?;
    if join_on_exit {
        track_exit_worker(handle);
    }
    Ok(jobs)
}

fn download_network() -> &'static str {
    if !cfg!(target_os = "linux") {
        return "unknown";
    }
    let output = Command::new("busctl")
        .args([
            "--system",
            "--auto-start=no",
            "--timeout=1s",
            "get-property",
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
            "PrimaryConnectionType",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(reply) if reply.status.success() => connection_kind(&reply.stdout),
        _ => "unknown",
    }
}

fn connection_kind(reply: &[u8]) -> &'static str {
    match reply.trim_ascii() {
        br#"s "802-11-wireless""# => "wifi",
        br#"s "802-3-ethernet""# => "wired",
        br#"s "gsm""# | br#"s "cdma""# => "cellular",
        _ => "unknown",
    }
}

fn downloads() -> io::Result<PathBuf> {
    let dir = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .ok_or_else(|| io::Error::other("找不到下载目录"))?
        .join("GiliGili");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub(crate) fn save(dir: &Path, stem: &str, ext: &str, mut source: impl io::Read) -> io::Result<PathBuf> {
    if Path::new(stem).file_name() != Some(stem.as_ref())
        || ext.is_empty()
        || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "无效的导出文件名"));
    }
    let mut pending = NamedTempFile::new_in(dir)?;
    io::copy(&mut source, &mut pending)?;
    pending.as_file().sync_all()?;
    for index in 0..1000 {
        let path = export::unique_path_candidate(dir, stem, ext, index);
        match pending.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => pending = err.file,
            Err(err) => return Err(err.error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "同名文件过多"))
}

fn save_media(data: &Value, staging: &Path, dir: &Path) -> io::Result<PathBuf> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "无效的导出文件");
    let path = Path::new(data["path"].as_str().ok_or_else(invalid)?);
    let filename = data["filename"].as_str().ok_or_else(invalid)?;
    let (stem, ext) = filename.rsplit_once('.').ok_or_else(invalid)?;
    if path.parent() != Some(staging)
        || path.file_name().and_then(|s| s.to_str()) != Some(filename)
        || !matches!(ext, "jpg" | "png" | "webp" | "gif" | "avif" | "mov" | "mp4")
        || !staging.symlink_metadata()?.is_dir()
        || !path.symlink_metadata()?.is_file()
    {
        return Err(invalid());
    }
    let dest = save(dir, stem, ext, File::open(path)?)?;
    let _ = fs::remove_file(path);
    Ok(dest)
}

#[derive(Default)]
pub struct Clipboard {
    state: Mutex<Option<String>>,
    changed: AtomicBool,
    wake: Option<crate::output::Wake>,
}

impl ClipboardBackend for Clipboard {
    fn text(&self) -> Option<String> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_text(&self, text: Option<String>) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = text;
        self.changed.store(true, Ordering::Release);
        if let Some(wake) = &self.wake {
            wake.notify();
        }
    }
}

impl Clipboard {
    pub fn new(wake: crate::output::Wake) -> Self {
        Self {
            state: Mutex::default(),
            changed: AtomicBool::new(false),
            wake: Some(wake),
        }
    }

    pub fn pending(&self) -> bool {
        self.changed.load(Ordering::Acquire)
    }

    pub fn flush(&self, writer: &mut impl Write) -> io::Result<()> {
        if !self.changed.load(Ordering::Acquire) {
            return Ok(());
        }
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !self.changed.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let text = state.clone().unwrap_or_default();
        drop(state);
        write!(writer, "\x1b]52;c;{}\x07", STANDARD.encode(text))?;
        writer.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_mobile_connections_pause_terminal_downloads() {
        assert_eq!(connection_kind(b"s \"gsm\"\n"), "cellular");
        assert_eq!(connection_kind(br#"s "cdma""#), "cellular");
        assert_eq!(connection_kind(br#"s "802-11-wireless""#), "wifi");
        assert_eq!(connection_kind(br#"s "802-3-ethernet""#), "wired");
        for reply in ["", "u 3", "gsm", r#"s "vpn""#, r#"s "bridge""#] {
            assert_eq!(connection_kind(reply.as_bytes()), "unknown");
        }
    }

    #[test]
    fn copy_uses_the_last_value_once_between_frames() -> io::Result<()> {
        let clipboard = Clipboard::default();
        let mut bytes = Vec::new();
        clipboard.set_text(Some("旧".into()));
        clipboard.set_text(Some("弹幕\x07".into()));
        clipboard.flush(&mut bytes)?;
        clipboard.flush(&mut bytes)?;
        assert_eq!(clipboard.text().as_deref(), Some("弹幕\x07"));
        assert_eq!(bytes, format!("\x1b]52;c;{}\x07", STANDARD.encode("弹幕\x07")).as_bytes());
        Ok(())
    }

    #[test]
    fn export_only_moves_staged_media_and_keeps_earlier_downloads() -> io::Result<()> {
        let files = tempfile::tempdir()?;
        let downloads = tempfile::tempdir()?;
        let stage = files.path().join("exports");
        fs::create_dir(&stage)?;
        let first = downloads.path().join("post.png");
        let other = files.path().join("post.png");
        let image = stage.join("post.png");
        fs::write(&first, b"before")?;
        fs::write(&other, b"unrelated")?;
        fs::write(&image, b"after")?;
        let save_post = |path: &Path| {
            save_media(&json!({"path": path, "filename": "post.png"}), &stage, downloads.path())
        };
        assert!(save_post(&other).is_err());
        assert_eq!(fs::read(other)?, b"unrelated");
        let saved = save_post(&image)?;
        assert_eq!(fs::read(saved)?, b"after");
        assert_eq!(fs::read(first)?, b"before");
        assert!(!image.exists());
        Ok(())
    }

    #[test]
    fn shutdown_releases_host_handlers_and_joins_inflight_workers_without_deadlock() -> io::Result<()> {
        use nsh_platform_tui::{AppOptions, AppView};
        use std::time::Duration;

        let tmp = tempfile::tempdir()?;
        let mut options = AppOptions::default();
        options.data_dir = Some(tmp.path().join("nsh"));
        let mut view = AppView::new(options);
        let host = view.host();

        let idle = LazyWorker::new("tui-idle-test", 1, true);
        let lazy = LazyWorker::new("tui-export-test", 2, true);
        assert!(idle.sender.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        assert!(lazy.sender.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        let (started, running) = mpsc::sync_channel(1);
        let (resume, paused) = mpsc::sync_channel(1);
        let (done, completed) = mpsc::sync_channel(1);
        assert!(lazy.try_send(Box::new(move |run| {
            assert!(run);
            assert_eq!(started.send(()), Ok(()));
            assert_eq!(paused.recv_timeout(Duration::from_secs(5)), Ok(()));
            assert_eq!(done.send(()), Ok(()));
        })));
        let media_worker = lazy.clone();
        host.handle("giligili.exportSettings", move |call| {
            let _keep = &lazy;
            call.resolve(Value::Null);
        });
        host.handle("giligili.saveMedia", move |call| {
            let _keep = &media_worker;
            call.resolve(Value::Null);
        });
        host.handle_open_url(move |req| {
            let _keep = &idle;
            req.decline();
        });

        running.recv_timeout(Duration::from_secs(5)).map_err(io::Error::other)?;
        view.stop();
        shutdown(&host);
        resume.send(()).map_err(io::Error::other)?;

        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            join_workers();
            let _ = tx.send(());
        });
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "bridge::join_workers hung after bridge::shutdown"
        );
        assert_eq!(completed.try_recv(), Ok(()));
        Ok(())
    }

    #[test]
    fn full_lazy_worker_rejects_inline_instead_of_dropping() -> io::Result<()> {
        let worker = LazyWorker::new("tui-full-test", 1, false);
        let timeout = std::time::Duration::from_secs(5);
        let (started, running) = mpsc::sync_channel(1);
        let (resume, paused) = mpsc::sync_channel(1);
        assert!(worker.try_send(Box::new(move |run| {
            assert!(run);
            assert_eq!(started.send(()), Ok(()));
            assert_eq!(paused.recv_timeout(timeout), Ok(()));
        })));
        running.recv_timeout(timeout).map_err(io::Error::other)?;
        let (tx, rx) = mpsc::channel();
        let queued = tx.clone();
        assert!(worker.try_send(Box::new(move |run| {
            assert_eq!(queued.send(("queued", run)), Ok(()));
        })));
        assert!(!worker.try_send(Box::new(move |run| {
            assert_eq!(tx.send(("overflow", run)), Ok(()));
        })));
        assert_eq!(rx.try_recv(), Ok(("overflow", false)));
        resume.send(()).map_err(io::Error::other)?;
        assert_eq!(rx.recv_timeout(timeout), Ok(("queued", true)));
        Ok(())
    }
}
