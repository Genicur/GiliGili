use super::*;

pub(in crate::features::feed) fn query_field(b: Browser) -> View {
    let cell = crate::terminal_cell();
    let focused = move || b.focused(Focus::Tool(SEARCH_TOOL));
    let term = computed(move || {
        b.route.with(|r| match r {
            Browse::Search(query) => SharedString::from(query.term.clone()),
            _ => SharedString::default(),
        })
    });
    view().w_full().items_center().child(
        view()
            .test_id("search-open")
            .role(AccessibilityRole::Button)
            .label(move || format!("编辑搜索关键词 {}", term.get()))
            .accessibility_state(move || selection(focused()))
            .w_full()
            .max_w(px(560.))
            .h(cell.height)
            .flex_row()
            .items_center()
            .gap(cell.width)
            .px(cell.width)
            .bg(move || {
                if focused() {
                    tokens::SELECTION
                } else {
                    tokens::SURFACE
                }
                .rgba()
            })
            .hover(|s| s.bg(tokens::HOVER))
            .focus_visible(|s| s.bg(tokens::SELECTION))
            .on_press(move || {
                b.shell.note_touch_input();
                b.search.set(true)
            })
            .child(label(
                move || if focused() { "›搜索" } else { " 搜索" },
                14.,
                tokens::ACCENT,
            ))
            .child(
                label(move || term.get(), 14., tokens::INK)
                    .test_id("search-heading")
                    .flex_1()
                    .min_w_0(),
            )
            .child(label("/", 14., tokens::MUTED)),
    )
}

pub(in crate::features::feed) fn step(
    current: Focus,
    key: &str,
    query: &Query,
    columns: usize,
    related: bool,
) -> Option<Focus> {
    let first = CATEGORIES.len();
    if Group::direct(query.category).is_empty() {
        return None;
    }
    match (current, key) {
        (Focus::Card(i), "up") if !related && i < columns => Some(Focus::Filter(first)),
        (Focus::Related(true), "up") => Some(Focus::Filter(first)),
        (Focus::Filter(i), "up") if i >= first => Some(Focus::Filter(index(query))),
        (Focus::Filter(i), "down") if i < first => Some(Focus::Filter(first)),
        (Focus::Filter(i), "right") if i + 1 == first => Some(current),
        (Focus::Filter(i), "left") if i == first => Some(current),
        _ => None,
    }
}

pub(super) fn toolbar(b: Browser, press: impl Fn(usize) + Copy + 'static) -> View {
    let ctx = b.shell.ui_ctx;
    let cell = crate::terminal_cell();
    view()
        .flex_none()
        .min_w_0()
        .test_id("search-categories")
        .child(dynamic(move || {
            let Browse::Search(query) = b.route.get() else {
                return view();
            };
            let p = ctx.get();
            let available = p.content_width() - p.rail_width();
            let margin = (b.geometry.get().margin + TileMetrics::INSET)
                .clamp(0., ((available - 44. * cell.width.0) / 2.).max(0.));
            let width = available - 2. * margin;
            let columns = width / cell.width.0;
            let tight = columns < 52.;
            let compact = columns < 70.;
            let row = || {
                view()
                    .flex_row()
                    .items_center()
                    .h(cell.height)
                    .min_w(px(width))
                    .gap(px(if tight { 0. } else { cell.width.0 }))
            };
            let strip = |content: View| {
                if columns >= 42. {
                    content.w_full().into_element()
                } else {
                    scroll()
                        .horizontal()
                        .scrollbar(false)
                        .h(cell.height)
                        .w_full()
                        .child(content)
                        .into_element()
                }
            };
            let mut tabs = row();
            for (i, category) in CATEGORIES.into_iter().enumerate() {
                let title = category.label(Category::label);
                let active = tab(&query) == category;
                let focused = move || b.focused(Focus::Filter(i));
                let target = crate::kit::focus::reveal_focused(ctx, focused);
                let control = view()
                    .relative()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .role(AccessibilityRole::Tab)
                    .label(title)
                    .accessibility_state(move || selection(active || focused()))
                    .element_ref(&target)
                    .on_layout(move |_: &Bounds<Points>| {
                        if active
                            && columns < 42.
                            && !matches!(
                                b.focus.get_untracked(),
                                Focus::Filter(j) if j < CATEGORIES.len() && j != i
                            )
                        {
                            target.reveal(RevealOptions::default().animated(false));
                        }
                    })
                    .test_id(&ResultTab::id(i))
                    .w(px(cell.width.0 * if compact { 6. } else { 8. }))
                    .h(cell.height)
                    .bg(move || {
                        if focused() {
                            tokens::ACCENT_FILL.rgba()
                        } else if active {
                            tokens::SELECTION.rgba()
                        } else {
                            tokens::transparent()
                        }
                    })
                    .hover(|v| v.bg(tokens::HOVER))
                    .focus_visible(|v| v.bg(tokens::SELECTION))
                    .on_press(move || {
                        b.shell.note_touch_input();
                        press(i);
                    })
                    .child(when(focused, || {
                        view()
                            .absolute()
                            .top_0()
                            .left_0()
                            .pointer_events(PointerEvents::None)
                            .child(
                                text("›")
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(tokens::ON_ACCENT),
                            )
                    }))
                    .child(dynamic(move || {
                        let is_focused = focused();
                        text(title)
                            .number_of_lines(1)
                            .font_weight(if is_focused || active {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .when(is_focused, |t| t.underline())
                            .text_color(if is_focused {
                                tokens::ON_ACCENT
                            } else if active {
                                tokens::ACCENT
                            } else {
                                tokens::MUTED
                            })
                    }));
                tabs = tabs.child(control);
            }
            let groups = Group::direct(query.category);
            if columns >= 84. {
                let hint = if groups.is_empty() {
                    "[ ] 切换分类"
                } else {
                    "[ ] 切换分类　o 筛选"
                };
                tabs = tabs
                    .child(view().flex_1())
                    .child(label(hint, 14., tokens::MUTED));
            }
            let header = view().min_w_0().px(px(margin)).child(strip(tabs));
            if groups.is_empty() {
                return header;
            }
            let mut filters = row().gap(cell.width);
            for (i, group) in groups.iter().copied().enumerate() {
                let sort = i + 1 == groups.len();
                if sort {
                    filters = filters.child(view().flex_1());
                }
                let idx = CATEGORIES.len() + i;
                let focused = move || b.focused(Focus::Filter(idx));
                let selected = !group.selected(&query).is_default();
                let title = group.button_label(&query, compact, tight);
                let anchor = b.filter_anchors[i];
                effect(move || {
                    if focused() {
                        anchor.reveal(
                            RevealOptions::default()
                                .horizontal(ScrollAlignment::Nearest)
                                .animated(false),
                        );
                    }
                });
                let control = view()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .role(AccessibilityRole::Button)
                    .label(format!("{} · {title}", group.label()))
                    .accessibility_state(move || selection(focused() || selected))
                    .element_ref(&anchor)
                    .test_id(&format!("search-filter-{i}"))
                    .h(cell.height)
                    .px(px(if tight { 0. } else { cell.width.0 }))
                    .bg(move || {
                        if focused() {
                            tokens::ACCENT_FILL.rgba()
                        } else if selected {
                            tokens::SELECTION.rgba()
                        } else {
                            tokens::transparent()
                        }
                    })
                    .hover(|v| v.bg(tokens::HOVER))
                    .focus_visible(|v| v.bg(tokens::SELECTION))
                    .on_press(move || {
                        b.shell.note_touch_input();
                        b.focus.set(Focus::Filter(idx));
                        press(idx);
                    })
                    .child(dynamic(move || {
                        let is_focused = focused();
                        let lead = if is_focused { "›" } else { "" };
                        let arrow = if is_focused { "▼" } else { "▾" };
                        let caption = if tight {
                            format!("{lead}{title}{arrow}")
                        } else {
                            format!("{lead}{title} {arrow}")
                        };
                        text(caption)
                            .number_of_lines(1)
                            .font_weight(if is_focused || selected {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .when(is_focused, |t| t.underline())
                            .text_color(if is_focused {
                                tokens::ON_ACCENT
                            } else if selected {
                                tokens::ACCENT
                            } else if sort {
                                tokens::INK
                            } else {
                                tokens::MUTED
                            })
                    }));
                filters = filters.child(control);
            }
            if can_reset(p, &query) {
                let idx = CATEGORIES.len() + groups.len();
                let focused = move || b.focused(Focus::Filter(idx));
                filters = filters.child(
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .role(AccessibilityRole::Button)
                        .label("重置")
                        .accessibility_state(move || selection(focused()))
                        .element_ref(&crate::kit::focus::reveal_focused(ctx, focused))
                        .test_id("search-reset")
                        .h(cell.height)
                        .px(cell.width)
                        .bg(move || {
                            if focused() {
                                tokens::ACCENT_FILL.rgba()
                            } else {
                                tokens::transparent()
                            }
                        })
                        .hover(|v| v.bg(tokens::HOVER))
                        .focus_visible(|v| v.bg(tokens::SELECTION))
                        .on_press(move || {
                            b.shell.note_touch_input();
                            press(idx);
                        })
                        .child(dynamic(move || {
                            let is_focused = focused();
                            text(if is_focused { "›重置" } else { "重置" })
                                .number_of_lines(1)
                                .font_weight(if is_focused {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .when(is_focused, |t| t.underline())
                                .text_color(if is_focused {
                                    tokens::ON_ACCENT
                                } else {
                                    tokens::MUTED
                                })
                        })),
                );
            }
            header.child(strip(filters))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_focus_follows_the_visible_rows_and_keeps_the_active_category() {
        let query = Query::default().category(Category::User);
        let first = Focus::Filter(CATEGORIES.len());
        let active = Focus::Filter(index(&query));
        assert_eq!(step(Focus::Card(0), "up", &query, 2, false), Some(first));
        assert_eq!(step(first, "up", &query, 2, false), Some(active));
        assert_eq!(step(active, "down", &query, 2, false), Some(first));
        assert_eq!(step(first, "down", &query, 2, false), None);
        assert_eq!(step(Focus::Card(2), "up", &query, 2, false), None);
        assert_eq!(step(Focus::Card(0), "up", &query, 2, true), None);
        assert_eq!(
            step(Focus::Related(true), "up", &query, 2, true),
            Some(first)
        );
        let plain = query.category(Category::Film);
        assert_eq!(step(Focus::Card(0), "up", &plain, 2, false), None);
    }
}
