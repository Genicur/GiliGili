use std::{
    path::Path,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use nsh_core::{
    element::{clipboard_text, host_call_with, pick_files},
    file_dialog::FileFilter,
    host_channel::HostCallOptions,
    picker::{FilePickRequest, PickRequest, PickedFile},
};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum Paste {
    Search,
    DeviceLogin,
}

pub struct FileOptions {
    pub files: FilePickRequest,
    pub image: Option<PickRequest>,
}

pub type FileRequest = Request<FileOptions, Vec<PickedFile>>;
pub type PasteRequest = Request<Paste, Option<String>>;

static FILES: Mutex<Option<FileRequest>> = Mutex::new(None);
static PASTE: Mutex<Option<PasteRequest>> = Mutex::new(None);

pub struct Request<O, R> {
    id: u64,
    pub options: O,
    reply: Weak<Mutex<R>>,
}

impl<O, R> Request<O, R> {
    fn take_from(slot: &Mutex<Option<Self>>, id: u64) -> Option<Self> {
        slot.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_if(|request| request.id == id && request.active())
    }

    pub fn active(&self) -> bool {
        self.reply.strong_count() > 0
    }

    pub fn finish(self, result: R) {
        if let Some(reply) = self.reply.upgrade() {
            *reply.lock().unwrap_or_else(PoisonError::into_inner) = result;
        }
    }

    async fn send(slot: &Mutex<Option<Self>>, name: &'static str, options: O) -> R
    where
        R: Default,
    {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let reply = Arc::new(Mutex::new(R::default()));
        {
            let mut pending = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if pending.as_ref().is_some_and(Self::active) {
                return R::default();
            }
            *pending = Some(Self {
                id,
                options,
                reply: Arc::downgrade(&reply),
            });
        }
        let options = HostCallOptions::default().timeout(Duration::ZERO);
        if host_call_with(name, id.into(), options).await.is_err() {
            return R::default();
        }
        std::mem::take(&mut *reply.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl FileRequest {
    pub fn take(id: u64) -> Option<Self> {
        Self::take_from(&FILES, id)
    }
}

impl PasteRequest {
    pub fn take(id: u64) -> Option<Self> {
        Self::take_from(&PASTE, id)
    }
}

pub async fn pick(options: FilePickRequest) -> Vec<PickedFile> {
    if !crate::terminal() {
        return pick_files(options).await;
    }
    let options = FileOptions {
        files: options,
        image: None,
    };
    FileRequest::send(&FILES, "giligili.pickFiles", options).await
}

pub fn pick_image(
    title: &'static str,
    request: PickRequest,
) -> impl Future<Output = Option<PickedFile>> {
    let native = (!crate::terminal()).then(|| nsh_core::element::pick_images(request));
    async move {
        if let Some(answer) = native {
            return answer.await.into_iter().next();
        }
        let files = FilePickRequest::default()
            .max_size(16 * 1024 * 1024)
            .filter(FileFilter::new(
                title,
                ["jpg", "jpeg", "png", "webp", "gif"],
            ));
        let options = FileOptions {
            files,
            image: Some(request),
        };
        FileRequest::send(&FILES, "giligili.pickFiles", options)
            .await
            .into_iter()
            .next()
    }
}

pub async fn paste(kind: Paste) -> Option<String> {
    if !crate::terminal() {
        return Some(clipboard_text().await);
    }
    PasteRequest::send(&PASTE, "giligili.pasteText", kind).await
}

pub(crate) async fn save_media(
    path: &Path,
    filename: &str,
    mime: &str,
    video: bool,
) -> Option<String> {
    let terminal = crate::terminal();
    let mut options = HostCallOptions::default();
    if terminal {
        options = options.timeout(Duration::ZERO);
    }
    let result = host_call_with(
        crate::host::SAVE_MEDIA,
        json!({
            "path": path.to_string_lossy(),
            "filename": filename,
            "mime": mime,
            "video": video,
        }),
        options,
    )
    .await
    .ok()?;
    match result {
        Value::Object(map) if map.get("ok").and_then(Value::as_bool) == Some(true) => {
            if let Some(message) = map
                .get("message")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                return Some(message.to_owned());
            }
        }
        Value::Bool(true) => {}
        _ => return None,
    }
    Some(if terminal {
        format!("已保存至下载目录：{filename}")
    } else if video {
        "实况照片已保存到相册".into()
    } else {
        "原图已保存到相册".into()
    })
}
