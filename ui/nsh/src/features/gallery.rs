use super::*;
use crate::stage::MediaStage;
use nsh_client::rich::{Picture, live_photo_source, thumbnail};
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use ui_nsh_widgets::gallery::{self, Lightbox, SaveKind};

static LIVE_PLAYBACK_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub(crate) struct Gallery {
    lightbox: Lightbox,
    tv: bool,
}

#[cfg(not(target_arch = "wasm32"))]
fn rotate_bitmap(
    url: String,
    turns: u8,
    done: Box<dyn FnOnce(Option<nsh_core::element::ImageSrc>)>,
) {
    spawn(async move {
        let result = nsh_core::element::blocking(move || {
            let bytes = nsh_core::image::loader::loader().encoded(&url)?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(64 << 20);
            let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes.bytes()))
                .with_guessed_format()
                .ok()?;
            reader.limits(limits);
            let image = reader.decode().ok()?;
            let image = if image.width().max(image.height()) > 2560 {
                image.thumbnail(2560, 2560)
            } else {
                image
            };
            let image = match turns {
                1 => image.rotate90(),
                2 => image.rotate180(),
                3 => image.rotate270(),
                _ => return None,
            };
            Some(image.into_rgba8())
        })
        .await
        .ok()
        .flatten();
        done(result.map(|image| {
            nsh_core::element::ImageSrc::rgba(image.width(), image.height(), image.into_raw())
        }));
    });
}

#[cfg(target_arch = "wasm32")]
fn rotate_bitmap(
    _url: String,
    _turns: u8,
    done: Box<dyn FnOnce(Option<nsh_core::element::ImageSrc>)>,
) {
    done(None);
}

impl Gallery {
    pub fn new(shell: Shell) -> Self {
        let mut lightbox = Lightbox::new(shell.tv, shell.keys, crate::kit::transition::overlay);
        if crate::terminal() {
            let visible = computed(move || lightbox.visible());
            effect(move || {
                if visible.get() {
                    shell.terminal_gallery.set(true);
                    cleanup(move || shell.terminal_gallery.set(false));
                }
            });
            lightbox = lightbox.terminal(shell.terminal_cell.get_untracked(), rotate_bitmap);
        }
        if shell.caps.media_export {
            let save_box = lightbox;
            lightbox = lightbox.on_save(move |picture, kind| {
                let pending = match kind {
                    SaveKind::Original => "正在保存原图…",
                    SaveKind::LivePhoto => "正在保存实况照片…",
                };
                let finish = save_box.begin_save(pending.into());
                let client = shell.client.get();
                let url = picture.url.clone();
                let motion = picture.motion.clone();
                spawn_in(shell.owner, async move {
                    let result = match kind {
                        SaveKind::Original => client.save_original_image(url).await,
                        SaveKind::LivePhoto => match motion {
                            Some(motion_url) => client.save_live_photo(motion_url).await,
                            None => Err(app_core::RequestError::Unavailable(
                                "当前图片不包含实况照片视频。".into(),
                            )),
                        },
                    };
                    match result {
                        Ok(saved) => {
                            let feedback = crate::kit::files::save_media(
                                &saved.path,
                                &saved.filename,
                                &saved.mime,
                                saved.is_video,
                            )
                            .await;
                            let label = if saved.is_video {
                                "实况照片"
                            } else {
                                "原图"
                            };
                            let feedback = match feedback {
                                Some(message) => message,
                                None if crate::terminal() => {
                                    format!("无法将{label}保存至下载目录，请检查权限与可用空间")
                                }
                                None if open_path(saved.path.clone()).await.is_ok() => {
                                    format!("已保存并打开{label}：{}", saved.filename)
                                }
                                None => format!("已保存{label}：{}", saved.filename),
                            };
                            finish(feedback);
                        }
                        Err(error) => {
                            finish(describe(&error));
                        }
                    }
                });
            });
        }
        let lightbox =
            lightbox.on_live(move |motion_url, muted, stop: Rc<dyn Fn(Option<String>)>| {
                let source = signal_with(Value::Null, SignalEquals::Never);
                let video_ref = element_ref();
                let playback_id = LIVE_PLAYBACK_ID.fetch_add(1, Ordering::Relaxed);
                let client = shell.client.get();
                let stop_load = stop.clone();
                let initial_muted = !crate::terminal() && muted.get_untracked();
                spawn(async move {
                    let built = client
                        .read(Priority::Interactive, move |app| {
                            Ok(live_photo_source(
                                app,
                                &motion_url,
                                playback_id,
                                initial_muted,
                            ))
                        })
                        .await;
                    match built {
                        Ok(Some(payload)) => source.set(payload),
                        _ => stop_load(Some("实况照片链接不可用".into())),
                    }
                });
                let stop_event = stop;
                MediaStage::new("gallery-live-video")
                    .auxiliary()
                    .handle(&video_ref)
                    .source(source)
                    .volume(move || json!(if muted.get() { 0. } else { 1. }))
                    .picture_fit(|| json!("contain"))
                    .danmaku(|| Value::Bool(false))
                    .subtitles(|| Value::Bool(false))
                    .on_event(move |event: &NativeEvent| match &*event.name {
                        "status" => {
                            if event.data.get("state").and_then(Value::as_str) == Some("ended") {
                                video_ref.command("seek", json!(0));
                                video_ref.command("play", Value::Null);
                            }
                        }
                        "error" => {
                            stop_event(Some("实况照片暂时无法播放".into()));
                        }
                        _ => {}
                    })
                    .build()
                    .size_full()
                    .into_element()
            });
        Self {
            lightbox,
            tv: shell.tv,
        }
    }

    pub fn show(self, pictures: Vec<Picture>, index: usize) {
        if self.tv {
            return;
        }
        let terminal_width = crate::terminal().then(|| {
            (window().width.0.max(320.) * pixel_ratio().max(crate::terminal_pixel_scale()))
                .round()
                .clamp(320., 1600.) as u16
        });
        self.lightbox.show(
            pictures
                .into_iter()
                .map(|p| {
                    let motion = p.motion();
                    let display =
                        terminal_width.and_then(|w| nsh_client::rich::width_thumbnail(&p.url, w));
                    gallery::Picture {
                        thumbnail: thumbnail(&p.url, 96),
                        display,
                        url: p.url,
                        size: p.size,
                        motion,
                    }
                })
                .collect(),
            index,
        );
    }
    pub fn visible(self) -> bool {
        self.lightbox.visible()
    }
    pub fn key(self, key: &str) -> bool {
        self.lightbox.key(key)
    }
    pub fn view(self) -> impl IntoElement {
        self.lightbox.view()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use nsh_core::platform::Os;
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use std::time::Duration;

    #[component]
    fn GalleryFixture() -> impl IntoElement {
        with_shell(|shell| {
            let gallery = Gallery::new(shell);
            let live_url = "https://i0.hdslb.com/bfs/new_dyn/live-test.jpg";
            let still_url = "https://i0.hdslb.com/bfs/new_dyn/still-test.jpg";
            nsh_client::rich::register_motion(
                live_url,
                &"https://i0.hdslb.com/bfs/new_dyn/live-test.mp4"
                    .parse()
                    .unwrap(),
            );
            gallery.show(
                vec![
                    Picture {
                        url: live_url.into(),
                        size: Some((800, 600)),
                    },
                    Picture {
                        url: still_url.into(),
                        size: Some((800, 600)),
                    },
                ],
                0,
            );
            view().size_full().child(gallery.view())
        })
    }

    #[test]
    fn gallery_shows_live_photo_controls_and_save_buttons_and_resets_on_page_switch()
    -> Result<(), String> {
        let private = crate::fixture_root();
        let root = windowed_root::<GalleryFixture>().capabilities_json(
            r#"{"host":["giligili.environment","giligili.getEnvironment","giligili.codecs","giligili.saveMedia"]}"#,
        );
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(420.),
            height: px(760.),
        };
        cfg.support_dir = Some(private.runtime());
        cfg.data_dir = Some(private.state());
        cfg.host
            .send(
                "giligili.environment",
                json!({
                    "tv": false,
                    "smallest_width_dp": 420,
                    "secure_storage": false,
                    "offline_replay": true,
                    "files": private.files(),
                    "cache": private.cache()
                }),
            )
            .map_err(|_| "launch")?;
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|e| e.to_string())?;
        ui.first_render()?;
        ui.wait_for_within("id:gallery-live-toggle", Duration::from_secs(5))?;

        assert!(ui.shows("实况"));
        assert!(ui.shows("保存原图"));
        assert!(ui.shows("保存实况照片"));
        assert!(ui.screen().id("id:gallery-live-player").is_err());

        ui.press("id:gallery-live-toggle")?;
        ui.wait_for_within("id:gallery-live-player", Duration::from_secs(2))?;
        assert!(ui.shows("静态图"));
        assert!(ui.screen().id("id:gallery-live-mute").is_ok());

        ui.press("id:gallery-live-mute")?;
        ui.press("id:gallery-live-toggle")?;
        assert!(ui.screen().id("id:gallery-live-player").is_err());
        assert!(ui.shows("实况"));

        ui.press("id:gallery-live-toggle")?;
        ui.wait_for_within("id:gallery-live-player", Duration::from_secs(2))?;
        ui.press("label:下一张")?;
        assert!(ui.screen().id("id:gallery-live-player").is_err());
        assert!(ui.screen().id("id:gallery-live-toggle").is_err());
        assert!(ui.screen().id("id:gallery-save-live").is_err());
        assert!(ui.screen().id("id:gallery-save-original").is_ok());
        Ok(())
    }
}
