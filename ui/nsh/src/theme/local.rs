use super::tokens;
use crate::Task;
use nsh_client::{
    Client,
    preferences::{
        Preferences,
        appearance::{Backdrop, Picture},
    },
};
use nsh_core::{
    ResizeMode,
    element::{FONT_SANS, ImageSrc, Tokens},
    prelude::*,
};

#[derive(Clone, Copy)]
struct Personal {
    font: Signal<String>,
    original: Stored<Tokens>,
    pending_font: Stored<Option<String>>,
    font_bytes: Stored<usize>,
    pending: Stored<Option<Picture>>,
    image: Signal<Option<ImageSrc>>,
    backdrop: Memo<Backdrop>,
    preview: Signal<Option<Backdrop>>,
    failed: Signal<bool>,
}

impl Personal {
    fn apply(self, family: Option<String>) {
        let mut base = self.original.get();
        if let Some(name) = family.as_ref() {
            base.set_font(FONT_SANS, name.as_str());
        }
        set_tokens(base);
        self.font.set(family.unwrap_or_else(|| "系统默认".into()));
    }

    async fn register(self, bytes: Vec<u8>) -> Result<String, &'static str> {
        let size = self.font_bytes.get().saturating_add(bytes.len());
        if size > 72 * 1024 * 1024 {
            return Err("本次已导入多个字体，请重启后再试。");
        }
        let family = register_font(bytes)
            .await
            .map_err(|_| "无法使用此字体，请选择其他文件。")?;
        self.font_bytes.replace(size);
        Ok(family)
    }
}

pub(crate) fn install(client: Client, prefs: Signal<Preferences>) {
    let preview = signal(None);
    let personal = Personal {
        font: signal("系统默认".into()),
        original: stored((*nsh_core::element::tokens()).clone()),
        pending_font: stored(None),
        font_bytes: stored(0),
        pending: stored(None),
        image: signal(None),
        preview,
        backdrop: computed(move || {
            preview
                .get()
                .unwrap_or_else(|| prefs.with(|p| p.appearance.backdrop))
        }),
        failed: signal(false),
    };
    provide_context(personal);
    let font_task = Task::new();
    let font = computed(move || prefs.with(|p| p.visuals.font()));
    let fonts = client.clone();
    effect(move || {
        font_task.cancel();
        if let Some(slot) = font.get() {
            if let Some(name) = personal.pending_font.replace(None) {
                personal.apply(Some(name));
                return;
            }
            let client = fonts.clone();
            personal.font.set("正在加载…".into());
            font_task.start(async move {
                let family = match client.font_bytes(slot).await {
                    Ok(data) => personal.register(data).await.ok(),
                    Err(_) => None,
                };
                let failed = family.is_none();
                personal.apply(family);
                if failed {
                    personal.font.set("加载失败，使用系统字体".into());
                }
            });
        } else if personal.font.get_untracked() != "系统默认" {
            personal.apply(None);
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    let terminal = crate::terminal().then(|| terminal_wallpaper(personal, prefs));
    let show = move |picture: Option<Picture>| {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(input) = terminal {
            input.set(picture.and_then(|image| {
                image::RgbaImage::from_raw(image.width, image.height, image.pixels)
                    .map(std::sync::Arc::new)
            }));
            return;
        }
        personal.image.set(picture.map(source));
    };
    let read = Task::new();
    let wallpaper = computed(move || prefs.with(|p| p.visuals.wallpaper()));
    effect(move || {
        read.cancel();
        personal.failed.set(false);
        let Some(slot) = wallpaper.get() else {
            show(None);
            return;
        };
        if let Some(next) = personal.pending.replace(None) {
            show(Some(next));
            return;
        }
        let client = client.clone();
        read.start(async move {
            match client.wallpaper(slot).await {
                Ok(picture) => show(Some(picture)),
                Err(_) => {
                    show(None);
                    personal.failed.set(true);
                }
            }
        });
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn terminal_wallpaper(
    personal: Personal,
    prefs: Signal<Preferences>,
) -> Signal<Option<std::sync::Arc<image::RgbaImage>>> {
    let tint = computed(move || {
        prefs.with(|p| {
            let a = p.appearance;
            a.palette(a.active_seed(p.visuals), super::dark_for(a.mode))
                .base
                .background
        })
    });
    let original = signal_with(
        None::<std::sync::Arc<image::RgbaImage>>,
        SignalEquals::Never,
    );
    let render = Task::new();
    effect(move || {
        render.cancel();
        let Some(image) = original.get() else {
            personal.image.set(None);
            return;
        };
        let Backdrop { blur, mask, .. } = personal.backdrop.get();
        let [_, r, g, b] = tint.get().to_be_bytes();
        let color = [r, g, b];
        render.start(async move {
            timer(std::time::Duration::from_millis(80)).await;
            let processed = nsh_core::element::blocking(move || {
                let max = image.width().max(image.height());
                let scale = if blur > 0 { 480 } else { 1440 };
                let mut out = if max > scale {
                    image::imageops::thumbnail(
                        &*image,
                        (image.width() * scale / max).max(1),
                        (image.height() * scale / max).max(1),
                    )
                } else {
                    (*image).clone()
                };
                if blur > 0 {
                    let radius = f32::from(blur) * out.width().max(out.height()) as f32 / 1024.;
                    out = image::imageops::fast_blur(&out, radius);
                }
                for pixel in out.pixels_mut() {
                    let shown = (100 - u32::from(mask.min(100))) * u32::from(pixel[3]);
                    for (value, base) in pixel.0[..3].iter_mut().zip(color) {
                        *value = ((u32::from(*value) * shown + u32::from(base) * (25500 - shown))
                            / 25500) as u8;
                    }
                    pixel[3] = 255;
                }
                out
            })
            .await;
            if let Ok(image) = processed {
                personal.image.set(Some(ImageSrc::rgba(
                    image.width(),
                    image.height(),
                    image.into_raw(),
                )));
            } else {
                personal.failed.set(true);
            }
        });
    });
    original
}

fn source(picture: Picture) -> ImageSrc {
    ImageSrc::rgba(picture.width, picture.height, picture.pixels)
}

pub(crate) async fn register(data: Vec<u8>) -> Result<String, &'static str> {
    let personal = use_context::<Personal>().ok_or("当前无法导入字体")?;
    personal.register(data).await
}

pub(crate) fn prepare_font(name: String) {
    if let Some(personal) = use_context::<Personal>() {
        personal.pending_font.replace(Some(name));
    }
}

pub(crate) fn prepare_wallpaper(picture: Picture) {
    if let Some(personal) = use_context::<Personal>() {
        personal.pending.replace(Some(picture));
    }
}

pub(crate) fn font_name() -> String {
    use_context::<Personal>().map_or_else(|| "系统默认".into(), |p| p.font.get())
}

pub(crate) fn wallpaper_error() -> bool {
    use_context::<Personal>().is_some_and(|p| p.failed.get())
}

pub(crate) fn preview_backdrop(value: Backdrop) {
    if let Some(p) = use_context::<Personal>() {
        p.preview.set(Some(value));
        cleanup(move || p.preview.set(None));
    }
}

pub(crate) fn backdrop() -> Option<Backdrop> {
    let p = use_context::<Personal>()?;
    p.image.with(Option::is_some).then(|| p.backdrop.get())
}

pub(crate) fn thumbnail() -> impl IntoElement {
    let active = use_context::<Personal>();
    dynamic(move || {
        Some(
            view()
                .w(px(52.))
                .h(px(32.))
                .rounded(px(6.))
                .overflow_hidden()
                .child(
                    image(active?.image.get()?)
                        .size_full()
                        .object_fit(ResizeMode::Cover),
                ),
        )
    })
}

pub(crate) fn wallpaper() -> impl IntoElement {
    wallpaper_hidden(|| false)
}

pub(crate) fn wallpaper_hidden(hidden: impl Fn() -> bool + Copy + 'static) -> impl IntoElement {
    let active = use_context::<Personal>();
    let blur = computed(move || active.map_or(0, |p| p.backdrop.get().blur));
    dynamic(move || {
        let p = active?;
        let src = p.image.get()?;
        let blur = blur.get();
        let terminal = crate::terminal();
        Some(
            view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .accessibility_elements_hidden(true)
                .style_when(hidden, |s| s.invisible())
                .overflow_hidden()
                .child(
                    image(src)
                        .test_id("wallpaper-image")
                        .size_full()
                        .object_fit(ResizeMode::Cover)
                        .blur_radius(px(if terminal { 0. } else { f32::from(blur) }))
                        .fade_duration(0.),
                )
                .child(
                    view()
                        .absolute()
                        .inset_0()
                        .bg(move || {
                            if terminal {
                                tokens::transparent()
                            } else {
                                tokens::BG
                                    .rgba()
                                    .opacity(f32::from(p.backdrop.get().mask) / 100.)
                            }
                        })
                        .test_id("wallpaper-mask"),
                ),
        )
    })
}
