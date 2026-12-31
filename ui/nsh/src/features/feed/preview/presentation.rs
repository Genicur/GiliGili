use super::*;
use ui_model::format::{abbreviated_count, clock};
use ui_nsh_widgets::{
    VideoCard,
    sheet::{dialog_surface, modal_backdrop},
};

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    width: f32,
    height: f32,
    cover_w: f32,
    cover_h: f32,
    cover_top: f32,
    left: f32,
    top: f32,
    body_h: f32,
    pad: f32,
    stacked: bool,
    strip: bool,
}

impl Layout {
    fn new(cols: f32, rows: f32, ratio: f32) -> Self {
        let width = (cols - if cols >= 72. { 6. } else { 2. }).clamp(1., 108.);
        let pad = if width < 42. { 1. } else { 2. };
        let stacked = width < 76. && (rows >= 17. || width < 54.);
        let space = if rows >= 20. { 1. } else { 0. };
        let gap = if stacked { space } else { pad };
        let cover_top = 1. + space;
        let strip = width >= 76. && rows >= 30.;
        let extra = if strip { 7. } else { 0. };
        let available =
            (rows - cover_top - space - extra - if rows < 20. { 0. } else { 2. }).max(1.);
        let text = if stacked {
            (rows * 0.32)
                .round()
                .clamp(6., 11.)
                .min((available - gap - 1.).max(1.))
        } else {
            0.
        };
        let cover_w = if stacked {
            width - 2. * pad
        } else {
            (width * 0.55).round().min((width - 36.).max(width * 0.35))
        };
        let cover_h = (cover_w * ratio).round().clamp(
            1.,
            (available - text - if stacked { gap } else { 0. }).max(1.),
        );
        let cover_w = cover_w.min((cover_h / ratio).round()).max(1.);
        let top = if stacked {
            cover_top + cover_h + gap
        } else {
            cover_top
        };
        let body_h = if stacked {
            text
        } else {
            cover_h.max(7.).min(available)
        };
        Self {
            width,
            height: top + body_h + space + extra,
            cover_w,
            cover_h,
            cover_top: if stacked {
                cover_top
            } else {
                top + ((body_h - cover_h) / 2.).floor()
            },
            left: if stacked { pad } else { pad + cover_w + gap },
            top,
            body_h,
            pad,
            stacked,
            strip,
        }
    }

    fn text_width(self) -> f32 {
        self.width - self.left - self.pad
    }
}

fn button(
    content: impl IntoReactive<SharedString>,
    tone: impl IntoReactive<AdaptiveColor>,
    click: impl Fn() + 'static,
) -> View {
    let cell = crate::terminal_cell();
    view()
        .flex_none()
        .h(cell.height)
        .px(cell.width)
        .justify_center()
        .items_center()
        .role(AccessibilityRole::Button)
        .hover(|v| v.bg(tokens::HOVER))
        .focus_visible(|v| v.bg(tokens::SELECTION))
        .on_press(click)
        .child(
            text(content)
                .text_size(px(14.))
                .text_color(tone)
                .number_of_lines(1),
        )
}

impl Panel {
    pub(super) fn render(self) -> View {
        let b = self.browser;
        let cell = crate::terminal_cell();
        let x = move |n: f32| px(cell.width.0 * n);
        let y = move |n: f32| px(cell.height.0 * n);
        let size = computed(move || {
            let ctx = b.shell.ui_ctx.get();
            Layout::new(
                (ctx.safe_width() / cell.width.0).round(),
                (ctx.safe_height() / cell.height.0).round(),
                b.shell
                    .terminal_cell
                    .get()
                    .filter(|[w, h]| *w > 0 && *h > 0)
                    .map_or(0.5, |[w, h]| w as f32 / h as f32)
                    * 9.
                    / 16.,
            )
        });
        let layout = move || size.get();
        modal_backdrop(tokens::BG, move || self.close())
            .items_center()
            .justify_center()
            .child(
                view()
                    .relative()
                    .w(move || x(layout().width))
                    .h(move || y(layout().height))
                    .basis(move || y(layout().height))
                    .flex_none()
                    .map(dialog_surface)
                    .overflow_hidden()
                    .child(self.header(layout))
                    .child(self.graphic(layout))
                    .child(self.details(layout))
                    .child(self.controls(layout))
                    .child(dynamic(move || {
                        let s = layout();
                        s.strip.then(|| self.strip(s))
                    })),
            )
    }
}

impl Panel {
    fn strip(self, layout: Layout) -> View {
        let cell = crate::terminal_cell();
        let b = self.browser;
        let count = b.count.get();
        let limit = if layout.width >= 100. { 6 } else { 4 };
        let mut items = (0..self.index)
            .rev()
            .filter_map(|i| b.preview_card(i).map(|c| (i, c)))
            .take(limit - 1)
            .collect::<Vec<_>>();
        items.reverse();
        let ahead = (self.index..count)
            .filter_map(|i| b.preview_card(i).map(|c| (i, c)))
            .take(limit)
            .collect::<Vec<_>>();
        let earlier = items.len().min((limit / 2 - 1).max(limit - ahead.len()));
        let skip = items.len() - earlier;
        let w = ((layout.width - 2. * layout.pad + 1.) / (limit as f32)).floor() - 1.;
        let width = cell.width * w;
        let height = cell.height * 4.;
        view()
            .absolute()
            .flex_row()
            .left(cell.width * layout.pad)
            .top(cell.height * (layout.height - 7.))
            .right(cell.width * layout.pad)
            .gap(cell.width)
            .justify_center()
            .children(items.into_iter().skip(skip).chain(ahead).take(limit).map(
                move |(index, card)| {
                    let active = index == self.index;
                    let source = stored(catalog::cover_url(card.cover.as_deref(), 240, false));
                    let title = card.display_title().into_owned();
                    view()
                        .w(width)
                        .basis(width)
                        .flex_none()
                        .overflow_hidden()
                        .bg(if active {
                            tokens::SELECTION
                        } else {
                            tokens::POPOVER
                        })
                        .hover(|v| v.bg(tokens::HOVER))
                        .on_press(move || {
                            if !active {
                                self.stop(Stage::Cover);
                                b.open_preview(index);
                            }
                        })
                        .child(
                            view()
                                .relative()
                                .h(height)
                                .basis(height)
                                .w(width)
                                .overflow_hidden()
                                .child(VideoCard::image(move || source.get(), view)),
                        )
                        .child(
                            label(title, 14., if active { ACCENT } else { MUTED })
                                .font_weight(if active {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .number_of_lines(2),
                        )
                },
            ))
    }
}
impl Panel {
    fn header(self, layout: impl Fn() -> Layout + Copy + 'static) -> View {
        let b = self.browser;
        let cell = crate::terminal_cell();
        let x = move |n: f32| px(cell.width.0 * n);
        let card = self.card.get();
        let info = move || self.info.get();
        let bvid = if let Target::Online(link) = &card.target {
            link.id.bvid().map(|id| id.to_string())
        } else {
            None
        };
        let nav = move |next| {
            let enabled = self.adjacent(next).is_some();
            button(
                move || match (next, layout().width < 48.) {
                    (true, true) => "›",
                    (false, true) => "‹",
                    (true, false) => "下一个 ›",
                    (false, false) => "‹ 上一个",
                },
                if enabled { PRIMARY } else { tokens::META },
                move || self.step(next),
            )
            .disabled(!enabled)
        };
        view()
            .flex_row()
            .items_center()
            .h(cell.height)
            .bg(tokens::CHROME)
            .pl(move || x(layout().pad))
            .gap(cell.width)
            .child(
                label(
                    move || {
                        if layout().width >= 48. {
                            "视频速览"
                        } else {
                            "速览"
                        }
                    },
                    14.,
                    ACCENT,
                )
                .font_weight(FontWeight::BOLD),
            )
            .child(
                label(
                    move || {
                        let counter = format!("{} / {}", self.index + 1, b.count.get());
                        let resolved = info().map(|d| d.bvid.to_string());
                        match resolved.as_ref().or(bvid.as_ref()) {
                            Some(id) if layout().width >= 70. => format!("{counter}    ·    {id}"),
                            _ => counter,
                        }
                    },
                    14.,
                    MUTED,
                )
                .min_w_0()
                .flex_1(),
            )
            .child(nav(false))
            .child(nav(true))
            .child(button("×", MUTED, move || self.close()).label("关闭速览"))
    }
    fn graphic(self, layout: impl Fn() -> Layout + Copy + 'static) -> View {
        let cell = crate::terminal_cell();
        let x = move |n: f32| px(cell.width.0 * n);
        let y = move |n: f32| px(cell.height.0 * n);
        view()
            .absolute()
            .left(move || {
                let s = layout();
                x(if s.stacked {
                    ((s.width - s.cover_w) * 0.5).floor()
                } else {
                    s.pad
                })
            })
            .top(move || y(layout().cover_top))
            .w(move || x(layout().cover_w))
            .h(move || y(layout().cover_h))
            .overflow_hidden()
            .bg(tokens::BG)
            .child(when(
                move || self.source.with(|v| !v.is_null()),
                move || {
                    MediaStage::new("terminal-preview")
                        .auxiliary()
                        .prepare_surface(|| json!(true))
                        .volume(|| json!(0.))
                        .source(self.source)
                        .on_event(move |event| self.status(event))
                        .build()
                        .absolute()
                        .inset_0()
                },
            ))
            .child(when(
                move || !matches!(self.stage.get(), Stage::Preview(..)),
                move || {
                    VideoCard::image(
                        move || {
                            self.card
                                .with(|c| catalog::cover_url(c.cover.as_deref(), 640, false))
                        },
                        || {
                            view()
                                .absolute()
                                .inset_0()
                                .items_center()
                                .justify_center()
                                .bg(tokens::SURFACE)
                                .child(label("暂无封面", 14., MUTED))
                        },
                    )
                },
            ))
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .focusable(false)
                    .on_press(move || self.toggle()),
            )
    }
    fn details(self, layout: impl Fn() -> Layout + Copy + 'static) -> View {
        let cell = crate::terminal_cell();
        let x = move |n: f32| px(cell.width.0 * n);
        let y = move |n: f32| px(cell.height.0 * n);
        let info = move || self.info.get();
        let owner = move || {
            self.card.with(|card| {
                [
                    Some(info().map_or_else(|| card.owner.clone(), |d| d.owner.clone())),
                    card.published_label(),
                ]
                .into_iter()
                .flatten()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join("   ")
            })
        };
        let counts = move || info().and_then(|d| d.stats.clone());
        let stats = move || {
            self.card.with(|card| {
                let d = counts();
                [
                    info()
                        .and_then(|d| d.duration)
                        .or(card.duration)
                        .map(|d| clock(d.as_secs())),
                    d.as_ref()
                        .and_then(|d| d.views)
                        .or(card.views)
                        .map(|n| format!("{} 播放", abbreviated_count(n))),
                    d.as_ref()
                        .and_then(|d| d.danmaku)
                        .or(card.danmaku)
                        .map(|n| format!("{} 弹幕", abbreviated_count(n))),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("   ")
            })
        };
        let summary = move || {
            let Some(data) = info() else {
                return String::new();
            };
            let desc = data
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !data.part_title.is_empty() && data.part_title != data.title {
                format!("{}  {}", data.part_title, desc)
            } else {
                desc
            }
        };
        let title = move || {
            info().map_or_else(
                || self.card.with(|c| c.display_title().into_owned()),
                |d| d.title.clone(),
            )
        };
        view()
            .absolute()
            .top(move || y(layout().top))
            .left(move || x(layout().left))
            .w(move || x(layout().text_width()))
            .h(move || y(layout().body_h - 2.))
            .max_h(move || y((layout().body_h - 2.).max(1.)))
            .overflow_hidden()
            .child(
                label(title, 16., PRIMARY)
                    .font_weight(FontWeight::BOLD)
                    .line_height(cell.height)
                    .number_of_lines(move || if layout().body_h >= 8. { 3_u32 } else { 2 })
                    .flex_none(),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .gap(cell.width)
                    .mt(move || y(if layout().body_h >= 10. { 1. } else { 0. }))
                    .child(dynamic(move || {
                        if layout().body_h < 10. || layout().text_width() < 38. {
                            return None;
                        }
                        let avatar = info()?.avatar.clone()?;
                        Some(ui_nsh_widgets::UserCard::avatar(
                            Some(avatar),
                            cell.height.0 * 2.,
                        ))
                    }))
                    .child(
                        view()
                            .flex_1()
                            .min_w_0()
                            .h(cell.height * 2.)
                            .child(
                                label(owner, 14., ACCENT)
                                    .line_height(cell.height)
                                    .flex_none()
                                    .on_press(move || self.creator()),
                            )
                            .child(
                                label(stats, 14., MUTED)
                                    .line_height(cell.height)
                                    .flex_none(),
                            ),
                    ),
            )
            .child(when(
                move || {
                    layout().body_h >= 14.
                        && counts().is_some_and(|d| {
                            d.likes.is_some() || d.replies.is_some() || d.favorites.is_some()
                        })
                },
                move || {
                    label(
                        move || {
                            let Some(d) = counts() else {
                                return String::new();
                            };
                            [
                                d.likes.map(|n| format!("{} 赞", abbreviated_count(n))),
                                d.favorites
                                    .map(|n| format!("{} 收藏", abbreviated_count(n))),
                                d.replies.map(|n| format!("{} 评论", abbreviated_count(n))),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join("   ")
                        },
                        14.,
                        MUTED,
                    )
                    .flex_none()
                },
            ))
            .child(
                label(summary, 14., MUTED)
                    .mt(move || y(if layout().body_h >= 10. { 1. } else { 0. }))
                    .line_height(cell.height)
                    .number_of_lines(move || {
                        (layout().body_h as u32).saturating_sub(6).clamp(1, 7)
                    }),
            )
    }
    fn controls(self, layout: impl Fn() -> Layout + Copy + 'static) -> View {
        let b = self.browser;
        let cell = crate::terminal_cell();
        let x = move |n: f32| px(cell.width.0 * n);
        let y = move |n: f32| px(cell.height.0 * n);
        let duration = move || {
            self.info
                .get()
                .and_then(|d| d.duration)
                .or_else(|| self.card.with(|c| c.duration))
        };
        let status = view()
            .absolute()
            .left(move || x(layout().left))
            .w(move || x(layout().text_width()))
            .top(move || y(layout().top + layout().body_h - 2.))
            .h(cell.height)
            .bg(tokens::POPOVER)
            .child(label(
                move || match self.stage.get() {
                    Stage::Unavailable(reason) => format!("无法预览 · {reason}"),
                    Stage::Loading(_) => "正在加载静音片段…".to_owned(),
                    Stage::Preview(_, secs) => format!(
                        "静音预览   {} / {}",
                        clock(secs),
                        clock(duration().map_or(30, |d| d.as_secs().min(30)))
                    ),
                    Stage::Finished => "预览结束".to_owned(),
                    Stage::Cover => String::new(),
                },
                14.,
                MUTED,
            ));
        let actions = view()
            .absolute()
            .flex_row()
            .items_center()
            .gap(cell.width)
            .top(move || y(layout().top + layout().body_h - 1.))
            .left(move || x(layout().left))
            .w(move || x(layout().text_width()))
            .h(cell.height)
            .bg(tokens::POPOVER)
            .child(
                button(
                    move || {
                        if layout().text_width() >= 21. {
                            "打开视频"
                        } else {
                            "打开"
                        }
                    },
                    tokens::ON_ACCENT,
                    move || self.play(),
                )
                .bg(tokens::ACCENT_FILL)
                .hover(|v| v.bg(tokens::ACCENT_HOVER)),
            )
            .child(
                button(
                    move || match self.stage.get() {
                        Stage::Loading(_) => "取消加载",
                        Stage::Preview(..) => "停止预览",
                        Stage::Unavailable(_) => "重试预览",
                        Stage::Finished => "重新预览",
                        Stage::Cover => "静音预览",
                    },
                    move || {
                        if self.stage.get().id().is_some() {
                            tokens::ACCENT.rgba()
                        } else {
                            tokens::INK.rgba()
                        }
                    },
                    move || self.toggle(),
                )
                .bg(tokens::SURFACE),
            )
            .child(when(
                move || b.shell.caps.clipboard && layout().text_width() >= 32.,
                move || button("复制链接", MUTED, move || self.copy()),
            ));
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::BoxNone)
            .child(status)
            .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_keeps_media_and_actions_visible_at_terminal_breakpoints() {
        for columns in [24., 29., 44., 54., 59., 72., 76., 81., 82., 96., 120., 160.] {
            for rows in [10., 14., 17., 19., 20., 25., 29., 30., 38., 55.] {
                for ratio in [0.21, 0.25, 0.32] {
                    let s = Layout::new(columns, rows, ratio);
                    assert!(s.width <= columns && s.height <= rows && s.body_h >= 5.);
                    assert!(
                        s.cover_top >= 1. && s.cover_h >= 1. && s.cover_w <= s.width - 2. * s.pad
                    );
                    assert!(s.text_width() >= 20.);
                    if s.stacked {
                        assert!(s.cover_top + s.cover_h <= s.top);
                    } else {
                        assert!(s.cover_w + s.pad <= s.left);
                    }
                    let footer = if s.strip { 7. } else { 0. };
                    assert!(s.top + s.body_h + footer <= s.height);
                    assert!(s.cover_top + s.cover_h + footer <= s.height);
                }
            }
        }
    }
}
