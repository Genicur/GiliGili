use super::*;
use crate::features::output::Levels;
use crate::kit::player_chrome::status_overlay;
use ui_model::format::{format_time, seek_position};
use ui_nsh_widgets::{icons as glyph, player::timeline as track};

pub(super) fn track_x(x: f32, width: f32, cell: f32) -> f32 {
    if width <= cell {
        return 0.;
    }
    ((x - cell * 0.5) / (width - cell)).clamp(0., 1.) * width
}

impl Shell {
    pub(in crate::features) fn terminal_adjustment_blocked(self) -> bool {
        self.terminal_modal_untracked()
            || self.in_pip.get_untracked()
            || self.web.visible_untracked()
            || untracked(lifecycle) == Lifecycle::Background
    }
}

impl Levels {
    pub(in crate::features) fn terminal_volume(self, value: &Value) -> Result<u16, &'static str> {
        value
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n <= self.volume.get_untracked().limit)
            .ok_or("音量范围为 0–100%")
    }
}

fn preview_clearance(rows: f32, picture: f32) -> f32 {
    let visible = picture.min(rows);
    let margin = (rows - visible) * 0.5;
    if margin >= 10. {
        0.
    } else {
        (margin + visible * 0.15)
            .ceil()
            .min((rows - 11.).floor().max(0.))
    }
}

fn scan_target(key: &str, at: u64, duration: u64, seconds: u16) -> Option<u64> {
    let last = duration.checked_sub(1)?;
    let step = u64::from(seconds) * 1000;
    let target = match key {
        "back" => at.saturating_sub(step),
        "forward" => at.saturating_add(step),
        "earlier" => at.saturating_sub(60_000),
        "later" => at.saturating_add(60_000),
        "first" => 0,
        "last" => duration.saturating_sub(1000),
        _ => match key.as_bytes() {
            [digit @ b'0'..=b'9'] => (u128::from(duration) * u128::from(digit - b'0') / 10) as u64,
            _ => return None,
        },
    };
    Some(target.min(last))
}

fn destination(
    seconds: f64,
    relative: bool,
    position: u64,
    duration: u64,
) -> Result<f64, &'static str> {
    let ms = if relative {
        position as f64 + seconds * 1000.
    } else {
        seconds * 1000.
    };
    if ms < 0. {
        return Err("时间早于视频起点");
    }
    seek_position(&(ms / 1000.).to_string(), duration as f64 / 1000.)
}

impl Player {
    fn terminal_can_adjust(self) -> bool {
        self.with_native(|state| {
            state.is_some_and(|s| {
                s.foreground
                    && s.output_ready()
                    && !s.is_released()
                    && !s.is_error()
                    && !s.is_ended()
            })
        })
    }

    fn terminal_scan(self, key: &str) {
        let duration = self.duration_ms_untracked();
        if self.shell.terminal_mini.get_untracked()
            || !self.shell.terminal_focused.get_untracked()
            || self.audio_only()
            || duration == 0
        {
            self.terminal_point(None);
            if key == "start" {
                self.message("当前无法预览进度");
            }
            return;
        }
        let target = if key == "start" {
            let Some(start) = self.scan_start() else {
                return;
            };
            self.tool.set(None);
            start.min(duration - 1)
        } else {
            let Some(at) = untracked(|| self.scan_position()) else {
                return;
            };
            if key == "confirm" {
                self.terminal_point(None);
                if at < duration {
                    self.seek_to((at as f64 / 1000.).next_up());
                    self.message(format!("跳至 {}", clock(at / 1000)));
                }
                return;
            }
            let step = self.shell.preferences.with_untracked(|p| p.skip_seconds);
            let Some(target) = scan_target(key, at, duration, step) else {
                return;
            };
            target
        };
        self.terminal_point(Some(timeline::PreviewPoint::Keyboard(target)));
    }

    pub(in crate::features) fn terminal_adjust(self, request: &Value) {
        let Some(data) = request.as_object() else {
            return;
        };
        let scan = data.get("scan").and_then(Value::as_str);
        if let Some(key) = scan {
            let Some(id) = data
                .get("scan_id")
                .and_then(Value::as_u64)
                .filter(|id| *id != 0 && data.len() == 2)
            else {
                return;
            };
            let state = self.shell.terminal_scan;
            let current = state.get_untracked().0;
            if key == "start" {
                if id > current {
                    self.apply_terminal_adjustment(data, scan);
                    state.set((id, untracked(|| self.scan_position()).is_some()));
                }
                return;
            }
            if id != current {
                return;
            }
        }
        self.apply_terminal_adjustment(data, scan);
    }

    fn apply_terminal_adjustment(self, data: &serde_json::Map<String, Value>, scan: Option<&str>) {
        if scan == Some("cancel") {
            self.terminal_point(None);
            return;
        }
        if scan.is_none()
            && !data.contains_key("seek")
            && !data.contains_key("speed")
            && !data.contains_key("volume")
        {
            return;
        }
        if self.shell.terminal_adjustment_blocked()
            || self.downloading.get_untracked()
            || untracked(|| self.selecting() || self.story.restoring())
        {
            self.terminal_point(None);
            return;
        }
        if self.is_locked_untracked() {
            self.terminal_point(None);
            self.lock.reveal();
            return;
        }
        if !untracked(|| self.terminal_can_adjust()) {
            self.terminal_point(None);
            self.message("播放器尚未就绪");
            return;
        }
        if let Some(key) = scan {
            self.terminal_scan(key);
            return;
        }
        self.terminal_point(None);
        self.reveal();
        let result = if data.len() == 2
            && let Some(seconds) = data.get("seek").and_then(Value::as_f64)
            && let Some(relative) = data.get("relative").and_then(Value::as_bool)
        {
            destination(
                seconds,
                relative,
                self.position(),
                self.duration_ms_untracked(),
            )
            .map(|seconds| {
                let target = (seconds * 1000.).round() / 1000.;
                self.seek_to(target.next_up());
                self.message(format!("跳至 {}", format_time(target)));
            })
        } else if data.len() == 1
            && let Some(value) = data.get("speed")
        {
            value
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .ok_or("倍速范围为 0.25–4×")
                .and_then(|n| {
                    media_core::playback::parse_rate(&nsh_client::preferences::rate_number(n))
                })
                .map(|rate| {
                    let rates = self
                        .shell
                        .preferences
                        .with_untracked(|p| p.playback_rates(self.shell.tv, rate));
                    self.rates.replace(rates);
                    self.apply_rate(rate);
                })
        } else if data.len() == 1
            && let Some(value) = data.get("volume")
        {
            self.levels.terminal_volume(value).map(|level| {
                self.set_level(level);
                let muted = if level > 0 && self.silent_untracked() {
                    " · 静音"
                } else {
                    ""
                };
                self.message(format!("音量 {level}%{muted}"));
            })
        } else {
            Err("播放参数无效")
        };
        if let Err(message) = result {
            self.message(message);
        }
    }

    pub(in crate::features) fn dismiss_terminal_modal(self) {
        match self.surface.get_untracked() {
            PlayerSurface::Statistics => self.hide_statistics(),
            PlayerSurface::Cast => self.close_cast(),
            PlayerSurface::Transcript { .. } => self.close_reader(),
            PlayerSurface::MoreTools
            | PlayerSurface::Menu { .. }
            | PlayerSurface::SleepTimer
            | PlayerSurface::Drawer(_) => {
                self.set_surface(PlayerSurface::None);
                self.reveal();
            }
            PlayerSurface::None
            | PlayerSurface::LockShield
            | PlayerSurface::Settings
            | PlayerSurface::Story => {}
        }
    }

    pub(in crate::features) fn terminal_forward(self) {
        if self.is_locked_untracked() || !self.right_down() {
            self.key("forward");
        }
    }

    pub(in crate::features) fn terminal_inset(self) -> f32 {
        if self.is_locked()
            || (self.is_fullscreen()
                && !self.shell.terminal_mini.get()
                && !self.chrome.is_visible()
                && self.terminal_sample().is_none())
        {
            0.
        } else {
            2. * crate::terminal_cell().height.0
        }
    }

    pub(super) fn terminal_chrome(self, height: Signal<f32>) -> View {
        let ctx = self.shell.ui_ctx;
        let hint_columns = signal(0usize);
        let floating = computed(move || {
            self.hint.with(|hint| {
                let Some(message) = hint else { return false };
                let needed = message
                    .chars()
                    .map(|c| if c.is_ascii() { 1 } else { 2 })
                    .sum::<usize>();
                hint_columns.get() < needed.max(6)
            })
        });
        let scan = self.shell.terminal_scan;
        let can_adjust = computed(move || self.terminal_can_adjust());
        effect(move || {
            let active = self.scan_position().is_some();
            if active
                && (self.shell.terminal_modal()
                    || self.shell.terminal_mini.get()
                    || self.is_locked()
                    || self.audio_only()
                    || self.shell.in_pip.get()
                    || lifecycle() != Lifecycle::Active
                    || self.downloading.get()
                    || !can_adjust.get())
            {
                untracked(|| self.terminal_point(None));
                scan.set((scan.get_untracked().0, false));
            } else if !active && scan.get_untracked().1 {
                scan.set((scan.get_untracked().0, false));
            }
        });
        cleanup(move || scan.set((scan.get_untracked().0, false)));
        on_host_event("giligili.terminalFocus", move |focused| {
            if focused.as_bool() == Some(false) {
                self.terminal_point(None);
            }
        });
        view()
            .absolute()
            .inset_0()
            .child(
                view()
                    .test_id("player-stage")
                    .focusable(false)
                    .absolute()
                    .inset_0()
                    .on_wheel(move |e: &WheelEvent| self.wheel(e, height.get_untracked()))
                    .on_mouse_move(move |event: &MouseEvent| {
                        if self.is_fullscreen_untracked()
                            && !self.chrome.is_visible_untracked()
                            && event.pressed_button.is_none()
                            && !self.shell.terminal_mini.get_untracked()
                        {
                            self.reveal();
                        }
                    })
                    .on_touch(move |e: &TouchEvent| {
                        self.scrub_input(
                            e,
                            None,
                            (height.get_untracked() - self.terminal_inset()).max(1.),
                        )
                    })
                    .on_context_menu(move |_: &ContextMenuEvent| {
                        if !self.shell.terminal_mini.get_untracked() {
                            self.hud_press(Tool::More);
                        }
                    })
                    .on_press(move |_: &PressEvent| {
                        if self.guide.suppress_click() {
                            return;
                        }
                        self.hud_press(Tool::Play);
                        if self.is_fullscreen_untracked() {
                            self.reveal();
                        }
                    }),
            )
            .child(self.shell.mini_surface(
                move || self.playback_title(),
                move || px(self.terminal_inset()),
                move |event| self.wheel(event, height.get_untracked()),
                move || self.hud_press(Tool::Play),
            ))
            .child(dynamic(move || self.hold.indicator(true)))
            .child(self.buffering_message())
            .child(self.partial_ending())
            .child(dynamic(move || {
                let (message, cta) = self.error_snapshot()?.notice();
                Some(status_overlay(
                    ctx,
                    message,
                    Some(cta),
                    Some(Rc::new(move || self.command("play", Value::Null))),
                ))
            }))
            .child(self.resume_button())
            .child(self.skip_button())
            .child(dynamic(move || {
                let fullscreen_osd = self.is_fullscreen() && !self.shell.terminal_mini.get();
                if (!floating.get() && !fullscreen_osd)
                    || (!fullscreen_osd && self.terminal_inset() <= 0.)
                    || self.terminal_sample().is_some()
                {
                    return None;
                }
                let cell = crate::terminal_cell();
                let message = self.hint.get()?;
                let bottom = if self.terminal_inset() > 0. {
                    cell.height * 2.
                } else {
                    cell.height
                };
                Some(
                    view()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(bottom)
                        .items_center()
                        .pointer_events(PointerEvents::None)
                        .child(
                            view()
                                .bg(tokens::CHROME)
                                .max_w_full()
                                .px(cell.width)
                                .child(label(message, 14., tokens::ACCENT)),
                        ),
                )
            }))
            .child(self.terminal_preview(height))
            .child(when(
                move || self.terminal_inset() > 0.,
                move || {
                    view()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .bg(tokens::CHROME)
                        .child(self.terminal_timeline())
                        .child(self.terminal_actions(height, hint_columns, floating))
                },
            ))
    }

    fn terminal_timeline(self) -> View {
        let width = signal(0.);
        let hover = move |event: &MouseEvent| {
            if event.pressed_button.is_some() {
                return;
            }
            let duration = self.duration_ms_untracked();
            let width = width.get_untracked();
            if duration > 0 && width > 0. {
                let x = track_x(event.position.x.0, width, crate::terminal_cell().width.0);
                self.terminal_hover(Some(track::scrub(x, width, duration)));
            }
        };
        view()
            .test_id("player-progress")
            .w_full()
            .pointer_events(PointerEvents::BoxOnly)
            .on_layout(move |b: &Bounds<Points>| width.set(b.size.width.0))
            .on_mouse_enter(hover)
            .on_mouse_move(hover)
            .on_mouse_leave(move |_: &MouseEvent| self.terminal_hover(None))
            .on_touch(move |e: &TouchEvent| {
                self.scrub_input(e, Some(width.get_untracked()), 0.);
                self.terminal_hover(None);
            })
            .child(ui_nsh_widgets::controls::terminal_marked_track(
                width,
                move || self.played_fraction(),
                move || {
                    Some(track::fraction(
                        self.scan_position()? as f64,
                        self.duration_ms() as f64,
                    ))
                },
            ))
    }

    fn terminal_preview(self, height: Signal<f32>) -> impl IntoElement {
        let cell = crate::terminal_cell();
        let aspect = move || crate::terminal_cell_aspect();
        let sample = computed(move || self.terminal_sample());
        let duration = computed(move || self.duration_ms());
        let chapter = computed(move || self.guide.current_chapter(sample.get()? as f64 / 1000.));
        let picture = computed(move || {
            self.terminal_has_picture()
                && height.get() >= cell.height.0 * 15.
                && self.guide.has_tile()
        });
        let scan = computed(move || self.scan_position().is_some());
        let columns = computed(move || {
            let maximum = if scan.get() {
                28
            } else if picture.get() || chapter.get().is_some() {
                22
            } else {
                11
            };
            self.terminal_columns()
                .saturating_sub(2)
                .max(1)
                .min(maximum) as f32
        });
        let outer_columns = move || (columns.get() + 2.).min(self.terminal_columns().max(1) as f32);
        let start = move || {
            let fraction = track::fraction(
                sample.get().unwrap_or_default() as f64,
                duration.get() as f64,
            );
            let width = self.terminal_columns() as f32;
            let outer = outer_columns();
            let x = (width - 1.) * fraction + 0.5 - outer / 2.;
            cell.width * x.round().clamp(0., (width - outer).max(0.))
        };
        when(
            move || {
                sample.get().is_some() && self.terminal_inset() > 0. && !self.shell.terminal_modal()
            },
            move || {
                view()
                    .test_id("player-preview")
                    .absolute()
                    .pointer_events(PointerEvents::None)
                    .accessibility_elements_hidden(true)
                    .bottom(move || {
                        let clearance = if self.shell.terminal_mini.get() {
                            0.
                        } else {
                            preview_clearance(
                                height.get() / cell.height.0 - 2.,
                                self.terminal_columns() as f32 * aspect() / self.inline_aspect(),
                            )
                        };
                        cell.height * (2. + clearance)
                    })
                    .left(start)
                    .w(move || cell.width * outer_columns())
                    .bg(tokens::BG)
                    .border_1()
                    .border_color(tokens::BORDER)
                    .rounded(px(tokens::radius::SM))
                    .overflow_hidden()
                    .child(
                        view()
                            .w_full()
                            .items_center()
                            .overflow_hidden()
                            .bg(tokens::CHROME)
                            .child({
                                let size = computed(move || {
                                    if !picture.get() {
                                        return None;
                                    }
                                    let ratio = self.guide.terminal_tile_ratio()?;
                                    let limit = if scan.get() && height.get() >= cell.height.0 * 19.
                                    {
                                        8.
                                    } else {
                                        7.
                                    };
                                    let cell_aspect = aspect().max(0.1);
                                    let w = columns
                                        .get()
                                        .min(limit * ratio / cell_aspect)
                                        .round()
                                        .max(1.);
                                    let rows = (w * cell_aspect / ratio).round().clamp(1., limit);
                                    Some((w, rows))
                                });
                                when(
                                    move || size.with(Option::is_some),
                                    move || {
                                        image(move || {
                                            self.guide
                                                .terminal_tile()
                                                .map(|(src, _)| src)
                                                .unwrap_or_else(|| {
                                                    nsh_core::element::ImageSrc::from("")
                                                })
                                        })
                                        .w(move || cell.width * size.get().map_or(1., |(w, _)| w))
                                        .h(move || {
                                            cell.height * size.get().map_or(1., |(_, rows)| rows)
                                        })
                                        .object_fit(nsh_core::ResizeMode::Contain)
                                        .fade_duration(0_f32)
                                    },
                                )
                            })
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .h(cell.height)
                                    .w_full()
                                    .px(cell.width)
                                    .child(
                                        label(
                                            move || {
                                                let at = sample.get().unwrap_or_default();
                                                let time = clock(at / 1000);
                                                if scan.get() && chapter.get().is_none() {
                                                    format!(
                                                        "{}  ·  {:.0}%",
                                                        time,
                                                        track::fraction(
                                                            at as f64,
                                                            duration.get() as f64
                                                        ) * 100.
                                                    )
                                                } else {
                                                    time
                                                }
                                            },
                                            14.,
                                            tokens::ACCENT,
                                        )
                                        .flex_none(),
                                    )
                                    .child(dynamic(move || {
                                        let title = chapter.get()?;
                                        Some(label(format!(" {title}"), 14., tokens::INK).min_w_0())
                                    })),
                            )
                            .child(when(
                                move || scan.get(),
                                move || {
                                    label("Enter 跳转    Esc 取消", 14., tokens::INK).h(cell.height)
                                },
                            )),
                    )
            },
        )
    }

    pub(super) fn terminal_has_picture(self) -> bool {
        !self.shell.terminal_mini.get()
            && self.terminal_columns() >= 52
            && glyph::terminal_graphics()
    }

    fn terminal_columns(self) -> usize {
        (self.width.get() / crate::terminal_cell().width.0).round() as usize
    }

    fn terminal_roomy(self, minimum: usize) -> bool {
        self.terminal_columns()
            >= if self.is_fullscreen() {
                minimum + 30
            } else {
                minimum
            }
    }

    fn terminal_budget(self, graphic_min: usize, text_min: usize) -> bool {
        let minimum = if glyph::terminal_graphics() {
            graphic_min
        } else {
            text_min
        };
        self.terminal_roomy(minimum)
    }

    fn terminal_sidebar_available(self) -> bool {
        let policy = self.shell.policy();
        policy.is_tablet()
            && !self.audio_only()
            && self.is_theater()
            && !self.is_fullscreen()
            && !self.shell.in_pip.get()
            && !policy.floating_player_only()
            && !self.showing_story()
            && self.drawer_tab().is_none()
            && self.sidebar_toggle.get().is_some()
    }

    fn terminal_actions(
        self,
        height: Signal<f32>,
        hint_columns: Signal<usize>,
        floating: Memo<bool>,
    ) -> View {
        let bar = self.layout();
        let mini = self.shell.terminal_mini;
        let time = computed(move || {
            self.scrub
                .get()
                .unwrap_or_else(|| self.session.with(SessionState::position_ms))
                / 1000
        });
        let total = computed(move || self.duration_ms() / 1000);
        let cell = crate::terminal_cell();
        let paused = computed(move || {
            self.session.with(|s| {
                s.native()
                    .is_some_and(|n| matches!(n.state, NativeState::Paused))
            })
        });
        let skip = move |tool, title, sign| {
            when(
                move || !mini.get() && bar.get().visible(tool),
                move || {
                    self.terminal_button(tool, title, move || {
                        if self.terminal_roomy(88) {
                            let seconds = self.shell.preferences.with(|p| p.skip_seconds);
                            format!("{sign}{seconds}s")
                        } else if tool == Tool::Rewind {
                            "«".to_owned()
                        } else {
                            "»".to_owned()
                        }
                    })
                },
            )
        };
        let has_danmaku = move || {
            !mini.get()
                && !self.audio_only()
                && (bar.get().visible(Tool::Danmaku)
                    || bar.get().visible(Tool::DanmakuSettings)
                    || self.terminal_budget(72, 100) && self.compose.get().is_some())
        };
        let playing = computed(move || self.session.with(SessionState::is_requested));
        let left = view()
            .style_when(move || !mini.get(), |v| v.flex_none())
            .style_when(move || mini.get(), |v| v.flex_shrink(1.).min_w_0())
            .flex_row()
            .items_center()
            .h(cell.height)
            .gap(cell.width)
            .child(self.terminal_button(Tool::Play, "播放或暂停", move || {
                if playing.get() { " Ⅱ " } else { " ▶ " }
            }))
            .child(when(
                move || !mini.get() && bar.get().visible(Tool::Next),
                move || self.terminal_button(Tool::Next, "下一集", "▶|"),
            ))
            .child(skip(Tool::Rewind, "快退", "−"))
            .child(skip(Tool::Forward, "快进", "+"))
            .child(
                view()
                    .style_when(move || !mini.get(), |v| v.flex_none())
                    .style_when(move || mini.get(), |v| v.flex_shrink(1.).min_w_0())
                    .flex_row()
                    .items_center()
                    .role(AccessibilityRole::Button)
                    .label("跳转至指定时间")
                    .disabled(move || mini.get())
                    .hover(|v| v.bg(tokens::HOVER))
                    .on_press(move || {
                        if !mini.get_untracked() {
                            self.show_menu(Menu::Time)
                        }
                    })
                    .child(label(move || clock(time.get()), 14., tokens::INK).flex_none())
                    .child(
                        label(
                            move || {
                                if total.get() == 0 || (mini.get() && self.terminal_columns() < 32)
                                {
                                    String::new()
                                } else if !self.terminal_budget(72, 88) {
                                    format!("/{}", clock(total.get()))
                                } else {
                                    format!(" / {}", clock(total.get()))
                                }
                            },
                            14.,
                            tokens::MUTED,
                        )
                        .style_when(move || !mini.get(), |v| v.flex_none())
                        .style_when(move || mini.get(), |v| v.min_w_0()),
                    ),
            );
        let row = view()
            .w_full()
            .flex_row()
            .items_center()
            .h(cell.height)
            .style_when(move || mini.get(), |v| v.px(cell.width))
            .child(left)
            .child(
                view()
                    .flex_1()
                    .min_w(cell.width)
                    .overflow_hidden()
                    .on_layout(move |b: &Bounds<Points>| {
                        hint_columns
                            .set(((b.size.width.0 / cell.width.0) as usize).saturating_sub(2))
                    })
                    .child(
                        label(
                            move || {
                                if hint_columns.get() < 6
                                    || (mini.get() && self.terminal_columns() < 32)
                                {
                                    String::new()
                                } else if !floating.get()
                                    && !(self.is_fullscreen() && !mini.get())
                                    && let Some(message) = self.hint.get()
                                {
                                    message
                                } else if paused.get() {
                                    "已暂停".to_owned()
                                } else if mini.get() {
                                    format!("{}×", self.speed.get())
                                } else {
                                    String::new()
                                }
                            },
                            14.,
                            tokens::ACCENT,
                        )
                        .px(cell.width),
                    ),
            )
            .child(when(has_danmaku, move || {
                [
                    self.terminal_danmaku(bar),
                    view().flex_1().min_w(cell.width),
                ]
            }));
        row.child(
            when(
                move || mini.get(),
                move || {
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(cell.width)
                        .child(action("还原", move || mini.set(false)))
                        .child(action("关闭", move || self.trigger_exit_detail()))
                },
            )
            .otherwise(move || self.terminal_tools(bar, height)),
        )
    }

    fn terminal_danmaku(self, bar: Memo<Toolbar>) -> View {
        let visible = move |tool| bar.get().visible(tool);
        let cell = crate::terminal_cell();
        let graphic = glyph::terminal_graphics();
        let show_compose = move || {
            self.terminal_budget(72, 100) && !self.audio_only() && self.compose.get().is_some()
        };
        let show_pill = move || show_compose() && self.terminal_budget(90, 112);
        view()
            .test_id("player-danmaku-bar")
            .flex_none()
            .flex_row()
            .items_center()
            .h(cell.height)
            .gap(if graphic { px(0.) } else { cell.width })
            .bg(move || {
                if graphic || self.terminal_roomy(84) {
                    tokens::SURFACE.rgba()
                } else {
                    transparent()
                }
            })
            .child(when(
                move || visible(Tool::Danmaku),
                move || {
                    self.terminal_button(Tool::Danmaku, "开关弹幕", move || {
                        if self.terminal_columns() < 51 {
                            "弹"
                        } else {
                            "弹幕"
                        }
                    })
                },
            ))
            .child(when(
                move || visible(Tool::DanmakuSettings),
                move || self.terminal_button(Tool::DanmakuSettings, "弹幕设置", "设置"),
            ))
            .child(when(show_compose, move || {
                dynamic(move || {
                    if show_pill() {
                        view()
                            .flex_none()
                            .flex_row()
                            .items_center()
                            .h(cell.height)
                            .child(text("│").text_color(tokens::MUTED).flex_none())
                            .child(
                                target()
                                    .test_id("player-compose")
                                    .label("发送弹幕")
                                    .tooltip(kit::controls::icon_hint("发送弹幕"))
                                    .px(cell.width)
                                    .on_press(move || {
                                        if let Some(open) = self.compose.get() {
                                            open();
                                        }
                                    })
                                    .child(label("输入弹幕…", 14., tokens::MUTED)),
                            )
                    } else {
                        icon_action(glyph::COMPOSE, "发弹幕", move || {
                            if let Some(open) = self.compose.get() {
                                open();
                            }
                        })
                        .test_id("player-compose")
                    }
                })
            }))
    }

    fn terminal_tools(self, bar: Memo<Toolbar>, height: Signal<f32>) -> View {
        let visible = move |tool| bar.get().visible(tool);
        let cell = crate::terminal_cell();
        let graphic = glyph::terminal_graphics();
        let gap = move || {
            if !graphic && self.terminal_roomy(124) {
                cell.width * 2.
            } else {
                cell.width
            }
        };
        let show_episodes = move || {
            !self.is_fullscreen()
                && self.terminal_sidebar_available()
                && self.episodes_toggle.get().is_some()
                && self.terminal_budget(82, 94)
                && {
                    self.order_changed.get();
                    self.has_episodes()
                }
        };
        let show_theater = move || {
            !self.is_fullscreen()
                && !self.audio_only()
                && !self.shell.in_pip.get()
                && self.theater_toggle.get().is_some()
                && (self.is_theater() || self.shell.terminal_player_caps.get().can_theater)
                && self.terminal_columns() >= if graphic { 54 } else { 62 }
        };
        let show_sidebar = move || {
            self.terminal_sidebar_available()
                && self.terminal_columns() >= if graphic { 54 } else { 72 }
        };
        let show_divider = move || {
            self.terminal_budget(78, 92)
                && (show_episodes()
                    || visible(Tool::Video)
                    || visible(Tool::Rate)
                    || visible(Tool::Subtitles)
                    || self.is_fullscreen() && self.terminal_columns() >= 100)
        };
        view()
            .flex_none()
            .flex_row()
            .gap(gap)
            .items_center()
            .child(dynamic(move || {
                if self.terminal_columns() < 100 || !self.is_fullscreen() {
                    return None;
                }
                self.order_changed.get();
                let queued = self.playlist.queued();
                if self.offline == Some(Kind::Audio) && !queued {
                    return None;
                }
                Some(view().flex_none().flex_row().gap(gap).children(
                    bar.get().drawer_items(queued).map(|(tool, title, id)| {
                        self.terminal_button(tool, title, title).test_id(id)
                    }),
                ))
            }))
            .child(when(show_episodes, move || {
                let open = move || self.episodes_open.get();
                let caption = move || {
                    self.order_changed.get();
                    if self.playlist.queued() {
                        "队列"
                    } else {
                        "选集"
                    }
                };
                target()
                    .test_id("detail-episodes-toggle")
                    .label(caption)
                    .tooltip(kit::controls::icon_hint(caption))
                    .accessibility_state(move || kit::controls::switch_state(open(), false, true))
                    .bg(move || {
                        if open() {
                            tokens::SELECTION.rgba()
                        } else {
                            transparent()
                        }
                    })
                    .on_press(move || {
                        if let Some(toggle) = self.episodes_toggle.get() {
                            toggle();
                        }
                    })
                    .child(text(caption).number_of_lines(1).text_color(move || {
                        if open() {
                            ACCENT.rgba()
                        } else {
                            PRIMARY.rgba()
                        }
                    }))
            }))
            .child(when(
                move || visible(Tool::Video),
                move || {
                    self.terminal_button(Tool::Video, "画质", move || {
                        self.quality
                            .get()
                            .split_whitespace()
                            .next()
                            .unwrap_or("画质")
                            .to_owned()
                    })
                },
            ))
            .child(when(
                move || visible(Tool::Rate),
                move || {
                    self.terminal_button(Tool::Rate, "播放速度", move || {
                        format!("{}×", self.speed.get())
                    })
                },
            ))
            .child(when(
                move || visible(Tool::Subtitles),
                move || {
                    self.terminal_button(Tool::Subtitles, "字幕", move || {
                        if self.terminal_roomy(98) {
                            "字幕"
                        } else {
                            "CC"
                        }
                    })
                },
            ))
            .child(when(show_divider, || {
                text("│").text_color(tokens::MUTED).flex_none()
            }))
            .child(when(
                move || visible(Tool::Sound),
                move || {
                    self.terminal_button(
                        Tool::Sound,
                        "点击静音，滚轮调节音量，右键选择音量",
                        move || {
                            if self.silent() {
                                "静音".to_owned()
                            } else if self.terminal_roomy(104) {
                                format!("音量 {}%", self.levels.volume.get().level)
                            } else {
                                format!("{}%", self.levels.volume.get().level)
                            }
                        },
                    )
                    .tooltip(kit::controls::icon_hint(move || {
                        if self.silent() {
                            "静音 · 点击取消静音，滚轮调节，右键选择".to_owned()
                        } else {
                            format!(
                                "音量 {}% · 点击静音，滚轮调节，右键选择",
                                self.levels.volume.get().level
                            )
                        }
                    }))
                    .on_wheel(move |e: &WheelEvent| self.wheel(e, height.get_untracked()))
                    .on_context_menu(move |_: &ContextMenuEvent| self.show_menu(Menu::Sound))
                },
            ))
            .child(self.terminal_button(Tool::More, "更多工具", "更多"))
            .child(when(
                move || {
                    !self.is_fullscreen()
                        && !self.shell.terminal_modal()
                        && self.terminal_columns() >= if graphic { 58 } else { 76 }
                },
                move || {
                    icon_action(glyph::PICTURE, "小窗", move || {
                        self.shell.terminal_mini.set(true)
                    })
                },
            ))
            .child(when(show_theater, move || {
                let active = move || self.is_theater();
                terminal_toggle(
                    glyph::MEDIA_VIDEO,
                    "影院",
                    move || {
                        if active() {
                            "退出影院模式"
                        } else {
                            "影院模式"
                        }
                    },
                    active,
                    move || {
                        if let Some(toggle) = self.theater_toggle.get() {
                            toggle();
                        }
                    },
                )
                .test_id("detail-theater")
            }))
            .child(when(show_sidebar, move || {
                let open = move || self.sidebar_open.get();
                terminal_toggle(
                    glyph::PANEL_RIGHT,
                    "侧栏",
                    move || {
                        if open() {
                            "收起侧栏"
                        } else {
                            "显示侧栏"
                        }
                    },
                    open,
                    move || {
                        if let Some(toggle) = self.sidebar_toggle.get() {
                            toggle();
                        }
                    },
                )
                .test_id("detail-sidebar-toggle")
            }))
            .child(when(
                move || visible(Tool::Fullscreen),
                move || {
                    self.terminal_button(Tool::Fullscreen, "切换全屏", move || {
                        if self.is_fullscreen() {
                            "退出"
                        } else {
                            "全屏"
                        }
                    })
                },
            ))
    }

    fn terminal_button(
        self,
        tool: Tool,
        title: &'static str,
        content: impl IntoReactive<SharedString>,
    ) -> View {
        let playing = computed(move || self.session.with(SessionState::is_requested));
        let selected = move || match tool {
            Tool::Play => !playing.get(),
            Tool::Danmaku => self.danmaku.get().enabled(),
            Tool::Subtitles => self.captions.active.get().is_some(),
            Tool::Sound => self.silent(),
            Tool::More => self.more_open(),
            _ => false,
        };
        let focused = move || self.hud_focused(tool);
        let ink = move || {
            if selected() {
                ACCENT.rgba()
            } else if focused() {
                PRIMARY.rgba()
            } else if matches!(
                tool,
                Tool::Rewind
                    | Tool::Forward
                    | Tool::DanmakuSettings
                    | Tool::Subtitles
                    | Tool::Danmaku
            ) {
                MUTED.rgba()
            } else {
                PRIMARY.rgba()
            }
        };
        let graphic = glyph::terminal_graphics();
        let icon_only = graphic
            && matches!(
                tool,
                Tool::Play
                    | Tool::Next
                    | Tool::Danmaku
                    | Tool::DanmakuSettings
                    | Tool::Subtitles
                    | Tool::Sound
                    | Tool::More
                    | Tool::Fullscreen
            );
        let button = target()
            .label(title)
            .when(tool != Tool::Sound, |v| {
                v.tooltip(kit::controls::icon_hint(title))
            })
            .accessibility_state(move || match tool {
                Tool::Danmaku | Tool::Subtitles | Tool::Sound => {
                    kit::controls::switch_state(selected(), focused(), true)
                }
                _ => selection(focused()),
            })
            .on_press(move || self.hud_press(tool))
            .bg(move || {
                if focused() {
                    ACTIVE.rgba()
                } else if matches!(tool, Tool::Danmaku | Tool::More) && selected() {
                    tokens::SELECTION.rgba()
                } else {
                    transparent()
                }
            })
            .when(graphic, |v| {
                v.child(dynamic(move || {
                    let source = match tool {
                        Tool::Play => {
                            if playing.get() {
                                glyph::PAUSE
                            } else {
                                glyph::PLAY_SOLID
                            }
                        }
                        Tool::Next => glyph::NEXT,
                        Tool::Fullscreen => {
                            if self.is_fullscreen() {
                                glyph::SMALL
                            } else {
                                glyph::BIG
                            }
                        }
                        Tool::Sound => {
                            if self.silent() {
                                glyph::MUTE
                            } else {
                                glyph::SOUND
                            }
                        }
                        Tool::DanmakuSettings => glyph::DANMAKU_SETTINGS,
                        Tool::Danmaku => {
                            if selected() {
                                glyph::DANMAKU_ON
                            } else {
                                glyph::DANMAKU_OFF
                            }
                        }
                        Tool::Subtitles => glyph::SUBTITLE,
                        Tool::More => glyph::SETTINGS,
                        _ => return None,
                    };
                    Some(glyph::terminal_icon(source, ink))
                }))
            })
            .when(!icon_only, |v| {
                v.child(
                    text(content)
                        .number_of_lines(1)
                        .text_color(ink)
                        .style_when(focused, |s| s.underline()),
                )
            })
            .when(tool == Tool::Video, |v| {
                v.max_w(crate::terminal_cell().width * 8.)
            });
        match tool {
            Tool::More
            | Tool::Danmaku
            | Tool::DanmakuSettings
            | Tool::Video
            | Tool::Rate
            | Tool::Subtitles
            | Tool::Sound => button.element_ref(&self.triggers.anchor(tool)),
            _ => button,
        }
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

fn action(caption: &'static str, press: impl Fn() + 'static) -> View {
    target()
        .label(caption)
        .on_press(press)
        .child(label(caption, 14., tokens::INK))
}

fn icon_action(source: &'static str, caption: &'static str, press: impl Fn() + 'static) -> View {
    let button = target()
        .label(caption)
        .tooltip(kit::controls::icon_hint(caption))
        .on_press(press);
    if glyph::terminal_graphics() {
        button.child(glyph::terminal_icon(source, || PRIMARY.rgba()))
    } else {
        button.child(label(caption, 14., tokens::INK))
    }
}

fn terminal_toggle(
    source: &'static str,
    fallback: &'static str,
    title: impl IntoReactive<SharedString> + Clone + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> View {
    let ink = move || {
        if active() {
            ACCENT.rgba()
        } else {
            PRIMARY.rgba()
        }
    };
    let button = target()
        .label(title.clone())
        .tooltip(kit::controls::icon_hint(title))
        .accessibility_state(move || kit::controls::switch_state(active(), false, true))
        .bg(move || {
            if active() {
                tokens::SELECTION.rgba()
            } else {
                transparent()
            }
        })
        .on_press(press);
    if glyph::terminal_graphics() {
        button.child(glyph::terminal_icon(source, ink))
    } else {
        button.child(text(fallback).number_of_lines(1).text_color(ink))
    }
}

#[cfg(test)]
mod tests {
    use super::{destination, preview_clearance, scan_target, track_x};
    use ui_nsh_widgets::player::timeline;

    #[test]
    fn seek_commands_check_the_projected_position_and_duration() {
        assert_eq!(destination(1.001, false, 75_900, 100_000), Ok(1.001));
        assert_eq!(destination(-1.25, true, 75_900, 100_000), Ok(74.65));
        assert_eq!(destination(1.5, true, 98_500, 100_000), Ok(100.));
        assert!(destination(-1., false, 7_000, 8_000).is_err());
        assert!(destination(-2., true, 1_999, 8_000).is_err());
        assert!(destination(1., true, 7_001, 8_000).is_err());
        assert!(destination(0., false, 0, 0).is_err());
        assert!(destination(f64::INFINITY, false, 0, 10_000).is_err());
    }

    #[test]
    fn previews_clear_low_captions_and_fit_in_tall_letterboxes() {
        assert_eq!(preview_clearance(21., 21.), 4.);
        assert_eq!(preview_clearance(32., 23.), 8.);
        assert_eq!(preview_clearance(50., 26.), 0.);
        assert_eq!(preview_clearance(7., 21.), 0.);
        assert_eq!(preview_clearance(13., 7.), 2.);
    }

    #[test]
    fn keyboard_preview_respects_skip_settings_and_time_bounds() {
        let next = |key| scan_target(key, 12_200, 62_100, 5);
        assert_eq!(next("back"), Some(7_200));
        assert_eq!(next("forward"), Some(17_200));
        assert_eq!(next("earlier"), Some(0));
        assert_eq!(next("later"), Some(62_099));
        assert_eq!(scan_target("forward", 9_800, 10_000, 10), Some(9_999));
        assert_eq!(scan_target("5", 0, 800, 10), Some(400));
        assert_eq!(next("5"), Some(31_050));
        assert_eq!(next("0"), Some(0));
        assert_eq!(next("last"), Some(61_100));
        assert_eq!(next("10"), None);
        assert_eq!(next("confirm"), None);
        assert_eq!(scan_target("5", 0, 0, 10), None);
        assert_eq!(scan_target("last", 0, 400, 10), Some(0));
        assert_eq!(
            scan_target("9", 0, u64::MAX, 10),
            Some(16_602_069_666_338_596_453)
        );
    }

    #[test]
    fn first_middle_and_last_progress_cells_match_seek_bounds() {
        let time = |x| timeline::scrub(track_x(x, 808., 8.), 808., 600_000);
        assert_eq!(
            [time(-8.), time(4.), time(404.), time(804.), time(820.)],
            [0, 0, 300_000, 600_000, 600_000]
        );
        assert_eq!(track_x(4., 8., 8.), 0.);
    }
}
