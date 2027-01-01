use crate::{
    UserCard, VideoCard,
    controls::{selection, with_card_menu},
    icons::*,
    rich_text::{self, Run},
    tokens::*,
};
use nsh_core::{element::ImageSrc, prelude::*};

#[rustfmt::skip]
#[path = "../../../../shared/ui-model/src/dynamics/preview.rs"]
mod preview;

#[derive(Clone, PartialEq, Debug)]
pub struct Tool<A> {
    pub label: String,
    pub glyph: Option<&'static str>,
    pub active: bool,
    pub action: Option<A>,
}
impl<A> Tool<A> {
    pub fn new(label: impl Into<String>, action: A) -> Self {
        Self {
            label: label.into(),
            glyph: None,
            active: false,
            action: Some(action),
        }
    }
    pub fn icon(mut self, glyph: &'static str, active: bool) -> Self {
        self.glyph = Some(glyph);
        self.active = active;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        if !enabled {
            self.action = None;
        }
        self
    }
}

pub(crate) fn tools<A: Clone + 'static>(
    items: &[Tool<A>],
    send: impl Fn(A) + Copy + 'static,
) -> View {
    tool_row(items, send, |_| "")
}
pub(crate) fn tool_row<A: Clone + 'static>(
    items: &[Tool<A>],
    send: impl Fn(A) + Copy + 'static,
    id: impl Fn(Option<&'static str>) -> &'static str,
) -> View {
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(12.))
        .children(items.iter().cloned().map(move |tool| {
            let color = if tool.active { ACCENT } else { MUTED };
            let prefix = match tool.glyph {
                Some(g) if g == THUMB || g == LIKED => "点赞",
                Some(g) if g == STAR || g == STAR_SOLID => "收藏",
                Some(g) if g == COMMENT => "评论",
                Some(g) if g == REPOST => "转发",
                _ => "",
            };
            let id = id(tool.glyph);
            let label = if prefix.is_empty() || tool.label.contains(prefix) {
                tool.label.clone()
            } else {
                format!("{prefix} {}", tool.label)
            };
            view()
                .when(!id.is_empty(), |v| v.test_id(id))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .px(px(7.))
                .min_h(px(32.))
                .rounded(px(6.))
                .role(AccessibilityRole::Button)
                .label(label.clone())
                .accessibility_state(move || selection(tool.active))
                .when(tool.action.is_none(), |v| v.opacity(0.52).disabled(true))
                .when_some(tool.action, |v, a| {
                    v.on_press(move || send(a.clone()))
                        .hover(|v| v.bg(HOVER))
                        .active(|v| v.bg(PRESSED))
                })
                .child(tool.glyph.map(|glyph| {
                    let glyph = match glyph {
                        THUMB if tool.active => LIKED,
                        STAR if tool.active => STAR_SOLID,
                        _ => glyph,
                    };
                    icon(glyph, 15., move || color.rgba())
                }))
                .child(
                    text(if crate::is_terminal() {
                        label
                    } else {
                        tool.label
                    })
                    .text_size(px(13.))
                    .text_color(color)
                    .number_of_lines(1),
                )
        }))
}

pub fn category_bar(
    ctx: Memo<impl ControlContext>,
    labels: Vec<String>,
    selected: impl Fn() -> usize + Copy + 'static,
    focused: impl Fn(usize) -> bool + Copy + 'static,
    press: impl Fn(usize) + Copy + 'static,
) -> View {
    let count = labels.len().max(1) as f32;
    let items = labels
        .into_iter()
        .enumerate()
        .map(|(i, title)| {
            crate::controls::SegmentedItem::new(title).with_test_id(format!("social-tab-{i}"))
        })
        .collect();
    let max_width = if ctx.get_untracked().controls().layout == ControlLayout::Tv {
        140.
    } else {
        120.
    };
    crate::controls::SegmentedControl::new()
        .equal_width(true)
        .max_item_width(max_width)
        .role(AccessibilityRole::Tab)
        .view(ctx, items, selected, focused, || true, press)
        .flex_1()
        .min_w_0()
        .max_w(px(max_width * count + 12.))
}

pub fn category_tab(
    ctx: Memo<impl ControlContext>,
    index: usize,
    title: String,
    selected: bool,
    focused: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> View {
    crate::controls::pill_button(ctx, None, title, focused, move || selected, press)
        .role(AccessibilityRole::Tab)
        .test_id(&format!("social-tab-{index}"))
        .flex_1()
        .min_w_0()
        .px(px(0.))
        .max_w(move || {
            px(if ctx.get().controls().layout == ControlLayout::Tv {
                140.
            } else {
                120.
            })
        })
}
pub fn category(index: usize, label: impl Into<SharedString>) -> crate::tabs::TabItem {
    crate::tabs::TabItem::new(label).with_test_id(format!("social-tab-{index}"))
}

#[derive(Clone, PartialEq)]
pub struct Photo<A> {
    pub url: String,
    pub size: Option<(u32, u32)>,
    pub action: A,
}

const ATTACHMENT_WIDTH: f32 = 120.;
const QUOTE_INSETS: f32 = 26.;
const QUOTE_HEADER: f32 = 30.;
const QUOTE_EXPAND_HEIGHT: f32 = 24.;
const VIDEO_ASPECT: f32 = 16. / 9.;
const VIDEO_SLOT_INSET: f32 = 18.;

fn fitted_cover_width(base: f32, height: f32, width: f32) -> f32 {
    let available = (height - VIDEO_SLOT_INSET - 1.).max(0.);
    (available * VIDEO_ASPECT).min(width * 0.54).max(base)
}

#[derive(Clone, Copy)]
struct PhotoPlan {
    width: f32,
    cell_width: f32,
    cell_height: f32,
    columns: usize,
    visible: usize,
    gap: f32,
    crop: bool,
    tall: bool,
    beside: bool,
    explicit_size: bool,
}

impl PhotoPlan {
    fn compute<A>(
        items: &[Photo<A>],
        layout: Layout,
        quoted: bool,
        has_text: bool,
    ) -> Option<Self> {
        let first = items.first()?;
        let count = items.len();
        let aspect = first
            .size
            .filter(|&(w, h)| w > 0 && h > 0)
            .map_or(4. / 3., |(w, h)| w as f32 / h as f32);
        let gap = 4.;
        let available = layout.width.max(1.);
        if !layout.desktop {
            let visible = count.min(9);
            let columns = match visible {
                1 => 1,
                2 | 4 => 2,
                _ => 3,
            };
            let tall = count == 1 && aspect < 0.5;
            let ratio = if count > 1 {
                1.
            } else if tall {
                0.75
            } else {
                aspect
            };
            let width = if quoted {
                if count == 1 {
                    (180. * ratio).clamp(80., 220.)
                } else {
                    available.min(432.)
                }
            } else if count == 1 {
                (420. * ratio).clamp(80., 480.).min(available)
            } else {
                432_f32.min(available)
            };
            let cell_width = ((width + gap) / columns as f32 - gap).max(1.);
            return Some(Self {
                width,
                cell_width,
                cell_height: cell_width / ratio,
                columns,
                visible,
                gap,
                crop: count > 1 || tall,
                tall,
                beside: false,
                explicit_size: false,
            });
        }
        let pairs_media = layout.grid && has_text && available >= 480.;
        if quoted && layout.grid {
            let width = available.min(preview::QUOTE_PHOTO_MIN);
            return Some(Self {
                width,
                cell_width: width,
                cell_height: width,
                columns: 1,
                visible: 1,
                gap,
                crop: true,
                tall: count == 1 && aspect < 0.5,
                beside: has_text,
                explicit_size: true,
            });
        }
        let beside = !quoted && pairs_media;
        let visible = count.min(9);
        let columns = match visible {
            1 => 1,
            2 | 4 => 2,
            _ => 3,
        };
        if count > 1 {
            let width = if layout.grid {
                let rows = visible.div_ceil(columns) as f32;
                let max_height = if beside { 224. } else { 300. };
                let cell = (max_height + gap) / rows - gap;
                let limit = if beside {
                    (available * 0.44).min(280.)
                } else {
                    available.min(480.)
                };
                limit.min((cell + gap) * columns as f32 - gap).max(1.)
            } else if quoted {
                available.min(280.)
            } else {
                available.min((available * 0.68).clamp(320., 432.))
            };
            let cell_width = ((width + gap) / columns as f32 - gap).max(1.);
            return Some(Self {
                width,
                cell_width,
                cell_height: cell_width,
                columns,
                visible,
                gap,
                crop: true,
                tall: false,
                beside,
                explicit_size: true,
            });
        }
        let tall = aspect < 0.5;
        let ratio = if tall { 0.75 } else { aspect };
        let width = if layout.grid {
            if beside {
                (available * 0.44).min(320.).min(180. * ratio)
            } else {
                available.min(preview::PHOTO_HEIGHT * ratio)
            }
        } else if quoted {
            available.min(220.).min(180. * ratio)
        } else {
            let max_width = (available * 0.72).clamp(320., 460.);
            available.min(max_width).min(320. * ratio)
        }
        .max(1.);
        let height = (width / ratio).max(1.);
        Some(Self {
            width,
            cell_width: width,
            cell_height: height,
            columns: 1,
            visible: 1,
            gap,
            crop: tall,
            tall,
            beside,
            explicit_size: true,
        })
    }

    fn pair(
        self,
        text: View,
        gallery: View,
        layout: Layout,
        quote: Option<Quote>,
        repost: bool,
        grow: bool,
    ) -> View {
        let quote_height = quote.and_then(|q| q.photo_height);
        let mut text_col = text.flex_1().min_w_0();
        let gallery = if let Some(height) = quote_height {
            view()
                .w(move || px(preview::quote_photo_side(layout.width, height.get())))
                .flex_none()
                .child(gallery)
        } else if repost {
            let short = signal(false);
            text_col = text_col.on_layout(move |b: &Bounds<Points>| {
                short.set(b.size.height.0 <= 2. * preview::LINE_HEIGHT + 0.5);
            });
            let small = self.width * (preview::REPOST_PHOTO_HEIGHT / self.cell_height).min(1.);
            view()
                .w(move || px(if short.get() { small } else { self.width }))
                .flex_none()
                .child(gallery)
        } else {
            gallery
        };
        let mut row = view()
            .w_full()
            .min_w_0()
            .flex_row()
            .items_start()
            .gap(px(preview::PHOTO_GAP));
        if let Some(height) = quote_height {
            row = row
                .flex_auto()
                .min_h(px(self.cell_height))
                .on_layout(move |b: &Bounds<Points>| height.set(b.size.height.0));
        }
        if quote.is_some() {
            row = row.child(gallery).child(text_col);
        } else {
            row = row.child(text_col).child(gallery);
        }
        view()
            .w_full()
            .min_w_0()
            .when(quote_height.is_some(), |v| v.flex_auto())
            .when(grow, |v| v.flex_1())
            .gap(px(8.))
            .child(row)
    }
}

fn captioned_photo(text: View, photo: View, plan: PhotoPlan) -> View {
    let stacked = signal(false);
    let width = signal(plan.width);
    let ratio = plan.width / plan.cell_height;
    let text = text
        .style_when(move || !stacked.get(), |v| v.flex_1())
        .on_layout(move |bounds: &Bounds<Points>| {
            stacked.set(bounds.size.height.0 <= 2. * preview::LINE_HEIGHT + 0.5);
        });
    let slot = view()
        .relative()
        .min_h(px(plan.cell_height))
        .style_when(move || !stacked.get(), |v| v.w(px(plan.width)).flex_none())
        .style_when(move || stacked.get(), |v| v.flex_1())
        .on_layout(move |bounds: &Bounds<Points>| {
            let height = bounds.size.height.0.min(preview::PHOTO_HEIGHT);
            width.set(bounds.size.width.0.min(height * ratio));
        })
        .child(
            view()
                .absolute()
                .top_0()
                .left_0()
                .w(move || px(width.get()))
                .child(photo),
        );
    view()
        .w_full()
        .min_w_0()
        .flex_1()
        .gap(px(8.))
        .style_when(
            move || !stacked.get(),
            |v| v.flex_row().items_start().gap(px(preview::PHOTO_GAP)),
        )
        .child(text)
        .child(slot)
}

fn photos<A: Clone + 'static>(
    id: &str,
    items: &[Photo<A>],
    plan: PhotoPlan,
    send: impl Fn(A) + Copy + 'static,
    menu: Option<impl Fn() + Copy + 'static>,
) -> View {
    let count = items.len();
    let ratio = (plan.cell_width / plan.cell_height.max(1.)).max(0.1);
    let mut grid = view().gap(px(plan.gap)).flex_none();
    if plan.explicit_size {
        grid = grid.w(px(plan.width)).max_w_full();
    } else {
        grid = grid.w_full().max_w(px(plan.width));
    }
    for (row, chunk) in items[..plan.visible].chunks(plan.columns).enumerate() {
        let mut line = view().w_full().flex_row().gap(px(plan.gap));
        for (col, pic) in chunk.iter().enumerate() {
            let index = row * plan.columns + col;
            let action = pic.action.clone();
            let badge = if index + 1 == plan.visible && count > plan.visible {
                Some(format!("+{}", count - plan.visible))
            } else if plan.tall {
                Some("长图".to_owned())
            } else {
                None
            };
            let tile = view()
                .test_id(&format!("social-picture-{id}-{index}"))
                .when(plan.explicit_size, |v| {
                    v.w(px(plan.cell_width)).h(px(plan.cell_height))
                })
                .when(!plan.explicit_size, |v| v.w_full().aspect_ratio(ratio))
                .overflow_hidden()
                .rounded(px(radius::SM))
                .border_1()
                .border_color(hairline_strong)
                .bg(HOVER)
                .hover(|v| v.opacity(0.92))
                .active(|v| v.opacity(0.8))
                .role(AccessibilityRole::Button)
                .label(format!("查看第 {} 张图片", index + 1))
                .on_press(move || send(action.clone()))
                .when_some(menu, with_card_menu)
                .child(
                    image(ImageSrc::from(pic.url.clone()))
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(if plan.crop {
                            ResizeMode::Cover
                        } else {
                            ResizeMode::Contain
                        })
                        .when(crate::is_terminal(), |v| v.fade_duration(0_f32)),
                )
                .child(badge.map(|label| {
                    view()
                        .absolute()
                        .right(px(5.))
                        .bottom(px(5.))
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(3.))
                        .bg(rgb(0).opacity(0.72))
                        .child(text(label).text_size(px(11.)).text_color(rgb(0xffffff)))
                }));
            if plan.explicit_size {
                line = line.child(tile);
            } else {
                line = line.child(view().flex_1().min_w_0().child(tile));
            }
        }
        if plan.explicit_size {
            grid = grid.child(line);
        } else {
            grid = grid.child(line.children((chunk.len()..plan.columns).map(|_| view().flex_1())));
        }
    }
    grid
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Video,
    Live,
    Article,
    Other,
}

#[derive(Clone, PartialEq)]
pub struct Media<A> {
    pub kind: Kind,
    pub title: String,
    pub cover: Option<String>,
    pub summary: String,
    pub meta: String,
    pub views: Option<String>,
    pub danmaku: Option<String>,
    pub badge: Option<String>,
    pub action: Option<A>,
}
impl<A: Clone + 'static> Media<A> {
    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        id: &str,
        layout: Layout,
        quoted: bool,
        fit_video: bool,
        send: impl Fn(A) + Copy + 'static,
        overlay: impl Fn(&str, &A) -> Option<View>,
        menu: Option<impl Fn() + Copy + 'static>,
    ) -> View {
        let is_video = matches!(self.kind, Kind::Video);
        let terminal = try_os().is_some() && idiom() == nsh_core::platform::Idiom::Terminal;
        let stacked_video = !terminal
            && layout.desktop
            && !quoted
            && !layout.grid
            && self.cover.is_some()
            && is_video;
        let horizontal = !stacked_video
            && (terminal
                || layout.horizontal
                || (layout.desktop && (!is_video || quoted || layout.grid))
                || !matches!(self.kind, Kind::Video | Kind::Live));
        let base_cover_width = if terminal && is_video {
            (layout.width * 0.38).clamp(96., 224.)
        } else if layout.desktop {
            if !is_video || (quoted && layout.grid) {
                ATTACHMENT_WIDTH
            } else if quoted {
                (layout.width * 0.36).clamp(ATTACHMENT_WIDTH, 220.)
            } else if layout.grid {
                (layout.width * 0.38).clamp(ATTACHMENT_WIDTH, 256.)
            } else {
                layout.width.min(600.)
            }
        } else if quoted {
            (layout.width * 0.36).clamp(80., 220.)
        } else if layout.grid {
            (layout.width * 0.38).clamp(80., 256.)
        } else {
            (layout.width * 0.34).clamp(80., 210.)
        };
        let dynamic_cover_width = fit_video.then(|| signal(base_cover_width));
        let cover = self.cover.clone().map(|url| {
            VideoCard::cover(
                image(ImageSrc::from(url))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ResizeMode::Cover)
                    .when(crate::is_terminal(), |v| v.fade_duration(0_f32)),
                radius::SM,
            )
            .when(terminal, |v| {
                v.child(view().w_full().aspect_ratio(VIDEO_ASPECT))
            })
            .test_id(&format!("social-cover-{id}"))
            .when(horizontal && dynamic_cover_width.is_none(), |v| {
                v.w(px(base_cover_width)).flex_none()
            })
            .when_some(
                dynamic_cover_width.filter(|_| horizontal),
                |v, width_sig| v.w(move || px(width_sig.get())).flex_none(),
            )
            .when(!horizontal, |v| v.w_full())
            .child(self.action.as_ref().and_then(|action| overlay(id, action)))
            .child(
                self.badge
                    .clone()
                    .map(|s| VideoCard::duration(s, || 1., rgb(0).opacity(0.7), rgb(0xffffff))),
            )
        });
        let info = if stacked_video {
            let has_stats = self.views.is_some() || self.danmaku.is_some();
            let views = self.views.clone();
            let danmaku = self.danmaku.clone();
            view()
                .w_full()
                .min_w_0()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .px(px(4.))
                .child(
                    text(self.title.clone())
                        .flex_1()
                        .min_w_0()
                        .text_color(INK)
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .number_of_lines(2),
                )
                .child(has_stats.then(move || {
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(5.))
                        .children(views.as_ref().map(|count| {
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.))
                                .child(icon(EYE, 13., || MUTED.rgba()))
                                .child(
                                    text(count.clone())
                                        .text_size(px(12.))
                                        .text_color(MUTED)
                                        .number_of_lines(1),
                                )
                        }))
                        .children((views.is_some() && danmaku.is_some()).then(|| {
                            text("·")
                                .text_size(px(12.))
                                .text_color(MUTED)
                                .number_of_lines(1)
                        }))
                        .children(danmaku.map(|count| {
                            text(format!("弹幕 {count}"))
                                .text_size(px(12.))
                                .text_color(MUTED)
                                .number_of_lines(1)
                        }))
                }))
        } else {
            let linked_other = layout.desktop && self.action.is_some() && !is_video;
            let align_to_cover =
                layout.desktop && !terminal && horizontal && is_video && self.cover.is_some();
            view()
                .min_w_0()
                .flex_row()
                .when(align_to_cover, |v| v.self_stretch().items_stretch())
                .when(!align_to_cover, |v| v.items_center())
                .gap(px(8.))
                .when(horizontal, |v| v.flex_1())
                .when(!horizontal, |v| v.px(px(4.)))
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .when(align_to_cover, |v| v.justify_between())
                        .child({
                            let title = text(self.title.clone())
                                .text_color(INK)
                                .text_size(px(if layout.desktop { 14. } else { layout.font }))
                                .line_height(px(if layout.desktop {
                                    20.
                                } else {
                                    layout.font * 1.4
                                }))
                                .font_weight(FontWeight::SEMIBOLD)
                                .number_of_lines(2);
                            if terminal {
                                let h = nsh_core::element::cell_size()
                                    .map_or(px(16.), |cell| cell.height);
                                view()
                                    .h(h * 2.)
                                    .child(title.line_height(h).absolute().inset_0())
                                    .into_element()
                            } else {
                                title.into_element()
                            }
                        })
                        .child((!self.summary.is_empty()).then(|| {
                            text(self.summary.clone())
                                .test_id(&format!("social-summary-{id}"))
                                .text_size(px(layout.font * 0.87))
                                .text_color(MUTED)
                                .number_of_lines(2)
                        }))
                        .child((!self.meta.is_empty()).then(|| {
                            text(self.meta.clone())
                                .text_color(MUTED)
                                .text_size(px(if layout.desktop {
                                    12.
                                } else {
                                    layout.font * 0.8
                                }))
                                .number_of_lines(2)
                        })),
                )
                .child(linked_other.then(|| icon(CHEVRON_RIGHT, 14., || MUTED.rgba())))
        };
        let gap = if stacked_video {
            8.
        } else if layout.desktop && is_video {
            14.
        } else if layout.desktop {
            12.
        } else {
            10.
        };
        let card = view()
            .test_id(&format!("social-media-{id}"))
            .w_full()
            .when(stacked_video, |v| v.max_w(px(616.)))
            .when(layout.desktop && horizontal, |v| v.min_h(px(70.)))
            .gap(px(if layout.desktop { gap } else { space::SM }))
            .rounded(px(radius::SM))
            .p(px(space::SM))
            .bg(move || {
                SURFACE
                    .rgba()
                    .opacity(if layout.desktop { 0.48 } else { 1. })
            })
            .border_1()
            .border_color(if layout.desktop {
                hairline_strong
            } else {
                || BORDER.rgba()
            })
            .when(horizontal, |v| v.flex_row().items_center())
            .when_some(self.action.clone(), |v, a| {
                v.role(AccessibilityRole::Button)
                    .label(self.title.clone())
                    .on_press(move || send(a.clone()))
                    .hover(move |v| {
                        if layout.desktop {
                            v.border_color(move || MUTED.rgba().opacity(0.55))
                        } else {
                            v.bg(HOVER)
                        }
                    })
                    .active(|v| v.opacity(0.78))
            })
            .when_some(menu, with_card_menu)
            .child(cover)
            .child(info);
        if let Some(width_sig) = dynamic_cover_width {
            let minimum = base_cover_width / VIDEO_ASPECT + VIDEO_SLOT_INSET;
            view()
                .relative()
                .flex_1()
                .w_full()
                .min_w_0()
                .min_h(px(minimum))
                .on_layout(move |bounds: &Bounds<Points>| {
                    let next = fitted_cover_width(
                        base_cover_width,
                        bounds.size.height.0,
                        bounds.size.width.0,
                    );
                    if (next - width_sig.get_untracked()).abs() > 0.5 {
                        width_sig.set(next);
                    }
                })
                .child(view().absolute().top_0().left_0().right_0().child(card))
        } else {
            card
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub font: f32,
    pub horizontal: bool,
    pub desktop: bool,
    pub grid: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            width: 360.,
            font: 15.,
            horizontal: false,
            desktop: false,
            grid: false,
        }
    }
}

#[derive(Default, Clone, PartialEq)]
pub struct Card<A> {
    pub author: Option<(String, Option<String>, A)>,
    pub byline: String,
    pub badges: Vec<(String, bool)>,
    pub topic: Option<(String, A)>,
    pub more: Option<A>,
    pub detail: Option<A>,
    pub title: String,
    pub runs: Vec<Run<A>>,
    pub pictures: Vec<Photo<A>>,
    pub media: Vec<Media<A>>,
    pub original: Option<Box<Card<A>>>,
    pub open: Option<A>,
    pub actions: Vec<Tool<A>>,
}

#[derive(Clone, Copy)]
struct Quote {
    expanded: Signal<bool>,
    photo_height: Option<Signal<f32>>,
}

impl<A: Clone + 'static> Card<A> {
    fn fits_quote_photo(&self) -> bool {
        !self.pictures.is_empty()
            && !self.runs.is_empty()
            && self.media.is_empty()
            && !self
                .runs
                .iter()
                .any(|r| matches!(r, Run::Emote { large: true, .. }))
    }

    pub fn render(&self, id: &str, layout: Layout, send: impl Fn(A) + Copy + 'static) -> View {
        self.render_with_overlay(id, layout, send, |_, _| None, None::<fn()>)
    }

    pub fn render_with_overlay(
        &self,
        id: &str,
        layout: Layout,
        send: impl Fn(A) + Copy + 'static,
        overlay: impl Fn(&str, &A) -> Option<View> + Copy,
        menu: Option<impl Fn() + Copy + 'static>,
    ) -> View {
        self.render_inner(id, layout, None, send, overlay, menu, None)
    }

    pub fn render_with_extras(
        &self,
        id: &str,
        layout: Layout,
        send: impl Fn(A) + Copy + 'static,
        overlay: impl Fn(&str, &A) -> Option<View> + Copy,
        menu: Option<impl Fn() + Copy + 'static>,
        extras: Option<View>,
    ) -> View {
        self.render_inner(id, layout, None, send, overlay, menu, extras)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_inner(
        &self,
        id: &str,
        layout: Layout,
        quote: Option<Quote>,
        send: impl Fn(A) + Copy + 'static,
        overlay: impl Fn(&str, &A) -> Option<View> + Copy,
        menu: Option<impl Fn() + Copy + 'static>,
        extras: Option<View>,
    ) -> View {
        let quoted = quote.is_some();
        let font = layout.font;
        let mut body = view()
            .w_full()
            .when(layout.grid && (!quoted || layout.desktop), |v| v.flex_1())
            .gap(px(if layout.desktop { 10. } else { 8. }))
            .when_some(menu, with_card_menu)
            .when_some(self.open.clone(), |v, a| {
                v.on_press(move || send(a.clone()))
            });
        if quoted {
            let avatar_size = if font > 17. { 22. } else { 18. };
            let name_size = if font > 17. { 17. } else { 13. };
            let meta_size = if font > 17. { 15. } else { 12. };
            let author_part = if let Some((name, avatar, a)) = &self.author {
                let a = a.clone();
                view()
                    .flex_1()
                    .min_w_0()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(UserCard::avatar(avatar.clone(), avatar_size))
                    .child(
                        view()
                            .test_id(&format!("social-author-{id}"))
                            .min_w_0()
                            .flex_shrink(1.)
                            .role(AccessibilityRole::Button)
                            .label(format!("查看{name}的空间"))
                            .when_some(menu, with_card_menu)
                            .on_press(move || send(a.clone()))
                            .child(
                                text(name.clone())
                                    .text_size(px(name_size))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(INK)
                                    .number_of_lines(1),
                            ),
                    )
                    .child((!self.byline.is_empty()).then(|| {
                        text(format!("· {}", self.byline))
                            .text_size(px(meta_size))
                            .text_color(MUTED)
                            .number_of_lines(1)
                            .flex_shrink(1.)
                            .min_w_0()
                    }))
            } else {
                view().flex_1().min_w_0().child(
                    text(if self.byline.is_empty() {
                        "原动态".into()
                    } else {
                        self.byline.clone()
                    })
                    .text_size(px(meta_size))
                    .text_color(MUTED)
                    .number_of_lines(1),
                )
            };
            body = body.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(author_part)
                    .child(
                        view()
                            .flex_none()
                            .flex_row()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                text("原动态")
                                    .text_size(px(meta_size))
                                    .text_color(MUTED)
                                    .number_of_lines(1),
                            )
                            .child(icon(CHEVRON_RIGHT, meta_size, || MUTED.rgba())),
                    ),
            );
        } else if let Some((name, avatar, a)) = &self.author {
            let a = a.clone();
            let size = if layout.desktop || font <= 17. {
                36.
            } else {
                font * 2.3
            };
            let badges = self.badges.clone();
            let topic = self.topic.clone();
            let name_row = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(
                    text(name.clone())
                        .text_size(px(if layout.desktop { 15. } else { font }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(INK)
                        .number_of_lines(1)
                        .flex_shrink(1.)
                        .min_w_0(),
                )
                .children(badges.into_iter().map(|(label, accent)| {
                    view()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(radius::XS))
                        .when(accent, |v| v.bg(SELECTION))
                        .child(
                            text(label)
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if accent { ACCENT } else { MUTED })
                                .number_of_lines(1),
                        )
                }))
                .children(topic.map(|(topic_name, topic_action)| {
                    view()
                        .test_id(&format!("social-topic-{id}"))
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(2.))
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(radius::PILL))
                        .bg(SELECTION)
                        .hover(|v| v.opacity(0.85))
                        .role(AccessibilityRole::Button)
                        .label(format!("话题 {topic_name}"))
                        .on_press(move || send(topic_action.clone()))
                        .child(icon(SOCIAL, 11., || ACCENT.rgba()))
                        .child(
                            text(topic_name)
                                .text_size(px(11.))
                                .text_color(ACCENT)
                                .number_of_lines(1),
                        )
                }));
            let author_identity = view()
                .test_id(&format!("social-author-{id}"))
                .flex_1()
                .min_w_0()
                .flex_row()
                .items_center()
                .gap(px(if layout.desktop { 12. } else { 10. }))
                .role(AccessibilityRole::Button)
                .label(format!("查看{name}的空间"))
                .when_some(menu, with_card_menu)
                .on_press(move || send(a.clone()))
                .child(UserCard::avatar(avatar.clone(), size))
                .child(view().flex_1().min_w_0().gap(px(2.)).child(name_row).child(
                    (!self.byline.is_empty()).then(|| {
                        text(self.byline.clone())
                            .text_size(px(if layout.desktop { 12. } else { font * 0.8 }))
                            .text_color(MUTED)
                            .number_of_lines(1)
                    }),
                ));
            body = body.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(author_identity)
                    .child(self.more.clone().map(|more_action| {
                        view()
                            .test_id(&format!("social-more-{id}"))
                            .flex_none()
                            .size(px(32.))
                            .hit_slop(EdgeInsets::all(px(6.)))
                            .rounded(px(radius::SM))
                            .items_center()
                            .justify_center()
                            .hover(|v| v.bg(HOVER))
                            .active(|v| v.bg(PRESSED))
                            .role(AccessibilityRole::Button)
                            .label("更多操作")
                            .tooltip(crate::controls::icon_hint("更多操作"))
                            .on_press(move || send(more_action.clone()))
                            .child(if crate::is_terminal() {
                                text("⋯").text_color(MUTED).into_element()
                            } else {
                                icon(MORE_HORIZ, 16., || MUTED.rgba()).into_element()
                            })
                    })),
            );
        } else if !self.byline.is_empty() {
            body = body.child(
                text(self.byline.clone())
                    .text_color(MUTED)
                    .text_size(px(font * 0.8)),
            );
        }
        let has_text = !self.title.is_empty() || !self.runs.is_empty();
        let terminal = try_os().is_some() && idiom() == nsh_core::platform::Idiom::Terminal;
        let photo_layout = Layout {
            grid: layout.grid || (terminal && !quoted),
            ..layout
        };
        let desktop_grid = layout.grid && layout.desktop && !terminal;
        let grow = layout.grid && !quoted && self.original.is_none();
        let photo_plan = PhotoPlan::compute(&self.pictures, photo_layout, quoted, has_text);
        let quote_height = quote.and_then(|q| q.photo_height);
        let beside = photo_plan.is_some_and(|p| p.beside);
        let fit_video = desktop_grid
            && grow
            && photo_plan.is_none()
            && extras.is_none()
            && matches!(self.media.as_slice(), [m] if m.cover.is_some() && matches!(m.kind, Kind::Video));
        let mut content = view()
            .min_w_0()
            .when(grow && !beside, |v| v.flex_1())
            .gap(px(8.));
        if !self.title.is_empty() {
            content = content.child(
                text(self.title.clone())
                    .text_color(INK)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(if quoted {
                        if layout.grid { 14. } else { font }
                    } else if layout.desktop {
                        16.
                    } else {
                        font
                    }))
                    .number_of_lines(if quoted && layout.grid { 1 } else { 2 }),
            );
        }
        if !self.runs.is_empty() {
            let text_font = if layout.desktop { 14. } else { font };
            let line_height = if layout.desktop {
                preview::LINE_HEIGHT
            } else {
                text_font * 1.56
            };
            let runs = self.runs.clone();
            let expanded = quote.map_or_else(|| signal(false), |q| q.expanded);
            let body_id = format!("social-body-{id}");
            let expand_id = format!("dynamic-{id}");
            let prose = move |runs: Vec<Run<A>>, lines| {
                rich_text::expandable(
                    rich_text::paragraph(runs, text_font, false, send).test_id(&body_id),
                    expand_id.clone(),
                    lines,
                    line_height,
                    expanded,
                    false,
                    move || expanded.update(|v| *v = !*v),
                )
            };
            let lines = if quoted {
                if layout.grid { 3 } else { 5 }
            } else if layout.desktop {
                if let Some(plan) = photo_plan.filter(|p| p.beside) {
                    let rows = plan.visible.div_ceil(plan.columns) as f32;
                    let gallery_h = rows * plan.cell_height + (rows - 1.).max(0.) * plan.gap;
                    (gallery_h / line_height).floor().clamp(5., 10.) as u32
                } else {
                    5
                }
            } else {
                6
            };
            content = if let Some(height) = quote_height {
                let title = if self.title.is_empty() {
                    0.
                } else {
                    line_height + 8.
                };
                let limit = computed(move || {
                    preview::quote_lines(height.get() - title - QUOTE_EXPAND_HEIGHT) as u32
                });
                content.child(dynamic(move || prose(runs.clone(), limit.get())))
            } else {
                content.child(prose(runs, lines))
            };
        }
        let mut media = self.media.iter().enumerate().map(|(i, m)| {
            let id = if i == 0 {
                id.to_owned()
            } else {
                format!("{id}-{i}")
            };
            m.render(&id, layout, quoted, fit_video, send, overlay, menu)
        });
        if let Some(plan) = photo_plan {
            if plan.beside && !quoted && !self.media.iter().any(|m| matches!(m.kind, Kind::Video)) {
                content = content.children(media.by_ref());
            }
            let single = desktop_grid
                && plan.beside
                && !quoted
                && self.title.is_empty()
                && self.media.is_empty()
                && self.pictures.len() == 1;
            let caption = single
                && self.original.is_none()
                && extras.is_none()
                && self.pictures[0].size.is_some_and(|(w, h)| w > h && h > 0);
            let repost = single && self.original.is_some();
            let gallery_plan = if caption || quote_height.is_some() || repost {
                PhotoPlan {
                    explicit_size: false,
                    width: layout.width,
                    ..plan
                }
            } else {
                plan
            };
            let gallery = photos(id, &self.pictures, gallery_plan, send, menu);
            if caption {
                content = captioned_photo(content, gallery, plan);
            } else if plan.beside {
                content = plan.pair(content, gallery, layout, quote, repost, grow);
            } else {
                content = content.child(gallery);
            }
        }
        content = content.children(media);
        let mut trailing_extras = extras;
        let has_content = has_text
            || photo_plan.is_some()
            || !self.media.is_empty()
            || (self.original.is_none() && trailing_extras.is_some());
        if self.original.is_none()
            && let Some(extra_view) = trailing_extras.take()
        {
            content = content.child(extra_view);
        }
        if has_content {
            body = body.child(content);
        }
        let fit_original =
            desktop_grid && self.original.as_deref().is_some_and(Self::fits_quote_photo);
        if let Some(original) = &self.original {
            let expanded = signal(false);
            body = body.child(
                view()
                    .test_id(&format!("social-original-{id}"))
                    .w_full()
                    .when(layout.grid && layout.desktop, |v| v.flex_1())
                    .when(fit_original, |v| {
                        let long = preview::is_long(original.runs.iter().map(Run::label));
                        let height = preview::quote_height(long, QUOTE_EXPAND_HEIGHT);
                        v.flex_auto().style_when(
                            move || !expanded.get(),
                            move |v| v.max_h(px(QUOTE_INSETS + QUOTE_HEADER + height)),
                        )
                    })
                    .rounded(px(radius::SM))
                    .border_1()
                    .border_color(hairline_strong)
                    .bg(move || SURFACE.rgba().opacity(0.42))
                    .hover(|v| v.border_color(move || MUTED.rgba().opacity(0.45)))
                    .p(px(12.))
                    .when_some(menu, with_card_menu)
                    .when_some(original.open.clone(), |v, a| {
                        v.role(AccessibilityRole::Button)
                            .label("查看原动态")
                            .on_press(move || send(a.clone()))
                    })
                    .child(original.render_inner(
                        &format!("{id}-original"),
                        Layout {
                            width: (layout.width - QUOTE_INSETS).max(1.),
                            ..layout
                        },
                        Some(Quote {
                            expanded,
                            photo_height: fit_original.then(|| signal(preview::QUOTE_PHOTO_MIN)),
                        }),
                        send,
                        overlay,
                        menu,
                        None,
                    )),
            );
        }
        if let Some(extra_view) = trailing_extras {
            body = body.child(extra_view);
        }
        if !self.actions.is_empty() || self.detail.is_some() {
            if layout.grid && !quoted && !has_content && self.original.is_none() {
                body = body.child(view().flex_1());
            }
            let mut bar = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .child(tools(&self.actions, send));
            if let Some(detail_action) = self.detail.clone() {
                bar = bar.child(view().flex_1()).child(
                    view()
                        .test_id(&format!("social-detail-{id}"))
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(2.))
                        .px(px(6.))
                        .min_h(px(30.))
                        .rounded(px(radius::SM))
                        .hover(|v| v.bg(HOVER))
                        .active(|v| v.bg(PRESSED))
                        .role(AccessibilityRole::Button)
                        .label("详情")
                        .on_press(move || send(detail_action.clone()))
                        .child(
                            text("详情")
                                .text_size(px(12.))
                                .text_color(MUTED)
                                .number_of_lines(1),
                        )
                        .child(icon(CHEVRON_RIGHT, 13., || MUTED.rgba())),
                );
            }
            body = body.child(bar.when(fit_original, |v| v.mt(auto())));
        }
        body
    }
}
