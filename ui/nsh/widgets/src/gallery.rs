use crate::icons::{DOWNLOAD, MUTE, PAUSE, PLAY, SOUND, icon};
use crate::tokens::{self, ACCENT, MUTED};
#[path = "gallery_controls.rs"]
mod controls;
use controls::*;
use nsh_core::{ResizeMode, TouchEvent, TouchPhase, element::ImageSrc, prelude::*};
use std::rc::Rc;

#[path = "gallery_camera.rs"]
mod camera;
#[rustfmt::skip]
#[path = "../../../../shared/ui-model/src/gallery.rs"]
mod geometry;
use camera::{Camera, decode_size};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub url: String,
    pub display: Option<String>,
    pub size: Option<(u32, u32)>,
    pub thumbnail: Option<String>,
    pub motion: Option<String>,
}

impl Picture {
    fn display_url(&self) -> &str {
        self.display.as_deref().unwrap_or(&self.url)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    Original,
    LivePhoto,
}

const KITTY_CELL_LIMIT: f32 = 296.;

type Rotate = fn(String, u8, Box<dyn FnOnce(Option<ImageSrc>)>);

#[derive(Clone, Copy)]
struct Terminal {
    rotate: Rotate,
    aspect: f32,
    natural: Stored<[f32; 2]>,
    turns: Stored<u8>,
    source: Signal<Option<ImageSrc>>,
}

type SaveCallback = Rc<dyn Fn(Picture, SaveKind)>;
type LiveRenderer = Rc<dyn Fn(String, Signal<bool>, Rc<dyn Fn(Option<String>)>) -> AnyElement>;

fn label(s: impl IntoReactive<SharedString>, size: f32, color: impl Into<tokens::Tone>) -> Text {
    text(s)
        .text_size(px(size))
        .text_color(color.into())
        .number_of_lines(1)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageLoadState {
    Loading,
    Ready,
    Failed,
}

impl ImageLoadState {
    fn is_ready(self) -> bool {
        matches!(self, Self::Ready)
    }

    fn is_failed(self) -> bool {
        matches!(self, Self::Failed)
    }
}

#[derive(Clone, Copy)]
enum TouchGesture {
    Idle,
    OneFinger {
        origin: Camera,
        start: [f32; 2],
        moved: bool,
        can_turn: bool,
    },
    Pinch {
        origin: Camera,
        center: [f32; 2],
        distance: f32,
        moved: bool,
    },
}

#[derive(Clone, Copy)]
pub struct Lightbox {
    tv: bool,
    keys: Signal<bool>,
    overlay: fn() -> View,
    pictures: Stored<Vec<Picture>>,
    index: Signal<Option<usize>>,
    camera: Signal<Camera>,
    gesture: Stored<TouchGesture>,
    load: Signal<ImageLoadState>,
    chrome: Signal<bool>,
    generation: Stored<u64>,
    live_playing: Signal<bool>,
    live_muted: Signal<bool>,
    save_busy: Signal<bool>,
    save_status: Signal<Option<String>>,
    on_save: Stored<Option<SaveCallback>>,
    live_renderer: Stored<Option<LiveRenderer>>,
    terminal: Option<Terminal>,
}

impl Lightbox {
    pub fn new(tv: bool, keys: Signal<bool>, overlay: fn() -> View) -> Self {
        Self {
            tv,
            keys,
            overlay,
            pictures: stored(vec![]),
            index: signal_with(None, SignalEquals::Never),
            camera: signal(Camera::default()),
            gesture: stored(TouchGesture::Idle),
            load: signal(ImageLoadState::Loading),
            chrome: signal(true),
            generation: stored(0),
            live_playing: signal(false),
            live_muted: signal(true),
            save_busy: signal(false),
            save_status: signal(None),
            on_save: stored(None),
            live_renderer: stored(None),
            terminal: None,
        }
    }

    pub fn terminal(mut self, pixels: Option<[u32; 2]>, rotate: Rotate) -> Self {
        let aspect = match (pixels, nsh_core::element::cell_size()) {
            (Some([w, h]), Some(cell)) if w > 0 && h > 0 => {
                (h as f32 * cell.width.0) / (w as f32 * cell.height.0)
            }
            _ => 1.,
        };
        self.terminal = Some(Terminal {
            rotate,
            aspect,
            natural: stored([1.; 2]),
            turns: stored(0),
            source: signal(None),
        });
        self
    }

    pub fn on_save(self, callback: impl Fn(Picture, SaveKind) + 'static) -> Self {
        self.on_save.replace(Some(Rc::new(callback)));
        self
    }

    pub fn on_live(
        self,
        renderer: impl Fn(String, Signal<bool>, Rc<dyn Fn(Option<String>)>) -> AnyElement + 'static,
    ) -> Self {
        self.live_renderer.replace(Some(Rc::new(renderer)));
        self
    }

    pub fn begin_save(self, status: String) -> impl FnOnce(String) {
        let generation = self.generation.get();
        self.save_busy.set(true);
        self.save_status.set(Some(status));
        move |message| {
            if self.save_busy.try_set(false) && self.generation.get() == generation {
                self.save_status.set(Some(message));
            }
        }
    }

    pub fn show(self, pictures: Vec<Picture>, index: usize) {
        if index >= pictures.len() {
            return;
        }
        self.chrome.set(true);
        self.pictures.replace(pictures);
        self.present(Some(index));
    }

    pub fn visible(self) -> bool {
        self.index.with(Option::is_some)
    }

    fn present(self, index: Option<usize>) {
        if let Some(terminal) = self.terminal {
            terminal.turns.replace(0);
            terminal.source.set(None);
        }
        self.gesture.replace(TouchGesture::Idle);
        self.load.set(ImageLoadState::Loading);
        self.live_playing.set(false);
        self.save_status.set(None);
        self.camera.update(|at| {
            let viewport = at.view;
            *at = Camera::default();
            at.resize(viewport);
        });
        self.generation
            .replace(self.generation.get().wrapping_add(1));
        self.index.set(index);
    }

    fn close(self) {
        self.present(None);
        self.pictures.replace(vec![]);
    }

    fn toggle_live(self) {
        let Some(index) = self.index.get_untracked() else {
            return;
        };
        let has_motion = self
            .pictures
            .with(|pics| pics.get(index).and_then(|p| p.motion.as_ref()).is_some());
        if !has_motion {
            return;
        }
        self.save_status.set(None);
        self.live_playing.update(|playing| *playing = !*playing);
    }

    fn adjust_camera(self, change: impl FnOnce(&mut Camera)) {
        self.camera.update(|at| {
            let previous = *at;
            change(at);
            if let Some(terminal) = self.terminal
                && let Some(cell) = nsh_core::element::cell_size()
                && self.load.get_untracked().is_ready()
            {
                let size = terminal.natural.get();
                let max_scale =
                    KITTY_CELL_LIMIT * (cell.width.0 / size[0]).min(cell.height.0 / size[1]);
                let next = at.scale(size);
                if next > max_scale * 1.0001 {
                    if at.view == previous.view && previous.scale(size) >= max_scale * 0.9999 {
                        *at = previous;
                    } else {
                        at.zoom_by(max_scale / next, at.view.map(|v| v * 0.5));
                    }
                }
            }
        });
    }

    fn dispatch(self, action: Action) {
        let Some(index) = self.index.get_untracked() else {
            return;
        };
        if let Some(next) = self.pictures.with(|p| action.destination(index, p.len())) {
            self.present(Some(next));
            return;
        }
        let ready = self.load.get_untracked().is_ready();
        match action {
            Action::Close => self.close(),
            Action::Fit => self.toggle(None),
            Action::Rotate if ready => {
                self.live_playing.set(false);
                self.gesture.replace(TouchGesture::Idle);
                if let Some(terminal) = self.terminal {
                    self.rotate(terminal, index);
                } else {
                    self.camera.update(Camera::rotate);
                }
            }
            Action::Smaller | Action::Larger if ready => {
                self.live_playing.set(false);
                self.gesture.replace(TouchGesture::Idle);
                self.adjust_camera(|at| {
                    at.zoom_by(
                        if action == Action::Smaller { 0.8 } else { 1.25 },
                        at.view.map(|v| v / 2.),
                    )
                });
            }
            _ => {}
        }
    }

    fn rotate(self, terminal: Terminal, index: usize) {
        let Some(url) = self
            .pictures
            .with(|all| all.get(index).map(|p| p.display_url().to_owned()))
        else {
            return;
        };
        let generation = self.generation.get();
        let turns = (terminal.turns.get() + 1) % 4;
        self.load.set(ImageLoadState::Loading);
        self.save_status.set(None);
        if turns == 0 {
            terminal.turns.replace(0);
            terminal.source.set(None);
            return;
        }
        (terminal.rotate)(
            url,
            turns,
            Box::new(move |source| {
                if self.generation.get() != generation {
                    return;
                }
                if let Some(source) = source {
                    terminal.turns.replace(turns);
                    terminal.source.set(Some(source));
                } else {
                    self.load.set(ImageLoadState::Ready);
                    self.save_status
                        .set(Some("原图过大或缓存已清除，无法旋转".into()));
                }
            }),
        );
    }

    fn toggle(self, anchor: Option<[f32; 2]>) {
        if self.live_playing.get_untracked() {
            self.live_playing.set(false);
            return;
        }
        match self.load.get_untracked() {
            ImageLoadState::Failed => self.present(self.index.get_untracked()),
            ImageLoadState::Ready => self.adjust_camera(|at| {
                if self.terminal.is_none()
                    || anchor.is_some()
                    || !at.can_turn()
                    || at.thumb().is_some()
                {
                    at.toggle(anchor);
                }
            }),
            ImageLoadState::Loading => {}
        }
    }

    pub fn key(self, key: &str) -> bool {
        if self.index.get_untracked().is_none() {
            return false;
        }
        if let Some(action) = Action::key(key) {
            self.dispatch(action);
            return true;
        }
        let ready = self.load.get_untracked().is_ready();
        match key {
            "left" | "right"
                if self.terminal.is_some() || !ready || self.camera.get_untracked().can_turn() =>
            {
                self.dispatch(if key == "left" {
                    Action::Previous
                } else {
                    Action::Next
                });
            }
            "left" | "right" | "up" | "down" if ready => {
                self.adjust_camera(|at| at.direction(key));
            }
            _ => {}
        }
        true
    }

    fn wheel(self, event: &WheelEvent) {
        if !self.load.get_untracked().is_ready() || self.live_playing.get_untracked() {
            return;
        }
        let zoom = event.modifiers.ctrl || event.modifiers.cmd;
        if !zoom && event.modifiers != Default::default() {
            return;
        }
        let (dx, dy) = event.delta.xy();
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let points = if event.delta.precise() { 1. } else { 24. };
        self.keys.set(false);
        self.gesture.replace(TouchGesture::Idle);
        self.adjust_camera(|at| {
            if !zoom && ((self.terminal.is_none() && at.reading()) || dx.abs() > dy.abs()) {
                at.pan([-dx * points, -dy * points]);
            } else if dy != 0. {
                at.zoom_by(
                    geometry::wheel_factor(-dy * points),
                    [event.position.x.0, event.position.y.0],
                );
            }
        });
    }

    fn touch(self, event: &TouchEvent) {
        if event.phase == TouchPhase::Cancel || event.points.len() > 2 || event.points.is_empty() {
            self.gesture.replace(TouchGesture::Idle);
            return;
        }
        let ready = self.load.get_untracked().is_ready() && !self.live_playing.get_untracked();
        let origin = self.camera.get_untracked();
        if event.phase == TouchPhase::Start {
            self.keys.set(false);
            let next = match event.points.as_slice() {
                [first] => TouchGesture::OneFinger {
                    origin,
                    start: [first.location.x.0, first.location.y.0],
                    moved: false,
                    can_turn: !ready || origin.can_turn(),
                },
                [first, second] => {
                    let (x, y) = (first.location.x.0, first.location.y.0);
                    let (u, v) = (second.location.x.0, second.location.y.0);
                    TouchGesture::Pinch {
                        origin,
                        center: [(x + u) * 0.5, (y + v) * 0.5],
                        distance: (u - x).hypot(v - y).max(1.),
                        moved: false,
                    }
                }
                _ => TouchGesture::Idle,
            };
            self.gesture.replace(next);
            return;
        }
        let gesture = self.gesture.get();
        if event.phase == TouchPhase::End {
            let next = event
                .points
                .iter()
                .find(|p| !p.changed)
                .map_or(TouchGesture::Idle, |p| TouchGesture::OneFinger {
                    origin,
                    start: [p.location.x.0, p.location.y.0],
                    moved: true,
                    can_turn: false,
                });
            self.gesture.replace(next);
            if let (
                TouchGesture::OneFinger {
                    start,
                    can_turn: true,
                    ..
                },
                [first],
            ) = (gesture, event.points.as_slice())
            {
                let dx = first.location.x.0 - start[0];
                let dy = first.location.y.0 - start[1];
                if dx.abs() > 55. && dx.abs() > dy.abs() * 1.2 {
                    self.dispatch(if dx > 0. {
                        Action::Previous
                    } else {
                        Action::Next
                    });
                }
            }
            return;
        }
        if !ready {
            return;
        }
        match (gesture, event.points.as_slice()) {
            (
                TouchGesture::OneFinger {
                    origin,
                    start,
                    moved,
                    can_turn,
                },
                [first],
            ) => {
                let dx = first.location.x.0 - start[0];
                let dy = first.location.y.0 - start[1];
                if !moved && dx.abs().max(dy.abs()) < 3. {
                    return;
                }
                self.gesture.replace(TouchGesture::OneFinger {
                    origin,
                    start,
                    moved: true,
                    can_turn,
                });
                let mut at = origin;
                at.pan([dx, dy]);
                self.camera.set(at);
            }
            (
                TouchGesture::Pinch {
                    origin,
                    center,
                    distance,
                    moved,
                },
                [first, second],
            ) => {
                let (x, y) = (first.location.x.0, first.location.y.0);
                let (u, v) = (second.location.x.0, second.location.y.0);
                let cur_center = [(x + u) * 0.5, (y + v) * 0.5];
                let cur_distance = (u - x).hypot(v - y).max(1.);
                let dx = cur_center[0] - center[0];
                let dy = cur_center[1] - center[1];
                if !moved && dx.abs().max(dy.abs()).max((distance - cur_distance).abs()) < 3. {
                    return;
                }
                self.gesture.replace(TouchGesture::Pinch {
                    origin,
                    center,
                    distance,
                    moved: true,
                });
                let mut at = origin;
                at.zoom_by(cur_distance / distance, center);
                at.pan([dx, dy]);
                self.camera.set(at);
            }
            (
                TouchGesture::Idle | TouchGesture::OneFinger { .. } | TouchGesture::Pinch { .. },
                _,
            ) => {}
        }
    }

    fn picture(self, index: usize, picture: Picture) -> impl IntoElement {
        let generation = self.generation.get();
        let density = pixel_ratio().max(0.5);
        let hint = picture.size.filter(|(w, h)| *w > 0 && *h > 0);
        let initial = hint.map_or_else(
            || [window().width.0, window().height.0],
            |(w, h)| decode_size([w as f32, h as f32], density),
        );
        let layout = signal(initial);
        let terminal = self.terminal;
        let original = ImageSrc::from(picture.display_url().to_owned());
        let photo = match terminal {
            Some(t) => image(move || t.source.get().unwrap_or_else(|| original.clone()))
                .object_fit(ResizeMode::Stretch)
                .fade_duration(0_f32),
            None => image(original)
                .w(move || px(layout.get()[0]))
                .h(move || px(layout.get()[1]))
                .object_fit(if hint.is_some() {
                    ResizeMode::Cover
                } else {
                    ResizeMode::Contain
                })
                .when(crate::is_terminal(), |v| v.fade_duration(0_f32)),
        }
        .test_id("gallery-photo")
        .flex_none()
        .on_load(move |size: &Size<DevicePixels>| {
            if self.generation.get() != generation || self.index.get_untracked() != Some(index) {
                return;
            }
            let mut native = [size.width.0.max(1) as f32, size.height.0.max(1) as f32];
            if let Some(t) = terminal {
                native[0] *= t.aspect;
                t.natural.replace(native);
            }
            layout.set(decode_size(native, density));
            self.camera.update(|at| {
                at.photo(native, density);
                if terminal.is_some() && at.reading() {
                    at.toggle(None);
                }
            });
            self.gesture.replace(TouchGesture::Idle);
            self.load.set(ImageLoadState::Ready);
        })
        .on_error(move |_: &str| {
            if self.generation.get() == generation && self.index.get_untracked() == Some(index) {
                self.load.set(ImageLoadState::Failed);
            }
        });
        if terminal.is_some() {
            let dimensions = computed(move || {
                let at = self.camera.get();
                if !self.load.get().is_ready() {
                    return at.view;
                }
                let size = layout.get();
                let scale = at.scale(size);
                size.map(|axis| (axis * scale).max(1.))
            });
            let origin = move |axis: usize| {
                let at = self.camera.get();
                px((at.view[axis] - dimensions.get()[axis]) * 0.5 + at.offset[axis])
            };
            return photo
                .absolute()
                .opacity(move || {
                    if self.load.get().is_ready() {
                        1_f32
                    } else {
                        0.
                    }
                })
                .w(move || px(dimensions.get()[0]))
                .h(move || px(dimensions.get()[1]))
                .left(move || origin(0))
                .top(move || origin(1));
        }
        photo
            .rotate(move || deg(self.camera.get().degrees()))
            .scale(move || {
                if self.load.get().is_ready() {
                    self.camera.get().scale(layout.get())
                } else {
                    1.
                }
            })
            .translate_x(move || px(self.camera.get().offset[0]))
            .translate_y(move || px(self.camera.get().offset[1]))
    }

    fn stage(self, index: usize, picture: Picture) -> View {
        let thumb = computed(move || {
            (!self.live_playing.get() && self.load.get().is_ready())
                .then(|| self.camera.get().thumb())
                .flatten()
        });
        let motion = picture.motion.clone();
        let generation = self.generation.get();
        view()
            .test_id("gallery-stage")
            .flex_1()
            .overflow_hidden()
            .items_center()
            .justify_center()
            .on_layout(move |bounds: &Bounds<Points>| {
                let viewport = [bounds.size.width.0, bounds.size.height.0];
                if self.camera.get_untracked().view != viewport {
                    self.gesture.replace(TouchGesture::Idle);
                    self.adjust_camera(|at| at.resize(viewport));
                }
            })
            .pointer_events(PointerEvents::BoxOnly)
            .on_touch(move |event: &TouchEvent| self.touch(event))
            .on_wheel(move |event: &WheelEvent| self.wheel(event))
            .on_press(move |e: &PressEvent| {
                if e.clicks == 1 && !self.tv {
                    self.chrome.update(|v| *v = !*v);
                } else if e.clicks == 2 {
                    if self.terminal.is_some() {
                        self.chrome.update(|v| *v = !*v);
                    }
                    self.toggle(Some([e.position.x.0, e.position.y.0]));
                }
            })
            .child(self.picture(index, picture))
            .child(dynamic(move || {
                let motion_url = motion.as_ref()?;
                if !self.live_playing.get() {
                    return None;
                }
                let renderer = self.live_renderer.get()?;
                let stop: Rc<dyn Fn(Option<String>)> = Rc::new(move |message| {
                    if self.generation.get() == generation
                        && self.index.get_untracked() == Some(index)
                    {
                        self.live_playing.set(false);
                        if let Some(msg) = message {
                            self.save_status.set(Some(msg));
                        }
                    }
                });
                Some(
                    view()
                        .test_id("gallery-live-player")
                        .absolute()
                        .inset_0()
                        .pointer_events(PointerEvents::None)
                        .child(renderer(motion_url.clone(), self.live_muted, stop)),
                )
            }))
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .pointer_events(PointerEvents::None)
                    .items_center()
                    .justify_center()
                    .child(dynamic(move || {
                        if self.live_playing.get() {
                            return None;
                        }
                        match self.load.get() {
                            ImageLoadState::Loading => Some(label("正在载入图片", 17., MUTED)),
                            ImageLoadState::Failed => Some(label("图片暂时无法显示", 17., MUTED)),
                            ImageLoadState::Ready => None,
                        }
                    }))
                    .child(when(
                        move || thumb.get().is_some(),
                        move || {
                            view()
                                .test_id("gallery-scroll")
                                .absolute()
                                .top_0()
                                .right(px(4.))
                                .w(px(if self.tv { 5. } else { 3. }))
                                .h(move || px(thumb.get().map_or(0., |v| v.height)))
                                .translate_y(move || px(thumb.get().map_or(0., |v| v.top)))
                                .rounded(px(3.))
                                .bg(rgb(0xffffff).opacity(0.65))
                        },
                    )),
            )
    }

    fn terminal_view(self, index: usize, count: usize, picture: Picture) -> View {
        let cell = nsh_core::element::cell_size().unwrap_or(Size::new(px(8.), px(16.)));
        let button = move |title: &'static str, caption: Text| {
            view()
                .role(AccessibilityRole::Button)
                .label(title)
                .tooltip(crate::controls::icon_hint(title))
                .flex_none()
                .px(cell.width)
                .items_center()
                .justify_center()
                .hover(|v| v.bg(tokens::HOVER))
                .active(|v| v.bg(tokens::SELECTION))
                .child(caption.number_of_lines(1))
        };
        let control = move |action: Action, caption: &'static str| {
            let enabled = !matches!(action, Action::Previous | Action::Next)
                || action.destination(index, count).is_some();
            button(
                action.title(),
                text(caption).text_color(if enabled { tokens::INK } else { MUTED }),
            )
            .disabled(!enabled)
            .on_press(move || self.dispatch(action))
        };
        let save = picture.clone();
        let motion = picture.motion.is_some();
        let export = move |kind, title, id| {
            let picture = save.clone();
            button(title, text(title).text_color(ACCENT))
                .test_id(id)
                .disabled(move || self.save_busy.get())
                .on_press(move || {
                    if let Some(cb) = self.on_save.get()
                        && !self.save_busy.get_untracked()
                    {
                        cb(picture.clone(), kind);
                    }
                })
        };
        (self.overlay)()
            .test_id("gallery")
            .absolute()
            .inset_0()
            .bg(tokens::BG)
            .child(when(self.chrome, move || {
                let mut row = view()
                    .flex_none()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .bg(tokens::CHROME)
                    .child(control(Action::Close, "关闭"))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .child(control(Action::Previous, "‹ 上一张"))
                            .child(counter(index, count, 14.))
                            .child(control(Action::Next, "下一张 ›")),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .child(control(Action::Smaller, "缩小"))
                            .child(
                                button(
                                    "适应窗口",
                                    text(move || match self.load.get() {
                                        ImageLoadState::Loading => "加载中",
                                        ImageLoadState::Failed => "重试",
                                        ImageLoadState::Ready => "适应",
                                    })
                                    .text_color(ACCENT),
                                )
                                .on_press(move || {
                                    self.live_playing.set(false);
                                    self.toggle(None);
                                }),
                            )
                            .child(control(Action::Larger, "放大"))
                            .child(control(Action::Rotate, "旋转")),
                    );
                if motion {
                    row = row
                        .child(
                            button(
                                "切换实况照片",
                                text(move || {
                                    if self.live_playing.get() {
                                        "静态图"
                                    } else {
                                        "实况"
                                    }
                                }),
                            )
                            .test_id("gallery-live-toggle")
                            .on_press(move || self.toggle_live()),
                        )
                        .child(when(self.live_playing, move || {
                            button(
                                "切换静音",
                                text(move || {
                                    if self.live_muted.get() {
                                        "开声音"
                                    } else {
                                        "静音"
                                    }
                                }),
                            )
                            .test_id("gallery-live-mute")
                            .on_press(move || self.live_muted.update(|v| *v = !*v))
                        }));
                }
                if self.on_save.with(|cb| cb.is_some()) {
                    row = row.child(export(
                        SaveKind::Original,
                        "保存原图",
                        "gallery-save-original",
                    ));
                    if motion {
                        row = row.child(export(
                            SaveKind::LivePhoto,
                            "保存实况照片",
                            "gallery-save-live",
                        ));
                    }
                }
                row
            }))
            .child(
                self.stage(index, picture)
                    .bg(rgb(tokens::player::SCRIM))
                    .w_full()
                    .max_w(cell.width * KITTY_CELL_LIMIT)
                    .max_h(cell.height * KITTY_CELL_LIMIT)
                    .self_center(),
            )
            .child(dynamic(move || {
                let status = self.save_status.get()?;
                Some(
                    view()
                        .test_id("gallery-save-status")
                        .items_center()
                        .on_press(move || self.save_status.set(None))
                        .child(label(status, 14., ACCENT)),
                )
            }))
            .child(when(
                move || count > 1 && self.chrome.get(),
                move || {
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .bg(tokens::CHROME)
                        .gap(cell.width)
                        .children(strip_range(index, count).map(|i| {
                            let source = self
                                .pictures
                                .with(|pictures| pictures.get(i).and_then(|p| p.thumbnail.clone()));
                            let selected = i == index;
                            view()
                                .role(AccessibilityRole::Button)
                                .accessibility_state(crate::controls::selection(selected))
                                .flex_row()
                                .items_center()
                                .flex_none()
                                .hover(|v| v.bg(tokens::HOVER))
                                .when(selected, |v| v.bg(tokens::SELECTION))
                                .on_press(move || self.dispatch(Action::Select(i)))
                                .child(view().px(cell.width).child(label(
                                    (i + 1).to_string(),
                                    14.,
                                    if selected { ACCENT } else { MUTED },
                                )))
                                .child(source.map(|src| {
                                    image(src)
                                        .w(cell.width * 6.)
                                        .h(cell.height * 3.)
                                        .object_fit(ResizeMode::Cover)
                                        .when(crate::is_terminal(), |v| v.fade_duration(0_f32))
                                }))
                        }))
                },
            ))
    }

    pub fn view(self) -> impl IntoElement {
        dynamic(move || {
            let index = self.index.get()?;
            let (picture, count) = self
                .pictures
                .with(|pics| (pics.get(index).cloned(), pics.len()));
            let picture = picture?;
            if self.terminal.is_some() {
                return Some(self.terminal_view(index, count, picture));
            }
            let has_motion = picture.motion.is_some();
            let has_live_player = has_motion && self.live_renderer.with(|r| r.is_some());
            let save_cb = self.on_save.get();
            let save_picture = picture.clone();
            let tv = self.tv;
            Some(
                if tv { view() } else { (self.overlay)() }
                    .test_id("gallery")
                    .absolute()
                    .inset_0()
                    .bg(rgb(0x040506))
                    .pt(move || safe_area().top)
                    .pb(move || safe_area().bottom)
                    .pl(move || safe_area().left)
                    .pr(move || safe_area().right)
                    .child(self.stage(index, picture))
                    .child(when(self.chrome, move || {
                        let save_cb = save_cb.clone();
                        let save_picture = save_picture.clone();
                        let control = move |action: Action| {
                            tool(action, 46.)
                                .role(AccessibilityRole::Button)
                                .label(action.title())
                                .on_press(move || self.dispatch(action))
                                .active(|v| v.opacity(0.55))
                        };
                        let strip = (count > 1).then(|| {
                            thumbnail_strip(index, count, move |i| {
                                let source = self.pictures.with(|pictures| {
                                    pictures.get(i).and_then(|p| p.thumbnail.clone())
                                });
                                view()
                                    .size_full()
                                    .role(AccessibilityRole::Button)
                                    .label(format!("查看第 {} 张图片", i + 1))
                                    .accessibility_state(move || {
                                        crate::controls::selection(i == index)
                                    })
                                    .on_press(move || self.dispatch(Action::Select(i)))
                                    .child(source.map(|src| {
                                        image(src)
                                            .size_full()
                                            .object_fit(ResizeMode::Cover)
                                            .when(crate::is_terminal(), |v| v.fade_duration(0_f32))
                                    }))
                            })
                        });
                        let export_bar =
                            (!tv).then(|| {
                                let cb = save_cb.clone()?;
                                let orig_cb = cb.clone();
                                let orig_pic = save_picture.clone();
                                let live_cb = cb;
                                let live_pic = save_picture.clone();
                                let pill =
                                    move |id: &'static str,
                                          title: &'static str,
                                          press: Rc<dyn Fn()>| {
                                        view()
                                            .test_id(id)
                                            .role(AccessibilityRole::Button)
                                            .label(title)
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.))
                                            .h(px(34.))
                                            .hit_slop(crate::controls::touch_insets_for_height(
                                                34.,
                                                Some(0.),
                                            ))
                                            .px(px(tokens::space::MD))
                                            .rounded_full()
                                            .bg(rgb(tokens::player::SCRIM)
                                                .opacity(tokens::player::COVER_ICON_BG_ALPHA))
                                            .active(|v| v.opacity(0.7))
                                            .disabled(move || self.save_busy.get())
                                            .opacity(move || {
                                                if self.save_busy.get() { 0.55_f32 } else { 1. }
                                            })
                                            .on_press(move || {
                                                if !self.save_busy.get_untracked() {
                                                    press();
                                                }
                                            })
                                            .child(icon(DOWNLOAD, 15., || rgb(0xffffff)))
                                            .child(label(title, 13., 0xffffff))
                                    };
                                Some(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(8.))
                                        .child(pill(
                                            "gallery-save-original",
                                            "保存原图",
                                            Rc::new(move || {
                                                orig_cb(orig_pic.clone(), SaveKind::Original)
                                            }),
                                        ))
                                        .child(has_motion.then(|| {
                                            pill(
                                                "gallery-save-live",
                                                "保存实况照片",
                                                Rc::new(move || {
                                                    live_cb(live_pic.clone(), SaveKind::LivePhoto)
                                                }),
                                            )
                                        })),
                                )
                            });
                        view()
                            .absolute()
                            .inset_0()
                            .pointer_events(PointerEvents::BoxNone)
                            .pt(move || safe_area().top)
                            .pb(move || safe_area().bottom)
                            .pl(move || safe_area().left)
                            .pr(move || safe_area().right)
                            .justify_between()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .when(tv, |v| v.bg(rgb(0x000000).opacity(0.56)))
                                    .when(!tv, |v| v.child(crate::player::top_scrim(76.)))
                                    .px(px(8.))
                                    .child(control(Action::Close))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(counter(
                                                index,
                                                count,
                                                if tv { 19. } else { 15. },
                                            ))
                                            .child(has_motion.then(|| {
                                                view()
                                                    .test_id("gallery-live-toggle")
                                                    .role(AccessibilityRole::Button)
                                                    .label(move || {
                                                        if self.live_playing.get() {
                                                            "切回静态图"
                                                        } else {
                                                            "播放实况照片"
                                                        }
                                                    })
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .h(px(30.))
                                                    .px(px(10.))
                                                    .rounded_full()
                                                    .bg(move || {
                                                        if self.live_playing.get() {
                                                            ACCENT.rgba()
                                                        } else {
                                                            rgb(0xffffff).opacity(0.18)
                                                        }
                                                    })
                                                    .on_press(move || {
                                                        if has_live_player {
                                                            self.toggle_live();
                                                        } else {
                                                            self.live_playing.update(|v| *v = !*v);
                                                        }
                                                    })
                                                    .child(dynamic(move || {
                                                        icon(
                                                            if self.live_playing.get() {
                                                                PAUSE
                                                            } else {
                                                                PLAY
                                                            },
                                                            13.,
                                                            || rgb(0xffffff),
                                                        )
                                                    }))
                                                    .child(label(
                                                        move || {
                                                            if self.live_playing.get() {
                                                                "静态图"
                                                            } else {
                                                                "实况"
                                                            }
                                                        },
                                                        12.5,
                                                        0xffffff,
                                                    ))
                                            }))
                                            .child(when(
                                                move || has_motion && self.live_playing.get(),
                                                move || {
                                                    view()
                                                        .test_id("gallery-live-mute")
                                                        .role(AccessibilityRole::Button)
                                                        .label(move || {
                                                            if self.live_muted.get() {
                                                                "取消静音"
                                                            } else {
                                                                "静音"
                                                            }
                                                        })
                                                        .size(px(30.))
                                                        .rounded_full()
                                                        .items_center()
                                                        .justify_center()
                                                        .bg(rgb(0xffffff).opacity(0.18))
                                                        .on_press(move || {
                                                            self.live_muted.update(|m| *m = !*m);
                                                        })
                                                        .child(dynamic(move || {
                                                            icon(
                                                                if self.live_muted.get() {
                                                                    MUTE
                                                                } else {
                                                                    SOUND
                                                                },
                                                                15.,
                                                                || rgb(0xffffff),
                                                            )
                                                        }))
                                                },
                                            )),
                                    )
                                    .child(control(Action::Rotate)),
                            )
                            .child(
                                view()
                                    .items_center()
                                    .gap(px(6.))
                                    .mb(px(14.))
                                    .when(!tv, |v| {
                                        v.child(crate::player::bottom_scrim(142.).bottom(px(-14.)))
                                    })
                                    .child(dynamic(move || {
                                        let message = self.save_status.get()?;
                                        Some(
                                            view()
                                                .test_id("gallery-save-status")
                                                .px(px(12.))
                                                .py(px(6.))
                                                .rounded_full()
                                                .bg(rgb(tokens::player::SCRIM)
                                                    .opacity(tokens::player::BACKDROP_ALPHA))
                                                .on_press(move || self.save_status.set(None))
                                                .child(label(message, 13., 0xffffff)),
                                        )
                                    }))
                                    .child(export_bar.flatten())
                                    .child(strip)
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_center()
                                            .self_center()
                                            .px(px(6.))
                                            .when(tv, |v| {
                                                v.rounded(px(tokens::radius::MD))
                                                    .border_1()
                                                    .border_color(rgb(0xffffff).opacity(0.22))
                                                    .bg(rgb(0x22252a).opacity(0.86))
                                            })
                                            .child(
                                                control(Action::Previous).opacity(if index == 0 {
                                                    0.46_f32
                                                } else {
                                                    1.
                                                }),
                                            )
                                            .child(control(Action::Smaller))
                                            .child(
                                                view()
                                                    .h(px(48.))
                                                    .min_w(px(74.))
                                                    .items_center()
                                                    .justify_center()
                                                    .role(AccessibilityRole::Button)
                                                    .label(move || {
                                                        if self.live_playing.get() {
                                                            "静态图"
                                                        } else if self.load.get().is_failed() {
                                                            "重试"
                                                        } else {
                                                            self.camera.get().button()
                                                        }
                                                    })
                                                    .on_press(move || self.toggle(None))
                                                    .child(label(
                                                        move || {
                                                            if self.live_playing.get() {
                                                                "静态图"
                                                            } else {
                                                                match self.load.get() {
                                                                    ImageLoadState::Failed => {
                                                                        "重试"
                                                                    }
                                                                    ImageLoadState::Ready => {
                                                                        self.camera.get().button()
                                                                    }
                                                                    ImageLoadState::Loading => {
                                                                        "放大"
                                                                    }
                                                                }
                                                            }
                                                        },
                                                        if tv { 18. } else { 15. },
                                                        0xffffff,
                                                    )),
                                            )
                                            .child(control(Action::Larger))
                                            .child(control(Action::Next).opacity(
                                                if index + 1 == count { 0.46_f32 } else { 1. },
                                            )),
                                    ),
                            )
                    })),
            )
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{ApproxTextEngine, Core, element::Root};
    #[component]
    fn Viewer() -> impl IntoElement {
        let viewer = Lightbox::new(false, signal(false), view);
        let photo = Picture {
            url: "https://example.org/post.png".into(),
            display: None,
            size: None,
            thumbnail: None,
            motion: Some("https://example.org/post.mp4".into()),
        };
        let still = Picture {
            motion: None,
            ..photo.clone()
        };
        viewer.show(vec![photo, still], 0);
        assert!(viewer.key("previous"));
        assert_eq!(viewer.index.get_untracked(), Some(0));
        viewer.toggle_live();
        assert!(viewer.live_playing.get_untracked());
        let finish = viewer.begin_save("正在保存…".into());
        assert!(viewer.save_busy.get_untracked());
        viewer.key("next");
        assert_eq!(viewer.index.get_untracked(), Some(1));
        assert!(!viewer.live_playing.get_untracked());
        finish("实况照片已保存".into());
        assert!(!viewer.save_busy.get_untracked());
        assert!(viewer.save_status.get_untracked().is_none());
        viewer.begin_save("正在保存…".into())("原图已保存".into());
        assert_eq!(
            viewer.save_status.get_untracked().as_deref(),
            Some("原图已保存")
        );
        viewer.toggle_live();
        assert!(!viewer.live_playing.get_untracked());
        viewer.key("next");
        assert_eq!(viewer.index.get_untracked(), Some(1));
        assert!(viewer.key("escape"));
        assert!(!viewer.visible());
        assert!(!viewer.key("next"));
        text("dismissed")
    }
    #[test]
    fn navigation_stops_at_edges_and_escape_releases_the_viewer() {
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(420.),
                height: px(600.),
            },
        );
        core.mount_root(&Root::of::<Viewer>());
        assert!(core.commit().is_some_and(|batch| batch.items.iter().any(
            |item| matches!(item,nsh_core::MountItem::Text{text,..} if text.text=="dismissed")
        )));
    }
}
