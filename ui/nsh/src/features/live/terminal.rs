use super::*;
use ui_nsh_widgets::icons as glyph;

impl Room {
    pub(super) fn listen_terminal_volume(self) {
        on_host_event("giligili.terminal", move |request| {
            if request == "dismissModal" {
                if !matches!(
                    self.overlay.get_untracked(),
                    LiveOverlay::None | LiveOverlay::Locked
                ) {
                    self.set_overlay(LiveOverlay::None);
                    self.shell.clear_modal_slot(crate::ModalSlot::Live);
                }
                return;
            }
            let Some(value) = request.get("volume") else {
                return;
            };
            if self.overlay.get_untracked() == LiveOverlay::Locked {
                self.lock.reveal();
                return;
            }
            if !request.as_object().is_some_and(|data| data.len() == 1)
                || self.shell.terminal_adjustment_blocked()
                || self.overlay.get_untracked() != LiveOverlay::None
                || !self.stream.with_untracked(|state| {
                    state.status().is_some_and(|s| {
                        s.foreground && s.first_frame && !s.is_error() && !state.is_ended()
                    })
                })
            {
                return;
            }
            match self.levels.terminal_volume(value) {
                Ok(level) => {
                    self.levels.set_level(level, self.video);
                    self.levels.flash_volume();
                    self.reveal();
                }
                Err(message) => self.notify(message.into()),
            }
        });
    }

    pub(super) fn terminal_key(self, key: &str) -> Option<&str> {
        let mini = self.shell.terminal_mini.get_untracked();
        if mini && !matches!(key, "toggle" | "play" | "pause" | "volumeUp" | "volumeDown") {
            return None;
        }
        let modal = self.overlay.get_untracked() != LiveOverlay::None;
        match key {
            "volumeUp" | "volumeDown" if !modal => {
                use media_core::playback::VOLUME_STEP;
                self.levels.adjust(
                    if key == "volumeUp" {
                        VOLUME_STEP
                    } else {
                        -VOLUME_STEP
                    },
                    self.video,
                );
                self.reveal();
                None
            }
            "volumeUp" => Some("up"),
            "volumeDown" => Some("down"),
            "rewind" => Some("left"),
            "forward" => Some("right"),
            key => Some(key),
        }
    }

    pub(super) fn terminal_inset(self, top: bool) -> Points {
        let mini = self.shell.terminal_mini.get();
        if (top && mini)
            || self.overlay.get() == LiveOverlay::Locked
            || (!mini && self.full.get() && !self.visible.get())
        {
            px(0.)
        } else {
            crate::terminal_cell().height
        }
    }

    pub(super) fn terminal_control(self, tool: Tool, press: impl Fn() + 'static) -> View {
        let title = match tool {
            Tool::Previous => "上一个直播间",
            Tool::Next => "下一个直播间",
            Tool::Play => "播放或暂停",
            Tool::Refresh => "重新连接",
            Tool::Chat => "直播消息和弹幕",
            Tool::Quality => "画质与线路",
            Tool::Sound => "点击静音，滚轮调节音量，右键选择音量",
            Tool::More => "更多工具",
            Tool::Lock => "锁定控件",
            _ => return view(),
        };
        let focused = move || {
            self.shell.keys.get()
                && self.focus.get() == tool
                && self.overlay.get() == LiveOverlay::None
        };
        let playing = computed(move || self.stream.with(LiveStreamState::play_active));
        let selected = move || match tool {
            Tool::Play => !playing.get(),
            Tool::Chat => self.chat.enabled.get(),
            Tool::Sound => self.levels.silent(),
            _ => false,
        };
        let ink = move || {
            if selected() {
                tokens::ACCENT.rgba()
            } else if focused() {
                tokens::INK.rgba()
            } else if matches!(tool, Tool::Chat | Tool::Lock | Tool::Refresh) {
                tokens::MUTED.rgba()
            } else {
                tokens::INK.rgba()
            }
        };
        let graphic = glyph::terminal_graphics();
        let icon_only = graphic
            && matches!(
                tool,
                Tool::Previous
                    | Tool::Play
                    | Tool::Next
                    | Tool::Refresh
                    | Tool::Chat
                    | Tool::Sound
                    | Tool::More
                    | Tool::Lock
            );
        let cell = crate::terminal_cell();
        let button = target()
            .label(title)
            .when(tool != Tool::Sound, |v| {
                v.tooltip(kit::controls::icon_hint(title))
            })
            .accessibility_state(move || match tool {
                Tool::Chat | Tool::Sound => {
                    kit::controls::switch_state(selected(), focused(), true)
                }
                _ => selection(focused()),
            })
            .on_press(press)
            .bg(move || {
                if focused() {
                    tokens::SELECTION.rgba()
                } else {
                    transparent()
                }
            })
            .when(!icon_only, |v| {
                v.pr(move || {
                    let columns = self.stage_size.get()[0] / cell.width.0;
                    if columns >= 80. && !graphic {
                        cell.width * 2.
                    } else if columns < 52.
                        && matches!(tool, Tool::Sound | Tool::Quality | Tool::Chat)
                    {
                        px(0.)
                    } else {
                        cell.width
                    }
                })
            })
            .when(graphic, |v| {
                v.child(dynamic(move || {
                    let source = match tool {
                        Tool::Previous => glyph::PREV,
                        Tool::Next => glyph::NEXT,
                        Tool::Play => {
                            if playing.get() {
                                glyph::PAUSE
                            } else {
                                glyph::PLAY_SOLID
                            }
                        }
                        Tool::Refresh => glyph::REFRESH,
                        Tool::Chat => {
                            if selected() {
                                glyph::DANMAKU_ON
                            } else {
                                glyph::DANMAKU_OFF
                            }
                        }
                        Tool::Sound => {
                            if self.levels.silent() {
                                glyph::MUTE
                            } else {
                                glyph::SOUND
                            }
                        }
                        Tool::More => glyph::SETTINGS,
                        Tool::Lock => {
                            if self.overlay.get() == LiveOverlay::Locked {
                                glyph::LOCK
                            } else {
                                glyph::UNLOCK
                            }
                        }
                        _ => return None,
                    };
                    Some(glyph::terminal_icon(source, ink))
                }))
            })
            .when(!icon_only, |v| {
                v.child(
                    text(move || match tool {
                        Tool::Previous => "|◀".into(),
                        Tool::Next => "▶|".into(),
                        Tool::Play => if playing.get() { "Ⅱ" } else { "▶" }.into(),
                        Tool::Refresh => "重连".into(),
                        Tool::Chat => if self.expanded() { "弹幕" } else { "消息" }.into(),
                        Tool::Quality => {
                            if self.audio_only.get() {
                                "仅听".into()
                            } else {
                                self.quality.get()
                            }
                        }
                        Tool::Sound => {
                            if self.levels.silent() {
                                "静音".into()
                            } else {
                                format!("音量 {}%", self.levels.volume.get().level)
                            }
                        }
                        Tool::More => "更多".into(),
                        Tool::Lock if self.stage_size.get()[0] < 48. * cell.width.0 => "锁".into(),
                        Tool::Lock => "锁定".into(),
                        _ => String::new(),
                    })
                    .number_of_lines(1)
                    .text_color(ink)
                    .style_when(focused, |s| s.underline()),
                )
            });
        match tool {
            Tool::More => button.element_ref(&self.more_button).test_id("live-more"),
            Tool::Quality => button
                .element_ref(&self.quality_button)
                .test_id("live-quality"),
            Tool::Sound => button
                .element_ref(&self.volume_button)
                .tooltip(kit::controls::icon_hint(move || {
                    if self.levels.silent() {
                        "静音 · 点击取消静音，滚轮调节，右键选择".to_owned()
                    } else {
                        format!(
                            "音量 {}% · 点击静音，滚轮调节，右键选择",
                            self.levels.volume.get().level
                        )
                    }
                }))
                .on_wheel(move |e: &WheelEvent| self.wheel(e))
                .on_context_menu(move |_: &ContextMenuEvent| self.show_sound()),
            _ => button,
        }
    }

    pub(super) fn terminal_expand(self) -> View {
        let title = move || {
            if self.full.get() {
                "退出全屏"
            } else {
                "全屏"
            }
        };
        let button = target()
            .test_id("live-fullscreen")
            .label(title)
            .tooltip(kit::controls::icon_hint(title))
            .on_press(move || {
                self.shell.note_touch_input();
                self.set_full(!self.full.get_untracked());
            });
        if glyph::terminal_graphics() {
            button.child(dynamic(move || {
                let source = if self.full.get() {
                    glyph::SMALL
                } else {
                    glyph::BIG
                };
                glyph::terminal_icon(source, || tokens::INK.rgba())
            }))
        } else {
            button.child(label(
                move || if self.full.get() { "退出" } else { "全屏" },
                14.,
                tokens::INK,
            ))
        }
    }

    pub(super) fn terminal_hud(self) -> View {
        let mini = self.shell.terminal_mini;
        let bar = || {
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(crate::terminal_cell().width)
                .bg(tokens::CHROME)
        };
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::BoxNone)
            .child(when(
                move || !mini.get(),
                move || {
                    bar()
                        .child(icon_action(glyph::BACK, "‹", "返回", move || {
                            self.leave();
                            self.on_back.with(|f| f());
                        }))
                        .child(
                            label(move || self.title.get(), 14., tokens::INK)
                                .flex_1()
                                .min_w_0(),
                        )
                        .child(when(
                            move || self.stream.with(LiveStreamState::is_playing),
                            || label("● 直播", 14., tokens::ACCENT),
                        ))
                        .child(when(
                            move || matches!(self.stage_overlay(), StageOverlay::Paused),
                            || label("已暂停", 14., tokens::ACCENT),
                        ))
                        .child(when(
                            move || self.expanded() && self.chat.enabled.get(),
                            move || {
                                action("互动消息", move || {
                                    self.set_overlay(LiveOverlay::ChatTranscript)
                                })
                            },
                        ))
                },
            ))
            .child(self.shell.mini_surface(
                move || self.title.get(),
                move || self.terminal_inset(false),
                move |event| self.wheel(event),
                move || self.activate(Tool::Play),
            ))
            .child(view().flex_1().pointer_events(PointerEvents::None))
            .child(
                when(
                    move || mini.get(),
                    move || {
                        bar()
                            .px(crate::terminal_cell().width)
                            .child(self.control(Tool::Play))
                            .child(label("直播", 14., tokens::ACCENT).flex_1().min_w_0())
                            .child(action("还原", move || mini.set(false)))
                            .child(action("关闭", move || {
                                mini.set(false);
                                self.leave();
                                self.on_back.with(|f| f());
                            }))
                    },
                )
                .otherwise(move || self.large_controls().bg(tokens::CHROME)),
            )
    }
}

fn target() -> View {
    view()
        .role(AccessibilityRole::Button)
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .h(crate::terminal_cell().height)
        .hover(|v| v.bg(tokens::HOVER))
        .active(|v| v.bg(tokens::SELECTION))
        .focus_visible(|v| v.bg(tokens::ACCENT_FILL))
}

pub(super) fn action(caption: &'static str, press: impl Fn() + 'static) -> View {
    target()
        .label(caption)
        .on_press(press)
        .child(label(caption, 14., tokens::INK))
}

pub(super) fn icon_action(
    source: &'static str,
    fallback: &'static str,
    title: &'static str,
    press: impl Fn() + 'static,
) -> View {
    let button = target()
        .label(title)
        .tooltip(kit::controls::icon_hint(title))
        .on_press(press);
    if glyph::terminal_graphics() {
        button.child(glyph::terminal_icon(source, || tokens::INK.rgba()))
    } else {
        button.child(label(fallback, 14., tokens::INK))
    }
}
