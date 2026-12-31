use super::*;
use crate::kit::{
    controls::{joined_segments, switch_indicator},
    sheet::step_slider,
};
use Control::{
    Advanced, Area, Bottom, Colored, Enabled, FullscreenSize, Merge, Opacity, Scroll, Subjects,
    Top, Weight, WindowSize,
};

fn line() -> View {
    view()
        .flex_none()
        .h(move || px(1. / pixel_ratio().max(1.)))
        .bg(tokens::hairline)
}

fn row() -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .h(px(36.))
        .px(px(4.))
}

fn named(name: &'static str) -> View {
    row().child(
        text(name)
            .w(px(62.))
            .text_size(px(13.))
            .text_color(tokens::INK),
    )
}

fn button(label: &'static str, action: impl Fn() + 'static) -> View {
    view()
        .role(AccessibilityRole::Button)
        .label(label)
        .on_press(action)
        .h(px(32.))
        .min_w(px(32.))
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .child(text(label).text_size(px(13.)).text_color(tokens::INK))
}

pub(in crate::features) fn danmaku_appearance(
    shell: Shell,
    read: impl Fn() -> Comments + Copy + 'static,
    size: Control,
    live: bool,
    change: impl Fn(Comments) + Copy + 'static,
) -> View {
    let height = if live { tokens::MIN_TOUCH_TARGET } else { 36. };
    let commit = move |next| {
        shell.note_touch_input();
        change(next);
    };
    let adjust = move |c: Control, name: &'static str| {
        let (lo, hi) = c.slider_range();
        let step = c.slider_step();
        let speed = c == Control::Duration;
        let id = match (live, c) {
            (true, Opacity) => "live-danmaku-opacity",
            (true, Control::Duration) => "live-danmaku-speed",
            (true, _) => "live-danmaku-size",
            (false, Opacity) => "player-danmaku-opacity",
            (false, Control::Duration) => "player-danmaku-speed",
            _ => "player-danmaku-size",
        };
        let index = move |v: u16| {
            let raw = v.clamp(lo, hi);
            let offset = if speed { hi - raw } else { raw - lo };
            (offset + step / 2) / step
        };
        let current = move || c.slider_value(&read());
        let apply = move |v| {
            let mut next = untracked(read);
            c.set_slider(&mut next, v);
            commit(next);
        };
        named(name).h(px(height)).child(
            step_slider(
                shell.ui_ctx,
                id,
                name,
                (hi - lo) / step,
                move || index(current()),
                move || c.slider_label(current()),
                || false,
                move |v| index(c.slider_from_display(v)),
                move |i| apply(if speed { hi - i * step } else { lo + i * step }),
            )
            .flex_1()
            .px(px(0.))
            .h(px(height)),
        )
    };
    let terminal = crate::terminal();
    let areas = ["1/4", "半屏", "3/4", "全屏"]
        .into_iter()
        .enumerate()
        .map(move |(i, label)| {
            let active = move || Area.selected(&read()) == i;
            let select = move || {
                let mut next = untracked(read);
                Area.apply(&mut next, i);
                commit(next);
            };
            if terminal {
                return view()
                    .role(AccessibilityRole::Button)
                    .label(label)
                    .accessibility_state(move || AccessibilityState {
                        selected: active(),
                        ..Default::default()
                    })
                    .on_press(select)
                    .flex_1()
                    .h(px(28.))
                    .min_w(px(32.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(move || {
                        if active() {
                            tokens::ACCENT.rgba().opacity(0.26)
                        } else {
                            tokens::INK.rgba().opacity(0.05)
                        }
                    })
                    .hover(|v| v.bg(tokens::HOVER))
                    .child(
                        text(move || {
                            if active() {
                                format!("✓{label}")
                            } else {
                                label.to_owned()
                            }
                        })
                        .number_of_lines(1)
                        .text_size(px(13.))
                        .text_color(move || {
                            if active() {
                                tokens::ACCENT
                            } else {
                                tokens::MUTED
                            }
                            .rgba()
                        }),
                    );
            }
            button(label, select)
                .accessibility_state(move || selection(active()))
                .flex_1()
                .h(px(if live { 36. } else { 28. }))
                .bg(move || {
                    if active() {
                        tokens::ACCENT.rgba().opacity(0.19)
                    } else {
                        tokens::INK.rgba().opacity(0.05)
                    }
                })
                .opacity(move || if active() { 1. } else { 0.48_f32 })
        });
    view()
        .flex_none()
        .child(adjust(Opacity, "不透明度"))
        .child(adjust(size, "弹幕字号"))
        .child(adjust(Control::Duration, "滚动速度"))
        .child(named("显示区域").h(px(height)).children(areas))
}

impl Player {
    pub(super) fn edit_comment(self, change: impl FnOnce(&mut Comments)) {
        let mut next = self.danmaku.get_untracked();
        let old = next.clone();
        change(&mut next);
        if old == next {
            return;
        }
        self.triggers.feedback.set("");
        self.danmaku.set(next.clone());
        if old.enabled() != next.enabled() {
            self.comments_changed();
        } else if next.enabled() {
            if old.avoid_subjects() != next.avoid_subjects() {
                self.check_subjects(self.position());
            }
            self.draw_layers(self.position());
        }
    }

    fn toggle_comment(self, c: Control, name: &'static str) -> View {
        let checked = move || self.danmaku.with(|p| c.selected(p) == 1);
        row()
            .role(AccessibilityRole::Button)
            .label(name)
            .when_some(Control::ALL.iter().position(|v| *v == c), |row, index| {
                row.test_id(&format!("player-choice-{index}"))
            })
            .accessibility_state(move || kit::controls::switch_state(checked(), false, true))
            .on_press(move || {
                self.shell.note_touch_input();
                self.edit_comment(|p| c.apply(p, 1 - c.selected(p)))
            })
            .child(
                text(name)
                    .flex_1()
                    .text_size(px(13.))
                    .text_color(tokens::INK),
            )
            .child(switch_indicator(self.shell.ui_ctx, checked))
    }

    fn save_comments(self) {
        let feedback = self.triggers.feedback;
        let t = self.triggers;
        if t.saving.get_untracked() {
            return;
        }
        self.levels.flush_volume();
        let expected = self.shell.preferences.get_untracked();
        let mut next = expected.clone();
        next.danmaku = self.danmaku.get_untracked();
        let client = self.shell.client.get();
        t.saving.set(true);
        t.save.start(async move {
            let ok = client.update_preferences(expected, next).await.is_ok();
            self.shell.preferences.set(client.preferences());
            t.saving.set(false);
            feedback.set(if ok {
                "✓ 已设为全局"
            } else {
                "保存失败，请重试"
            });
            timer(std::time::Duration::from_millis(1500)).await;
            feedback.set("");
        });
    }

    fn comment_types(self) -> View {
        let types = [
            (Scroll, "滚动"),
            (Top, "顶部"),
            (Bottom, "底部"),
            (Colored, "彩色"),
            (Advanced, "高级"),
        ];
        let terminal = crate::terminal();
        let shown =
            move |(control, _): (Control, &str)| self.danmaku.with(|p| control.selected(p) == 0);
        let group = joined_segments(&types, shown, |item @ (control, label)| {
            view()
                .role(AccessibilityRole::Button)
                .label(format!("显示{label}弹幕"))
                .accessibility_state(move || AccessibilityState {
                    selected: shown(item),
                    ..Default::default()
                })
                .flex_1()
                .min_w_0()
                .h(px(28.))
                .hit_slop(EdgeInsets {
                    top: px(4.),
                    bottom: px(4.),
                    ..Default::default()
                })
                .items_center()
                .justify_center()
                .bg(move || {
                    if shown(item) {
                        tokens::ACCENT.rgba().opacity(0.19)
                    } else {
                        tokens::transparent()
                    }
                })
                .hover(|v| v.bg(tokens::HOVER))
                .active(|v| v.bg(tokens::PRESSED))
                .focus_visible(|v| v.border_1().border_color(tokens::FOCUS_RING))
                .on_press(move || {
                    self.shell.note_touch_input();
                    self.edit_comment(|p| control.apply(p, 1 - control.selected(p)));
                })
                .child(
                    text(move || {
                        if terminal {
                            if shown(item) {
                                format!("✓{label}")
                            } else {
                                format!(" {label}")
                            }
                        } else {
                            label.to_owned()
                        }
                    })
                    .number_of_lines(1)
                    .text_size(px(13.))
                    .text_color(move || {
                        if shown(item) {
                            tokens::ACCENT
                        } else {
                            tokens::MUTED
                        }
                        .rgba()
                    }),
                )
        });
        named("显示类型").child(
            group
                .flex_1()
                .min_w_0()
                .rounded(px(tokens::radius::SM))
                .bg(move || tokens::INK.rgba().opacity(0.05)),
        )
    }

    pub(super) fn inline_comments(self) -> View {
        let feedback = self.triggers.feedback;
        let changed = move || {
            self.shell
                .preferences
                .with(|p| p.danmaku != self.danmaku.get())
        };
        let mut body = view().flex_col();
        if !self.danmaku.get_untracked().enabled() {
            body = body.child(self.toggle_comment(Enabled, "显示弹幕"));
        }
        body = body
            .child(danmaku_appearance(
                self.shell,
                move || self.danmaku.get(),
                if self.is_fullscreen_untracked() {
                    FullscreenSize
                } else {
                    WindowSize
                },
                false,
                move |next| self.edit_comment(|p| *p = next),
            ))
            .child(line())
            .child(self.comment_types())
            .child(line());
        let step = move |up| {
            self.shell.note_touch_input();
            self.edit_comment(|p| {
                let n = Weight.selected(p);
                Weight.apply(
                    p,
                    if up {
                        (n + 1).min(11)
                    } else {
                        n.saturating_sub(1)
                    },
                )
            })
        };
        body = body
            .child(
                named("屏蔽等级")
                    .child(view().flex_1())
                    .child(button("−", move || step(false)))
                    .child(
                        text(move || self.danmaku.with(|p| Weight.selected(p).to_string()))
                            .font_family("monospace")
                            .text_size(px(13.))
                            .text_color(tokens::INK),
                    )
                    .child(button("+", move || step(true))),
            )
            .child(self.toggle_comment(Subjects, "避开人物"))
            .child(self.toggle_comment(Merge, "合并重复弹幕"));
        view()
            .flex_1()
            .min_h_0()
            .child(scroll().flex_1().min_h_0().child(body))
            .child(line())
            .child(
                row()
                    .child(
                        view()
                            .flex_1()
                            .justify_center()
                            .h_full()
                            .on_press(move || {
                                self.shell.note_touch_input();
                                if changed() {
                                    self.save_comments()
                                }
                            })
                            .child(
                                text(move || {
                                    if !feedback.get().is_empty() {
                                        feedback.get()
                                    } else if self.triggers.saving.get() {
                                        "保存中…"
                                    } else if changed() {
                                        "设为全局默认"
                                    } else {
                                        "已同步全局默认"
                                    }
                                })
                                .text_color(move || {
                                    if changed() {
                                        tokens::ACCENT.rgba()
                                    } else {
                                        tokens::MUTED.rgba()
                                    }
                                })
                                .text_size(px(13.)),
                            ),
                    )
                    .child(button("更多设置 ›", move || {
                        self.shell.note_touch_input();
                        self.set_surface(PlayerSurface::Settings);
                    })),
            )
    }

    pub(super) fn light_available(self) -> bool {
        !self.shell.tv
            && !self.audio_only()
            && (self.levels.light.get_untracked().is_some()
                || self.with_native_untracked(|s| s.and_then(|s| s.system_light).is_some()))
    }

    pub(super) fn sound_title(self) -> &'static str {
        if self.light_available() {
            "声音与亮度"
        } else {
            Menu::Sound.title()
        }
    }

    pub(super) fn inline_sound(self) -> View {
        let level = move || self.levels.volume.get().level;
        let light = move || {
            u16::from(
                self.levels
                    .light
                    .get()
                    .or_else(|| self.with_native(|s| s.and_then(|s| s.system_light)))
                    .unwrap_or(100),
            )
        };
        view().flex_1().min_h_0().child(
            scroll()
                .flex_1()
                .min_h_0()
                .child(
                    row()
                        .child({
                            let mute = view()
                                .items_center()
                                .justify_center()
                                .on_press(move || {
                                    self.shell.note_touch_input();
                                    self.toggle_mute();
                                })
                                .test_id("player-choice-0")
                                .role(AccessibilityRole::Button)
                                .accessibility_state(move || {
                                    kit::controls::switch_state(self.silent(), false, true)
                                })
                                .label("静音");
                            if crate::terminal() {
                                let cell = crate::terminal_cell();
                                let mute = mute
                                    .h(cell.height)
                                    .tooltip(crate::kit::controls::icon_hint("静音"))
                                    .hover(|v| v.bg(tokens::HOVER));
                                if ui_nsh_widgets::icons::terminal_graphics() {
                                    mute.w(cell.width * 3.).child(dynamic(move || {
                                        let muted = self.silent();
                                        ui_nsh_widgets::icons::terminal_icon(
                                            if muted { tokens::icons::MUTE } else { SOUND },
                                            move || {
                                                if muted {
                                                    tokens::ACCENT.rgba()
                                                } else {
                                                    tokens::INK.rgba()
                                                }
                                            },
                                        )
                                    }))
                                } else {
                                    mute.px(cell.width).child(
                                        text(move || if self.silent() { "已静音" } else { "静音" })
                                            .number_of_lines(1)
                                            .text_color(move || {
                                                if self.silent() {
                                                    tokens::ACCENT
                                                } else {
                                                    tokens::MUTED
                                                }
                                                .rgba()
                                            }),
                                    )
                                }
                            } else {
                                mute.size(px(32.)).child(dynamic(move || {
                                    icon(
                                        if self.silent() {
                                            tokens::icons::MUTE
                                        } else {
                                            SOUND
                                        },
                                        18.,
                                        || tokens::INK.rgba(),
                                    )
                                }))
                            }
                        })
                        .child(
                            kit::sheet::volume_slider(
                                self.shell.ui_ctx,
                                "player-volume",
                                level,
                                || false,
                                move |v| {
                                    self.shell.note_touch_input();
                                    self.set_level(v);
                                },
                            )
                            .flex_1()
                            .px(px(0.))
                            .h(px(36.)),
                        ),
                )
                .children(self.light_available().then(|| {
                    view().child(line()).child(
                        row()
                            .child(
                                button("☀", move || {
                                    self.shell.note_touch_input();
                                    self.levels.light.set(None);
                                })
                                .label("亮度恢复跟随系统"),
                            )
                            .child(
                                step_slider(
                                    self.shell.ui_ctx,
                                    "player-brightness",
                                    "亮度",
                                    95,
                                    move || light().saturating_sub(5),
                                    move || format!("{}%", light()),
                                    || false,
                                    |v| ui_model::settings::snap_numeric(v, (5, 100, 1)) - 5,
                                    move |v| {
                                        self.shell.note_touch_input();
                                        self.levels.light.set(Some((v + 5) as u8));
                                    },
                                )
                                .flex_1()
                                .px(px(0.))
                                .h(px(36.)),
                            ),
                    )
                })),
        )
    }
}
