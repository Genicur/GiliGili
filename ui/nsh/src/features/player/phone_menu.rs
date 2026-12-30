use super::*;
use crate::kit::{
    focus::{focus_chrome, reveal_focused},
    player_chrome::{ToolEntry, ToolEntryKind},
    sheet::{SheetConfig, adaptive_sheet, bottom_sheet_chrome},
};
use nsh_client::preferences::SuperResolutionMode;

const TILE: f32 = 64.;
const COLS: usize = 4;
const TARGET: f32 = tokens::MIN_TOUCH_TARGET;

impl MoreToolAction {
    fn phone_rank(self) -> usize {
        use MoreToolAction::*;
        match self {
            Video => 0,
            Speed => 1,
            Captions => 2,
            AudioOnly => 3,
            Timer => 4,
            Episodes => 5,
            Picture => 6,
            Cast => 7,
            Rotate => 8,
            Danmaku => 9,
            DanmakuList => 10,
            EndBehavior => 11,
            BackgroundPlayback => 12,
            _ => usize::MAX,
        }
    }
}

impl Player {
    pub(super) fn prepare_phone_tools(self, tools: &mut Vec<(ToolEntry, Option<MoreToolAction>)>) {
        use MoreToolAction::*;
        tools.retain(|(_, action)| action.is_some());
        for (entry, action) in tools.iter_mut() {
            let short = match action {
                Some(Speed) => "倍速",
                Some(Rotate) => "横屏",
                Some(OrientationLock) => "锁定方向",
                Some(Fit) => "画面",
                Some(Video) if self.audio_only() => "音质",
                _ => continue,
            };
            entry.label = short.to_owned();
        }
        self.with_catalog(|catalog| {
            let Some(p) = catalog else { return };
            if p.audio_only() {
                return;
            }
            let mut add = |id, glyph, title: &'static str, action| {
                tools.push((ToolEntry::action(id, glyph, title), Some(action)));
            };
            if p.multiple_audio_tracks() {
                add("more-audio", HEADSET, "音轨", AudioTracks);
            }
            if p.has_translations() {
                add("more-translation", SUBTITLE, "原声翻译", Translation);
            }
            if p.video_routes().len() > 1 {
                add("more-video-route", NETWORK, "视频线路", VideoRoutes);
            }
            if p.audio_routes().len() > 1 {
                add("more-audio-route", NETWORK, "音频线路", AudioRoutes);
            }
            if p.video_choice().is_some() {
                add("more-auto-quality", REFRESH, "恢复自动画质", AutoQuality);
            }
        });
        tools.sort_by_key(|(_, a)| a.map(MoreToolAction::phone_rank));
    }

    fn primary_count(self) -> usize {
        self.more_actions.with(|items| {
            items
                .iter()
                .take_while(|a| a.is_some_and(|action| action.phone_rank() != usize::MAX))
                .count()
        })
    }

    pub(super) fn phone_tools(self) -> View {
        let ctx = self.shell.ui_ctx;
        let entries = self.more_entries.get();
        let main = self.primary_count();
        let rows = main.div_ceil(COLS) + (entries.len() - main).div_ceil(COLS);
        let grid = |from: usize, entries: &[ToolEntry]| {
            view().grid().grid_cols(COLS as u16).w_full().children(
                entries
                    .iter()
                    .enumerate()
                    .map(|(offset, entry)| {
                        let index = from + offset;
                        let action = self.more_actions.with(|actions| actions[index]);
                        let focused = move || self.more_focus.get() == index;
                        let active = matches!(entry.kind, ToolEntryKind::Toggle { active: true })
                            || (action == Some(MoreToolAction::Timer)
                                && self.shell.sleep.summary().is_some());
                        let color = if active { ACCENT } else { PRIMARY };
                        let value = match action {
                            Some(MoreToolAction::Video) if !self.audio_only() => self
                                .quality
                                .get_untracked()
                                .split_whitespace()
                                .next()
                                .filter(|s| *s != "画质")
                                .map(str::to_owned),
                            Some(MoreToolAction::Speed) => {
                                Some(format!("{}×", self.speed.get_untracked()))
                            }
                            _ => None,
                        };
                        let tile = view()
                            .test_id(entry.id)
                            .element_ref(&reveal_focused(ctx, focused))
                            .h(px(TILE))
                            .min_w_0()
                            .items_center()
                            .justify_center()
                            .gap(px(5.))
                            .role(AccessibilityRole::Button)
                            .label(entry.label.clone())
                            .accessibility_state(selection(active))
                            .hover(|s| s.bg(tokens::HOVER))
                            .active(|s| s.bg(tokens::PRESSED))
                            .on_press(move || {
                                self.shell.note_touch_input();
                                self.choose_more_tool(index);
                            })
                            .child(if let Some(value) = value {
                                label(value, 15., color)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .into_element()
                            } else {
                                icon(entry.icon.unwrap_or(MORE_HORIZ), 22., move || color.rgba())
                                    .into_element()
                            })
                            .child(label(entry.label.clone(), 12., color));
                        let highlight =
                            active && action == Some(MoreToolAction::BackgroundPlayback);
                        focus_chrome(tile, ctx, focused, move || highlight, tokens::radius::SM)
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let secondary = entries.len() > main;
        let body = view()
            .test_id("player-tools-grid")
            .px(px(8.))
            .child(grid(0, &entries[..main]))
            .children(secondary.then(|| {
                view()
                    .mt(px(5.))
                    .pt(px(5.))
                    .border_t(tokens::hairline_width)
                    .border_t_color(tokens::hairline)
                    .child(grid(main, &entries[main..]))
            }));
        let mut config = SheetConfig::new("player-more-tools", "播放工具")
            .translucent()
            .without_header();
        config.dim = false;
        config.content_height =
            Some(bottom_sheet_chrome(true) + (rows as f32 * TILE).min(3.5 * TILE) + 20.);
        adaptive_sheet(
            ctx,
            config,
            move || self.close_more_tools(),
            scroll().flex_1().min_h_0().child(body),
        )
    }
}

fn quality_columns(count: usize) -> usize {
    match count {
        0..=4 => count.max(1),
        5..=6 => 3,
        _ => 4,
    }
}

impl Player {
    pub(super) fn phone_quality(self, menu: Menu) -> bool {
        self.shell.family == UiFamily::Phone && menu == Menu::Video && !self.audio_only()
    }

    pub(super) fn phone_grid(self, menu: Menu) -> bool {
        self.phone_quality(menu)
            || (!self.shell.tv
                && !crate::terminal()
                && matches!(menu, Menu::Caption(captions::Panel::Tracks)))
    }

    fn phone_cells(self, menu: Menu) -> (usize, usize) {
        self.menu_labels.with(|labels| {
            let count = if matches!(menu, Menu::Caption(_)) {
                (0..labels.len())
                    .find(|&i| self.captions.phone_action(i).is_some())
                    .unwrap_or(labels.len())
            } else {
                labels.len()
            };
            let cols = match menu {
                Menu::Video => quality_columns(count),
                _ if labels[..count]
                    .iter()
                    .any(|label| label.chars().count() > 14) =>
                {
                    1
                }
                _ => 2,
            };
            (count, cols)
        })
    }

    pub(super) fn phone_grid_key(self, menu: Option<Menu>, key: &str) -> bool {
        let (focus, count, cols, end) = if let Some(menu) = menu {
            let (count, cols) = self.phone_cells(menu);
            let show_sr = menu == Menu::Video && self.shell.caps.super_resolution;
            let end = if show_sr {
                count + SuperResolutionMode::ALL.len()
            } else {
                self.menu_labels.with(|items| items.len())
            };
            (self.item, count, cols, end)
        } else {
            (
                self.more_focus,
                self.primary_count(),
                COLS,
                self.more_actions.with(|items| items.len()),
            )
        };
        let index = focus.get_untracked();
        let next = match key {
            "back" | "escape" | "menu" => return self.back(),
            "ok" => {
                if let Some(menu) = menu {
                    if menu == Menu::Video && self.shell.caps.super_resolution && index >= count {
                        self.choose_super_resolution(index - count);
                    } else {
                        self.choose(menu, index);
                    }
                } else {
                    self.choose_more_tool(index);
                }
                return true;
            }
            "tab" | "right" => index + 1,
            "shiftTab" | "left" => index.saturating_sub(1),
            "up" | "down" => {
                if matches!(menu, Some(Menu::Caption(_))) {
                    let mut rows = Vec::new();
                    if end > count {
                        rows.push(count..end);
                    }
                    if count >= 3 {
                        rows.push(0..3);
                    }
                    let mut i = if count >= 3 { 3 } else { 0 };
                    let swap = self.captions.swap_index();
                    while i < count {
                        let width = if swap == Some(i + 1) { 3 } else { 1 };
                        rows.push(i..i + width);
                        i += width;
                    }
                    if let Some(row) = rows.iter().position(|r| r.contains(&index)) {
                        let dest = if key == "up" {
                            row.saturating_sub(1)
                        } else {
                            (row + 1).min(rows.len() - 1)
                        };
                        focus.set(
                            (rows[dest].start + index - rows[row].start).min(rows[dest].end - 1),
                        );
                    }
                    return true;
                }
                let mut rows: Vec<_> = (0..count).step_by(cols).collect();
                let extra = (count..end).step_by(if menu.is_none() { COLS } else { 3 });
                rows.extend(extra);
                let len = |start: usize| {
                    if start < count {
                        cols.min(count - start)
                    } else {
                        COLS.min(end - start)
                    }
                };
                let Some(row) = rows
                    .iter()
                    .position(|&start| (start..start + len(start)).contains(&index))
                else {
                    return true;
                };
                let dest = if key == "up" {
                    row.saturating_sub(1)
                } else {
                    (row + 1).min(rows.len() - 1)
                };
                rows[dest] + (index - rows[row]).min(len(rows[dest]) - 1)
            }
            _ => return false,
        };
        focus.set(next.min(end.saturating_sub(1)));
        true
    }

    fn phone_sr(self, start: usize) -> View {
        use kit::controls::{SegmentedControl, SegmentedItem};
        let ctx = self.shell.ui_ctx;
        let items = SuperResolutionMode::ALL
            .into_iter()
            .enumerate()
            .map(|(i, mode)| {
                SegmentedItem::new(mode.label()).with_test_id(format!("player-sr-option-{i}"))
            })
            .collect();
        let segments = SegmentedControl::new()
            .equal_width(true)
            .full_width(true)
            .view(
                ctx,
                items,
                move || {
                    self.sr_override.get();
                    self.super_resolution_index()
                },
                move |i| self.shell.keys.get() && self.item.get() == start + i,
                || true,
                move |i| {
                    self.shell.note_touch_input();
                    self.choose_super_resolution(i);
                },
            );
        view()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .h(px(TARGET + 6.))
            .when(start > 0, |v| {
                v.border_t(tokens::hairline_width)
                    .border_t_color(tokens::hairline)
            })
            .child(label("超分辨率", 14., PRIMARY))
            .child(view().flex_1().min_w_0().child(segments))
    }

    fn caption_rows(self, menu: Menu, labels: &[String]) -> (View, usize) {
        use kit::controls::{SegmentedControl, SegmentedItem, switch_row};
        let ctx = self.shell.ui_ctx;
        let selected = self.checked.get().unwrap_or(0);
        let pick = move |i| {
            self.shell.note_touch_input();
            self.choose(menu, i);
        };
        let mut body = view().w_full();
        let mut rows = 0;
        let modes = if labels.len() >= 3 { 3 } else { 0 };
        if modes > 0 {
            let items = labels[..modes]
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    SegmentedItem::new(name.clone()).with_test_id(format!("caption-mode-{i}"))
                })
                .collect();
            let control = SegmentedControl::new()
                .equal_width(true)
                .full_width(true)
                .view(
                    ctx,
                    items,
                    move || selected,
                    move |i| self.shell.keys.get() && self.item.get() == i,
                    || true,
                    pick,
                );
            body = body.child(view().h(px(TARGET)).justify_center().child(control));
            rows += 1;
        }
        let swap = self.captions.swap_index();
        for (i, name) in labels.iter().enumerate().skip(modes) {
            let focused = move || self.item.get() == i;
            let press = move || pick(i);
            if let Some(center) = swap
                && i.abs_diff(center) <= 1
            {
                if i != center {
                    continue;
                }
                let field = |index: usize| {
                    let name = &labels[index];
                    let (role, value) = name.split_once("  ·  ").unwrap_or(("", name));
                    let focused = move || self.item.get() == index;
                    let row = view()
                        .test_id(&format!("player-choice-{index}"))
                        .element_ref(&reveal_focused(ctx, focused))
                        .role(AccessibilityRole::Button)
                        .label(name.clone())
                        .tooltip(kit::controls::icon_hint(name.clone()))
                        .on_press(move || pick(index))
                        .flex_1()
                        .min_w_0()
                        .h(px(TARGET))
                        .justify_center()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.))
                                .px(px(7.))
                                .h(px(34.))
                                .rounded(px(tokens::radius::SM))
                                .bg(|| RAISED.rgba())
                                .child(label(role.to_owned(), 12., MUTED).flex_none())
                                .child(label(value.to_owned(), 14., PRIMARY).flex_1().min_w_0())
                                .child(icon(CHEVRON_DOWN, 14., || MUTED.rgba())),
                        );
                    focus_chrome(row, ctx, focused, || false, tokens::radius::SM)
                };
                let button = kit::controls::icon_button(
                    ctx,
                    ui_nsh_widgets::icons::SWAP,
                    "交换上下字幕",
                    move || self.shell.keys.get() && focused(),
                    || false,
                    press,
                )
                .test_id("caption-swap")
                .rotate(deg(90.))
                .tooltip(kit::controls::icon_hint("交换上下字幕"));
                body = body.child(
                    view()
                        .flex_row()
                        .w_full()
                        .items_center()
                        .child(field(center - 1))
                        .child(button)
                        .child(field(center + 1)),
                );
                rows += 1;
                continue;
            }
            rows += 1;
            if self.captions.remember_row(i) {
                body = body.child(
                    switch_row(
                        ctx,
                        None,
                        name.clone(),
                        None,
                        focused,
                        move || self.remembered(),
                        || true,
                        press,
                    )
                    .h(px(TARGET))
                    .min_h(|| px(TARGET))
                    .px(px(6.))
                    .test_id("caption-remember")
                    .element_ref(&reveal_focused(ctx, focused)),
                );
                continue;
            }
            let (title, value) = name.split_once("  ·  ").unwrap_or((name.as_str(), ""));
            let row = view()
                .test_id(&format!("player-choice-{i}"))
                .element_ref(&reveal_focused(ctx, focused))
                .role(AccessibilityRole::Button)
                .label(name.clone())
                .on_press(press)
                .h(px(TARGET))
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(6.))
                .child(label(title.to_owned(), 14., PRIMARY).flex_none())
                .child(
                    label(value.to_owned(), 14., MUTED)
                        .flex_1()
                        .min_w_0()
                        .text_right(),
                )
                .child(icon(CHEVRON_RIGHT, 16., || MUTED.rgba()));
            let row = focus_chrome(row, ctx, focused, || false, tokens::radius::SM);
            body = body.child(row);
        }
        (body, rows)
    }

    pub(super) fn phone_options(self, menu: Menu, tool: Option<Tool>) -> View {
        let ctx = self.shell.ui_ctx;
        let dismiss = move || self.menu_back(menu);
        let back = self.menu_parent_untracked().is_some();
        let caption = matches!(menu, Menu::Caption(_));
        let (count, cols) = self.phone_cells(menu);
        let labels = self.menu_labels.with(|labels| labels[..count].to_vec());
        let header = back || caption;
        let heading = move || {
            let mut row = view().flex_row().items_center().h(px(TARGET)).flex_none();
            if back {
                row = row.child(
                    kit::controls::icon_button(ctx, BACK, "返回", || false, || false, dismiss)
                        .test_id("player-options-back"),
                );
            }
            row = row.child(
                label(menu.title(), 15., PRIMARY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_1()
                    .min_w_0(),
            );
            if caption {
                for i in count..self.menu_labels.with(|items| items.len()) {
                    if let Some((id, glyph, name)) = self.captions.phone_action(i) {
                        row = row.child(
                            kit::controls::icon_button(
                                ctx,
                                glyph,
                                name,
                                move || self.shell.keys.get() && self.item.get() == i,
                                || false,
                                move || {
                                    self.shell.note_touch_input();
                                    self.choose(menu, i);
                                },
                            )
                            .test_id(id)
                            .tooltip(kit::controls::icon_hint(name)),
                        );
                    }
                }
            }
            row
        };
        let selected = self.checked.get();
        let (grid, rows) = if caption {
            self.caption_rows(menu, &labels)
        } else {
            (
                view()
                    .test_id("player-choice-grid")
                    .grid()
                    .grid_cols(cols as u16)
                    .w_full()
                    .children(labels.into_iter().enumerate().map(move |(i, name)| {
                        let active = selected == Some(i);
                        let focused = move || self.item.get() == i;
                        let cell = view()
                            .test_id(&format!("player-choice-{i}"))
                            .element_ref(&reveal_focused(ctx, focused))
                            .role(AccessibilityRole::Button)
                            .label(name.clone())
                            .accessibility_state(selection(active))
                            .min_w_0()
                            .h(px(TARGET))
                            .items_center()
                            .justify_center()
                            .on_press(move || {
                                self.shell.note_touch_input();
                                self.choose(menu, i);
                            })
                            .child(
                                label(name, 14., if active { ACCENT } else { PRIMARY })
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .max_w_full(),
                            );
                        focus_chrome(cell, ctx, focused, move || active, tokens::radius::SM)
                    })),
                count.div_ceil(cols),
            )
        };
        let empty = caption && count == 0;
        let content = view()
            .children((count > 0).then_some(grid))
            .children(empty.then(|| {
                view()
                    .h(px(TARGET))
                    .justify_center()
                    .items_center()
                    .child(label(
                        if self.captions_loading() {
                            "正在读取字幕…"
                        } else {
                            "暂无在线字幕"
                        },
                        13.,
                        MUTED,
                    ))
            }));
        let show_sr = menu == Menu::Video && self.shell.caps.super_resolution;
        let content = content.children(show_sr.then(|| self.phone_sr(count)));
        let body = view()
            .flex_1()
            .min_h_0()
            .children(header.then(heading))
            .child(scroll().flex_1().min_h_0().child(content));
        let height = TARGET * (rows + usize::from(empty) + usize::from(header)) as f32
            + if show_sr { TARGET + 6. } else { 0. };
        if let Some(tool) = tool {
            let room = signal(None::<f32>);
            let width: f32 = 294.;
            let panel =
                kit::transition::panel(ctx)
                    .test_id("player-options")
                    .w(move || px(width.min(ctx.get().safe_width() - 16.)))
                    .h(move || {
                        px((height + 18.).min(room.get().unwrap_or(ctx.get().viewport.height.0)))
                    })
                    .p(px(8.))
                    .child(body);
            ui_nsh_widgets::sheet::anchored_popover(
                self.triggers.anchor(tool),
                panel,
                || px(8.),
                room,
                |_| {},
                dismiss,
            )
        } else {
            self.phone_options_sheet(menu, height, body.px(px(12.)))
        }
    }

    pub(super) fn phone_options_sheet(
        self,
        menu: Menu,
        height: f32,
        body: impl IntoElement + Styled + 'static,
    ) -> View {
        let mut config = SheetConfig::new("player-options", menu.title())
            .translucent()
            .without_header();
        config.dim = false;
        config.content_height = Some(bottom_sheet_chrome(true) + height + 12.);
        adaptive_sheet(
            self.shell.ui_ctx,
            config,
            move || self.menu_back(menu),
            body.pb(px(8.)),
        )
    }
}
