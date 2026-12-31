use super::*;
use crate::policy::UiContext;
use nsh_core::{TouchEvent, TouchPhase};
use ui_model::shortcuts::Shortcut;

use crate::sidebar::{Resize, width_handle};
use nsh_client::preferences::{MINI_COLUMNS_MAX, MINI_COLUMNS_MIN};

#[derive(Clone, Copy, PartialEq)]
struct MiniSize {
    columns: u16,
    rows: u16,
    maximum: u16,
}

impl MiniSize {
    fn fit(width: f32, height: f32, ratio: f32, preferred: Option<u16>) -> Self {
        let available = height.floor().max(5.);
        let min = f32::from(MINI_COLUMNS_MIN);
        let max = (width * 0.76)
            .min((available - 2.) / ratio)
            .floor()
            .clamp(min, f32::from(MINI_COLUMNS_MAX));
        let adaptive = (width * 0.43).min(available * 1.4).round().clamp(min, 44.);
        let cols = preferred.map_or(adaptive, f32::from).clamp(min, max);
        let rows = (2. + (cols * ratio).round()).min(available);
        Self {
            columns: cols as u16,
            rows: rows as u16,
            maximum: max as u16,
        }
    }

    fn read(shell: Shell, policy: UiContext) -> Self {
        let cell = crate::terminal_cell();
        let room = policy.viewport;
        let ratio = shell
            .terminal_cell
            .get()
            .filter(|[w, h]| *w > 0 && *h > 0)
            .map_or(0.5, |[w, h]| w as f32 / h as f32);
        Self::fit(
            ((room.width.0 - policy.rail_width()) / cell.width.0 - 2.).max(1.),
            ((room.height.0 - policy.top_bar_height()) / cell.height.0 - 3.).max(5.),
            ratio * 9. / 16.,
            shell.sidebars.mini_columns(shell),
        )
    }

    fn adjusted(self, delta: i16) -> u16 {
        self.columns
            .saturating_add_signed(delta)
            .clamp(MINI_COLUMNS_MIN, self.maximum)
    }
}

fn mini_size(shell: Shell, policy: UiContext) -> [f32; 2] {
    let size = MiniSize::read(shell, policy);
    let cell = crate::terminal_cell();
    [
        (policy.viewport.width.0 - cell.width.0 * 2.)
            .max(cell.width.0)
            .min(cell.width.0 * f32::from(size.columns)),
        (policy.viewport.height.0 - cell.height.0 * 3.)
            .max(cell.height.0)
            .min(cell.height.0 * f32::from(size.rows)),
    ]
}

#[derive(Clone, Copy)]
struct MiniPosition {
    preferred: Signal<[f32; 2]>,
    title: Signal<String>,
}

impl MiniPosition {
    fn next(self, shell: Shell) {
        let area = MiniArea::read(shell, shell.policy_untracked());
        let next = area.next(self.preferred.get_untracked());
        self.preferred.set(next);
    }
}

#[derive(Clone, Copy)]
struct MiniArea {
    start: [f32; 2],
    extent: [f32; 2],
    cell: [f32; 2],
}

impl MiniArea {
    fn read(shell: Shell, policy: UiContext) -> Self {
        let cell = crate::terminal_cell();
        let [inner_w, inner_h] = mini_size(shell, policy);
        let cell = [cell.width.0, cell.height.0];
        let w = policy.viewport.width.0.min(inner_w + cell[0] * 2.);
        let h = policy.viewport.height.0.min(inner_h + cell[1] * 3.);
        let end = [policy.viewport.width.0 - w, policy.viewport.height.0 - h];
        let start = [
            policy.rail_width().min(end[0]),
            policy.top_bar_height().min(end[1]),
        ];
        let extent = [(end[0] - start[0]).max(0.), (end[1] - start[1]).max(0.)];
        Self {
            start,
            extent,
            cell,
        }
    }

    fn offsets(self, position: [f32; 2]) -> [f32; 4] {
        let [x, y] = std::array::from_fn(|axis| {
            let step = self.cell[axis];
            (position[axis] * self.extent[axis] / step).round() * step
        });
        [
            self.start[0] + x,
            self.start[1] + y,
            self.extent[0] - x,
            self.extent[1] - y,
        ]
    }

    fn next(self, position: [f32; 2]) -> [f32; 2] {
        let [x, y] = position.map(f32::round);
        if self.extent[0] == 0. {
            [position[0], 1. - y]
        } else if self.extent[1] == 0. {
            [1. - x, position[1]]
        } else {
            [1. - y, x]
        }
    }

    fn moved(self, origin: [f32; 2], delta: [f32; 2], snap: bool) -> [f32; 2] {
        std::array::from_fn(|axis| {
            let extent = self.extent[axis];
            if extent <= 0. {
                return origin[axis];
            }
            let value = (origin[axis] + delta[axis] / extent).clamp(0., 1.);
            let threshold = self.cell[axis] * [3., 2.][axis];
            if snap && value.min(1. - value) * extent <= threshold {
                value.round()
            } else {
                value
            }
        })
    }
}

pub(in crate::features) fn window_frame(shell: Shell, make: impl FnOnce() -> View) -> View {
    if !crate::terminal() {
        return make();
    }
    let position = signal([1.; 2]);
    let mini = MiniPosition {
        preferred: position,
        title: signal(String::new()),
    };
    provide_context(mini);
    on_host_event("giligili.terminal", move |request| {
        if !shell.terminal_mini.get_untracked() {
            return;
        }
        match request.as_str() {
            Some("miniCorner") => mini.next(shell),
            Some("miniLarger" | "miniSmaller") => {
                let size = untracked(|| MiniSize::read(shell, shell.policy_untracked()));
                let width = size.adjusted(if request == "miniLarger" { 4 } else { -4 });
                if width != size.columns {
                    shell.sidebars.commit_mini(shell, Some(width));
                }
            }
            Some("miniAuto") => shell.sidebars.commit_mini(shell, None),
            _ => {}
        }
    });
    let offsets = computed(move || {
        if shell.terminal_mini.get() {
            let area = MiniArea::read(shell, shell.policy());
            area.offsets(position.get())
        } else {
            [0.; 4]
        }
    });
    let mini_active = move || shell.terminal_mini.get();
    let show_corner = move || MiniSize::read(shell, shell.policy()).columns >= 26;
    let cell = crate::terminal_cell();
    view()
        .absolute()
        .inset_0()
        .left(move || px(offsets.get()[0]))
        .top(move || px(offsets.get()[1]))
        .right(move || px(offsets.get()[2]))
        .bottom(move || px(offsets.get()[3]))
        .bg(tokens::BG)
        .border(move || px(if mini_active() { 1. } else { 0. }))
        .border_color(tokens::BORDER)
        .rounded(move || {
            px(if mini_active() {
                tokens::radius::SM
            } else {
                0.
            })
        })
        .overflow_hidden()
        .child(
            view()
                .flex_1()
                .w_full()
                .h_full()
                .flex_col()
                .bg(move || {
                    if mini_active() {
                        tokens::CHROME.rgba()
                    } else {
                        tokens::BG.rgba()
                    }
                })
                .overflow_hidden()
                .child(when(mini_active, move || {
                    view()
                        .flex_none()
                        .w_full()
                        .h(cell.height)
                        .relative()
                        .bg(tokens::CHROME)
                        .child(
                            view()
                                .size_full()
                                .flex_row()
                                .items_center()
                                .px(cell.width)
                                .gap(cell.width)
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w_0()
                                        .h(cell.height)
                                        .justify_center()
                                        .on_press(move || shell.terminal_mini.set(false))
                                        .child(label(move || mini.title.get(), 14., tokens::INK)),
                                )
                                .child(when(show_corner, move || {
                                    view()
                                        .flex_none()
                                        .h(cell.height)
                                        .items_center()
                                        .justify_center()
                                        .hover(|v| v.bg(tokens::HOVER))
                                        .on_press(move || mini.next(shell))
                                        .child(label("换角", 14., tokens::MUTED))
                                })),
                        )
                        .child(resize_grip(shell, position))
                }))
                .child(
                    view()
                        .flex_1()
                        .w_full()
                        .min_h_0()
                        .relative()
                        .overflow_hidden()
                        .child(make()),
                ),
        )
}

fn resize_grip(shell: Shell, position: Signal<[f32; 2]>) -> View {
    let cell = crate::terminal_cell();
    let size = computed(move || MiniSize::read(shell, shell.policy()));
    let hovered = signal(false);
    let grip_width = cell.width * 2.;
    let on_left = move || position.get()[0] >= 0.5;
    let state = shell.sidebars;
    let down = stored(None::<(MiniSize, bool)>);
    let handle = view()
        .absolute()
        .top_0()
        .w(grip_width)
        .h(cell.height)
        .test_id("mini-resize")
        .label("调整小窗宽度")
        .tooltip(kit::controls::icon_hint("左右拖动调整宽度，双击自动适应"))
        .style_when(on_left, |v| v.left_0())
        .style_when(move || !on_left(), |v| v.right_0())
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .hover(|v| v.bg(tokens::SELECTION))
        .child(when(hovered, move || {
            view()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .child(label("↔", 14., tokens::MUTED))
        }));
    on_host_event("giligili.terminalFocus", move |value| {
        if value.as_bool() == Some(false) {
            down.replace(None);
            state.preview_mini(None);
        }
    });
    width_handle(
        handle,
        shell,
        move || {
            let anchor = position.get_untracked();
            let size = size.get_untracked();
            down.replace(Some((size, anchor[0] >= 0.5)));
            f32::from(size.columns)
        },
        move |event| match event {
            Resize::Cancel => {
                down.replace(None);
                state.preview_mini(None);
            }
            Resize::Reset => state.commit_mini(shell, None),
            Resize::Drag { delta, end, .. } => {
                let Some((start, left)) = down.get() else {
                    return;
                };
                let amount = if left { -delta } else { delta } / cell.width.0;
                let next = start.adjusted(amount.round() as i16);
                if !end {
                    state.preview_mini(Some(next));
                } else {
                    down.replace(None);
                    if next != start.columns {
                        state.commit_mini(shell, Some(next));
                    } else {
                        state.preview_mini(None);
                    }
                }
            }
        },
    )
}

impl Shell {
    pub(in crate::features) fn mini_surface(
        self,
        title: impl Fn() -> String + Copy + 'static,
        inset: impl Fn() -> Points + Copy + 'static,
        wheel: impl Fn(&WheelEvent) + Copy + 'static,
        click: impl Fn() + Copy + 'static,
    ) -> impl IntoElement {
        let position = use_context::<MiniPosition>();
        when(
            move || self.terminal_mini.get(),
            move || {
                let MiniPosition {
                    preferred: position,
                    title: caption,
                } = position?;
                effect(move || caption.set(title()));
                let drag = stored(None);
                Some(
                    view()
                        .test_id("mini-surface")
                        .focusable(false)
                        .absolute()
                        .inset_0()
                        .bottom(inset)
                        .pointer_events(PointerEvents::BoxOnly)
                        .on_wheel(wheel)
                        .on_touch(move |event: &TouchEvent| {
                            if event.phase == TouchPhase::Cancel {
                                if let Some((_, start, _)) = drag.replace(None) {
                                    position.set(start);
                                }
                                return;
                            }
                            let Some(point) = event.points.first() else {
                                return;
                            };
                            let page = [point.page.x.0, point.page.y.0];
                            if event.phase == TouchPhase::Start {
                                let start = position.get_untracked();
                                drag.replace(Some((page, start, false)));
                                return;
                            }
                            let Some((down, start, active)) = drag.get() else {
                                return;
                            };
                            let area = MiniArea::read(self, self.policy_untracked());
                            let delta = [page[0] - down[0], page[1] - down[1]];
                            let moved = active
                                || delta[0].abs() >= area.cell[0]
                                || delta[1].abs() >= area.cell[1];
                            let end = event.phase == TouchPhase::End;
                            if end {
                                drag.replace(None);
                            } else if moved && !active {
                                drag.replace(Some((down, start, true)));
                            }
                            if moved {
                                position.set(area.moved(start, delta, end));
                            } else if end {
                                self.note_touch_input();
                                click();
                            }
                        }),
                )
            },
        )
    }
}

pub(super) fn panel_height(frame: Memo<Layout>, summary: bool) -> impl FnOnce(View) -> View {
    move |panel| {
        if crate::terminal() {
            panel.bottom(move || {
                let g = frame.get();
                let extra = if summary {
                    g.player_h + g.summary_h
                } else {
                    g.h
                };
                px((window().height.0 - g.y - extra).max(0.))
            })
        } else {
            panel.h(move || {
                px(if summary {
                    frame.get().summary_h
                } else {
                    frame.get().panel().3
                })
            })
        }
    }
}

pub(super) fn layer() -> View {
    if crate::terminal() {
        view().absolute().inset_0()
    } else {
        view().size_full()
    }
}

pub(super) fn mini(shell: Shell, policy: UiContext) -> Layout {
    let [w, h] = mini_size(shell, policy);
    Layout {
        w,
        h,
        player_w: w,
        player_h: h,
        x: 0.,
        y: 0.,
        summary_h: 0.,
        two_pane: false,
    }
}

fn inline_for_row(mut frame: Layout, row: f32, reading_lower: bool) -> Layout {
    let row = row.max(1.);
    if !frame.two_pane {
        frame.y += row;
        frame.h = (frame.h - row).max(row);
    }
    let reserved = if frame.two_pane {
        if reading_lower { 12. } else { 10. }
    } else {
        12.
    };
    let min_player = (14. * row)
        .max(frame.h * 0.50)
        .min((frame.h - 6. * row).max(row));
    let max = (frame.h - reserved * row).max(min_player).min(frame.h);
    let video = frame.player_w / media_core::playback::ASPECT_RATIO;
    let ideal = ((video + 2. * row).min(max) / row).round() * row;
    let floor = (min_player.min(frame.h) / row).floor() * row;
    frame.player_h = ideal.max(floor).clamp(row, frame.h);
    frame.summary_h = if frame.two_pane {
        (frame.h - frame.player_h).max(0.)
    } else {
        (5. * row).min((frame.h - frame.player_h).max(0.))
    };
    frame
}

pub(super) fn inline(frame: Layout, reading_lower: bool) -> Layout {
    inline_for_row(frame, crate::terminal_cell().height.0, reading_lower)
}

pub(in crate::features) fn playback_shortcut(key: &str) -> bool {
    matches!(
        nsh_client::preferences::keyboard::resolve(key),
        Some(
            Shortcut::Mute
                | Shortcut::RateUp
                | Shortcut::RateDown
                | Shortcut::RateNormal
                | Shortcut::Danmaku
                | Shortcut::Captions
                | Shortcut::NextEpisode
                | Shortcut::PreviousEpisode
                | Shortcut::Repeat
                | Shortcut::SkipSegment
        )
    )
}

impl Details {
    pub(super) fn terminal_row_menu(self, tab: Tab, index: usize) -> bool {
        match tab {
            Tab::Related if self.workspace.actions().is_some() => {
                self.more_related(index);
                true
            }
            Tab::Comments => self.discussion.more_with_login(
                index,
                move || self.discussion.open(index),
                move || self.action_login(),
            ),
            Tab::Danmaku if let Some(panel) = self.workspace.actions() => {
                panel.row_menu(self, index);
                true
            }
            Tab::Queue if self.player.drawer_tab_untracked().is_some() => {
                self.player.end_options();
                untracked(|| self.player.menu_open())
            }
            Tab::Parts | Tab::Collection if self.player.drawer_tab_untracked().is_some() => {
                self.player.key("menu");
                true
            }
            _ => false,
        }
    }

    pub(super) fn terminal_key(self, key: &str) -> Option<&str> {
        let mini = self.shell.terminal_mini.get_untracked();
        if !mini && self.shell.terminal_modal_untracked() {
            return Some(match key {
                "volumeUp" => "up",
                "volumeDown" => "down",
                "rewind" => "left",
                "forward" => "right",
                other => other,
            });
        }
        if key == "forwardDown" {
            if !mini {
                self.player.terminal_forward();
            }
            return None;
        }
        if matches!(key, "volumeUp" | "volumeDown")
            || mini
                && matches!(
                    key,
                    "toggle" | "pause" | "play" | "rewind" | "forward" | "previous" | "next"
                )
        {
            self.player.key(key);
            return None;
        }
        (!mini).then_some(key)
    }
}

#[cfg(test)]
mod tests {
    use super::{MINI_COLUMNS_MAX, MINI_COLUMNS_MIN, MiniArea, MiniSize};

    #[test]
    fn automatic_and_manual_mini_sizes_fit_and_restore() {
        let preferred = Some(56);
        let fit =
            |width, height, chosen| MiniSize::fit(width, height, 10. / 22. * 9. / 16., chosen);
        assert_eq!(fit(108., 36., None).columns, 44);
        assert_eq!(fit(108., 36., preferred).columns, 56);
        let narrow = fit(54., 21., preferred);
        assert_eq!(narrow.columns, 41);
        assert_eq!(narrow.adjusted(4), 41);
        assert_eq!(narrow.adjusted(-4), 37);
        assert_eq!(fit(108., 36., preferred).columns, 56);
        assert_eq!(fit(216., 80., Some(u16::MAX)).columns, MINI_COLUMNS_MAX);
        assert_eq!(fit(42., 12., Some(0)).columns, MINI_COLUMNS_MIN);
        assert!(fit(180., 14., preferred).rows <= 14);
    }

    const AREA: MiniArea = MiniArea {
        start: [96., 32.],
        extent: [640., 320.],
        cell: [8., 16.],
    };

    #[test]
    fn mini_drag_snap_and_resize() {
        let moved = AREA.moved([1., 1.], [-624., -160.], false);
        assert_eq!(AREA.offsets(moved), [112., 192., 624., 160.]);
        let dropped = AREA.moved([1., 1.], [-624., -160.], true);
        assert_eq!(AREA.offsets(dropped), [96., 192., 640., 160.]);
        let small = MiniArea {
            extent: [0., 160.],
            ..AREA
        };
        assert_eq!(small.offsets(dropped), [96., 112., 0., 80.]);
        assert_eq!(small.moved([1., 1.], [-300., -500.], true), [1., 0.]);
    }

    #[test]
    fn mini_corners_cycle_without_repeating_a_constrained_axis() {
        let mut position = [1., 1.];
        for expected in [[0., 1.], [0., 0.], [1., 0.], [1., 1.]] {
            position = AREA.next(position);
            assert_eq!(position, expected);
        }
        let narrow = MiniArea {
            extent: [0., 160.],
            ..AREA
        };
        assert_eq!(narrow.next(position), [1., 0.]);
        assert_eq!(narrow.next(narrow.next(position)), position);
    }

    #[test]
    fn inline_keeps_player_floor_when_expanding_lower_pane() {
        let row = 16.;
        let base = super::Layout {
            w: 1024.,
            h: 31. * row,
            player_w: 704.,
            player_h: 396.,
            x: 0.,
            y: 0.,
            summary_h: 0.,
            two_pane: true,
        };
        let normal = super::inline_for_row(base, row, false);
        let expanded = super::inline_for_row(base, row, true);
        assert_eq!(normal.player_h, 21. * row);
        assert_eq!(normal.summary_h, 10. * row);
        assert_eq!(expanded.player_h, 19. * row);
        assert_eq!(expanded.summary_h, 12. * row);
        assert!(expanded.player_h >= base.h * 0.50);

        let short = super::Layout {
            h: 24. * row,
            ..base
        };
        let short_expanded = super::inline_for_row(short, row, true);
        assert!(short_expanded.player_h >= 14. * row);
        assert_eq!(short_expanded.player_h + short_expanded.summary_h, short.h);

        let narrow = super::Layout {
            w: 512.,
            h: 32. * row,
            player_w: 512.,
            player_h: 288.,
            x: 0.,
            y: 0.,
            summary_h: 0.,
            two_pane: false,
        };
        let stacked = super::inline_for_row(narrow, row, true);
        assert_eq!(stacked.summary_h, 5. * row);
        assert!(stacked.player_h >= 14. * row);
        assert!(stacked.player_h + stacked.summary_h < stacked.h);
    }
}
