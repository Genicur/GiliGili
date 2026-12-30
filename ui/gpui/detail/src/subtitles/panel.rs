use std::time::Duration;

use app_core::subtitles::{SubtitleFormat, language_order};
use gpui_kit::{
    Anchor, Context, Div, MouseButton, Pixels, Window,
    assets::IconName,
    component::{
        Disableable, Icon, Selectable, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
    },
    div,
    prelude::*,
    px, rgb,
};
use media_core::playback::{Direction, SubtitleDelay, SubtitlePolicy};
use ui_kit::ui::{self, Palette, player};

use crate::chrome::ControlPanel;
use super::{CatalogState, DetailView, Selection, Subtitles, Track, TrackSource, Mode, Selected};

const MENU_WIDTH: f32 = 304.;

#[derive(Clone, Copy)]
struct PickerLayout {
    picker_width: Pixels,
    gap: Pixels,
}

impl PickerLayout {
    fn new(width: Pixels, dual: bool, window: &Window) -> Self {
        let rem = window.rem_size();
        let compact = dual && width < ui::rem(260.).to_pixels(rem);
        let gap = rem * if compact { 0.125 } else { 0.25 };
        let picker_width = if dual {
            ((width - ui::CONTROL_HEIGHT.to_pixels(rem)) / 2. - gap).max(px(1.))
        } else {
            width
        };
        Self { picker_width, gap }
    }

    fn row(self, upper: Div, lower: Option<Div>, swap: Button) -> Div {
        div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(self.gap)
            .child(upper)
            .when_some(lower, |row, lower| row.child(swap.size(ui::CONTROL_HEIGHT)).child(lower))
    }
}

impl Track {
    pub(super) fn caption(&self, palette: Palette) -> Div {
        let (language, source) = self.display();
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .child(div().min_w_0().truncate().child(language.to_owned()))
            .children(source.map(|source| {
                ui::badge(palette, source, self.automatic().then_some(palette.info), false)
            }))
    }
}

fn swap_button() -> Button {
    player::sidebar_tool_control(
        "swap-subtitles",
        Icon::new(IconName::ArrowUpDown)
            .size(ui::rem(20.))
            .rotate(gpui_kit::radians(std::f32::consts::FRAC_PI_2)),
        "交换上下字幕",
    )
    .debug_selector(|| "subtitle-swap".into())
}

impl Track {
    fn picker(
        &self,
        role: &'static str,
        layout: PickerLayout,
        palette: Palette,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Div {
        let (id, anchor) = if role == "下方" {
            ("subtitle-lower", Anchor::TopRight)
        } else {
            ("subtitle-upper", Anchor::TopLeft)
        };
        let title = format!("{role} · {}", self.title());
        let (language, source) = self.display();
        let width = layout.picker_width;
        let content = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(layout.gap)
            .child(ui::caption(palette).flex_none().text_xs().child(role))
            .child(div().min_w_0().truncate().child(language.to_owned()))
            .children(source.map(|name| {
                let badge = if role != "语言" && self.automatic() {
                    "AI"
                } else {
                    name
                };
                ui::badge(palette, badge, self.automatic().then_some(palette.info), false)
            }));
        let picker = Button::new(id)
            .small()
            .h(ui::CONTROL_HEIGHT)
            .w_full()
            .min_w_0()
            .gap(layout.gap)
            .px(layout.gap * 2.)
            .debug_selector(move || id.into())
            .dropdown_caret(true)
            .accessibility_label(title.clone())
            .tooltip(title)
            .child(content)
            .dropdown_menu_with_anchor(anchor, move |menu, window, cx| {
                build(menu.min_w(width).max_w(width), window, cx)
            });
        div().flex().flex_col().flex_1().min_w_0().child(picker)
    }
}

impl Subtitles {
    fn menu_tracks(&self) -> Vec<&Track> {
        let mut tracks: Vec<_> = self.tracks.iter().collect();
        tracks.sort_by_cached_key(|track| (track.automatic(), language_order(track.display().0)));
        tracks
    }
}

impl DetailView {
    pub(crate) fn subtitle_menu(
        &self,
        width: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let trigger = self.control_icon(
            "subtitles",
            "closed-captions-tag",
            "字幕 (CC)",
            self.captions_available()
                .then_some(ui_core::shortcuts::Shortcut::Captions),
            cx,
        );
        let (width, content) = self.subtitle_panel(width, window, cx);
        self.control_popover(
            "player-subtitle-popover",
            ControlPanel::Subtitles,
            trigger,
            width,
            content,
            cx,
        )
    }

    pub(crate) fn subtitle_panel(
        &self,
        available: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> (f32, Option<Div>) {
        let scale = ui::scale(window);
        let width = available.min(MENU_WIDTH * scale);
        match self.control_menu.active() {
            Some(ControlPanel::Subtitles) => (width, Some(self.subtitle_options(px(width), window, cx))),
            Some(ControlPanel::SubtitleList) => {
                (available.min(400. * scale), Some(self.subtitle_popover_list(scale, cx)))
            }
            _ => (width, None),
        }
    }

    fn subtitle_options(&self, width: Pixels, window: &Window, cx: &Context<Self>) -> Div {
        let palette = self.palette.player();
        let message = self
            .subtitles
            .notice
            .clone()
            .or_else(|| self.subtitle_error().map(|error| format!("字幕加载失败。{error}")))
            .or_else(|| {
                matches!(self.subtitles.catalog, CatalogState::Failed(_))
                    .then(|| "在线字幕不可用".into())
            })
            .or_else(|| {
                (matches!(self.subtitles.catalog, CatalogState::Loading { .. })
                    || self.subtitles.has_loading_track()
                    || self.subtitles.dialog.is_some())
                .then(|| "正在处理字幕…".into())
            })
            .or_else(|| {
                (self.subtitles.video.is_some() && self.subtitles.tracks.is_empty())
                    .then(|| "暂无可用字幕".into())
            });
        let show_list =
            self.playback_kind().is_local_file() && self.expanded_player_mode(window).is_none();
        let selected = self.selected_subtitles();
        let import = player::sidebar_tool_button("load-subtitle", "folder-open", "载入本地字幕")
            .disabled(!self.local_subtitle_available() || self.subtitles.dialog.is_some());
        let owner = cx.weak_entity();
        let video = self.subtitles.video.clone();
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .pl_2()
            .child(div().flex_1().text_sm().text_color(rgb(palette.ink)).child("字幕"))
            .child(if selected.is_some() {
                import
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                        for (label, lower) in [("载入到上方", false), ("载入到下方", true)] {
                            let owner = owner.clone();
                            let video = video.clone();
                            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |view, cx| {
                                    if view.subtitles.video == video {
                                        view.choose_local_subtitle(lower, cx);
                                    }
                                });
                            }));
                        }
                        menu
                    })
                    .into_any_element()
            } else {
                import
                    .on_click(cx.listener(|view, _, _, cx| view.choose_local_subtitle(false, cx)))
                    .into_any_element()
            })
            .children(self.subtitle_export_menu(cx))
            .child(
                player::sidebar_tool_button("more-player-settings", "settings", "更多字幕设置")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(
                            Box::new(ui_core::actions::OpenSettings::Section(
                                ui_core::navigation::SettingsSection::Subtitles,
                            )),
                            cx,
                        )
                    }),
            );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(header)
            .when(self.captions_available(), |panel| {
                panel
                    .child(self.subtitle_choices(selected, width, window, cx))
                    .when_some(self.subtitle_delay(), |panel, delay| {
                        panel
                            .child(div().h(px(1.)).bg(palette.panel_border()))
                            .child(self.delay_controls(delay, palette, cx))
                    })
                    .when_some(selected, |panel, s| {
                        let label = if s.secondary.is_some() {
                            "记住语言和顺序"
                        } else {
                            "记住字幕语言"
                        };
                        let languages = s.languages(&self.subtitles.languages());
                        let enabled = languages.is_some();
                        let remembered = enabled && self.options.subtitle_languages.is_some();
                        panel.child(
                            self.option_row(label).justify_between().child(
                                ui::switch("remember-subtitles", label, remembered)
                                    .color(rgb(palette.accent))
                                    .disabled(!enabled)
                                    .on_change(cx.listener(move |view, &on, _, cx| {
                                        view.remember_subtitles(
                                            if on { languages.clone() } else { None },
                                            cx,
                                        )
                                    })),
                            ),
                        )
                    })
                    .when(show_list, |panel| {
                        panel.child(
                            player::menu_row(
                                Button::new("open-subtitle-list").label("字幕列表"),
                                "file-text",
                            )
                            .child(Icon::new(IconName::ChevronRight).size(ui::rem(14.)))
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.control_menu.replace_content(ControlPanel::SubtitleList);
                                view.prepare_subtitle_list(window, cx);
                                cx.notify();
                            })),
                        )
                    })
            })
            .children(message.map(|message| ui::caption(palette).px_1().text_xs().child(message)))
    }

    pub(super) fn subtitle_delay(&self) -> Option<SubtitleDelay> {
        let id = self.subtitles.active?;
        if self.subtitle_target() != Some(id) || self.subtitle_error().is_some() {
            return None;
        }
        Some(self.subtitles.track(id)?.delay)
    }

    fn step_subtitle_delay(&mut self, direction: Direction, cx: &mut Context<Self>) -> bool {
        let Some(delay) = self.subtitle_delay() else {
            return false;
        };
        let next = delay.step(direction);
        if next == delay {
            return false;
        }
        self.set_subtitle_delay(next, cx);
        true
    }

    fn hold_subtitle_delay(&mut self, direction: Direction, cx: &mut Context<Self>) {
        if !self.step_subtitle_delay(direction, cx) {
            return;
        }
        self.subtitles.delay_repeat = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            while view
                .update(cx, |view, cx| {
                    view.control_menu.active() == Some(ControlPanel::Subtitles)
                        && view.step_subtitle_delay(direction, cx)
                })
                .unwrap_or(false)
            {
                cx.background_executor().timer(Duration::from_millis(80)).await;
            }
        }));
    }

    fn delay_controls(&self, delay: SubtitleDelay, palette: Palette, cx: &Context<Self>) -> Div {
        let step = |id, icon, action: &'static str, direction| {
            let label = format!("字幕{action} {:.1} 秒", SubtitleDelay::STEP.seconds());
            player::sidebar_tool_control(id, Icon::new(icon).size(ui::rem(16.)), label)
                .custom(
                    ButtonCustomVariant::new(cx)
                        .foreground(rgb(palette.ink).into())
                        .hover_foreground(rgb(palette.accent).into()),
                )
                .disabled(delay.step(direction) == delay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _, cx| {
                        view.hold_subtitle_delay(direction, cx);
                    }),
                )
                .on_click(cx.listener(move |view, event, _, cx| {
                    if !matches!(event, gpui::ClickEvent::Mouse(_)) {
                        view.step_subtitle_delay(direction, cx);
                    }
                }))
        };
        let track = self.subtitles.active;
        let adjusted = delay != SubtitleDelay::default();
        let value = if adjusted {
            format!("{:+.1} 秒", delay.seconds())
        } else {
            "0.0 秒".into()
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .pl_2()
            .text_sm()
            .text_color(rgb(palette.ink))
            .capture_any_mouse_up(cx.listener(|view, event: &gpui::MouseUpEvent, _, _| {
                if event.button == MouseButton::Left {
                    view.subtitles.cancel_delay_repeat();
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, _| {
                    view.subtitles.cancel_delay_repeat();
                }),
            )
            .child(div().flex_1().child("时间校正"))
            .when(adjusted, |row| {
                row.child(ui::numeric::reset("subtitle-delay-reset", "重置时间校正").on_click(
                    cx.listener(|view, _, _, cx| {
                        view.set_subtitle_delay(SubtitleDelay::default(), cx);
                    }),
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .bg(palette.control_fill())
                    .child(step("subtitle-earlier", IconName::Minus, "提前", Direction::Backward))
                    .child(
                        ui::numeric::centered_readout(
                            "subtitle-delay",
                            "字幕时间校正（秒）",
                            value,
                            palette,
                            cx.processor(move |view, seconds, _, cx| {
                                if view.subtitles.active == track && view.subtitle_delay().is_some() {
                                    view.set_subtitle_delay(SubtitleDelay::from_seconds(seconds), cx);
                                }
                            }),
                        )
                        .w(ui::rem(64.)),
                    )
                    .child(step("subtitle-later", IconName::Plus, "延后", Direction::Forward)),
            )
    }

    fn subtitle_choices(
        &self,
        selected: Option<Selected>,
        width: Pixels,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let palette = self.palette.player();
        let dual = selected.is_some_and(|s| s.secondary.is_some());
        let current = Mode::current(selected.is_some(), dual);
        let modes = Mode::ALL.into_iter().fold(
            div()
                .flex()
                .items_center()
                .gap_1()
                .p(px(2.))
                .rounded_md()
                .bg(palette.control_fill()),
            |row, (mode, label)| {
                let disabled = mode == Mode::Dual && self.subtitles.tracks.len() < 2;
                row.child(
                    Button::new(("subtitle-mode", mode as usize))
                        .small()
                        .ghost()
                        .flex_1()
                        .selected(current == mode)
                        .label(label)
                        .disabled(disabled)
                        .when(disabled, |b| b.tooltip("双语需要两条字幕，可载入本地字幕"))
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.choose_subtitle_mode(mode, cx)),
                        ),
                )
            },
        );
        let mut body = div().flex().flex_col().gap_2().child(modes);
        if let Some(selected) = selected {
            let layout = PickerLayout::new(width, dual, window);
            let upper = self.track_picker(selected, false, layout, cx);
            let lower = dual.then(|| self.track_picker(selected, true, layout, cx));
            body = body.child(layout.row(
                upper,
                lower,
                swap_button().on_click(cx.listener(|view, _, _, cx| {
                    if let Some(current) = view.selected_subtitles()
                        && let Some(second) = current.secondary
                    {
                        view.choose_subtitles(current.pick(false, second), cx);
                    }
                })),
            ));
        }
        let policy = self.options.subtitles.policy;
        if policy != SubtitlePolicy::Off {
            body = body.child(
                player::menu_choice(
                    "subtitle-default",
                    self.subtitles.selection == Selection::Default,
                    palette,
                    div().child("跟随默认设置"),
                )
                .on_click(cx.listener(|view, _, _, cx| view.select_subtitle(Selection::Default, cx))),
            );
        }
        body
    }

    fn track_picker(
        &self,
        selected: Selected,
        lower: bool,
        layout: PickerLayout,
        cx: &Context<Self>,
    ) -> Div {
        let index = if lower {
            selected.secondary.unwrap_or(selected.primary)
        } else {
            selected.primary
        };
        let track = &self.subtitles.tracks[index];
        let label = if lower {
            "下方"
        } else if selected.secondary.is_some() {
            "上方"
        } else {
            "语言"
        };
        let palette = self.palette.player();
        let current = track.id;
        let owner = cx.weak_entity();
        let video = self.subtitles.video.clone();
        track.picker(label, layout, palette, move |mut menu, _, cx| {
            let Some(entity) = owner.upgrade() else {
                return menu;
            };
            let mut previous = None;
            for track in entity.read(cx).subtitles.menu_tracks() {
                if previous == Some(false) && track.automatic() {
                    menu = menu.separator();
                }
                previous = Some(track.automatic());
                let id = track.id;
                let owner = owner.clone();
                let video = video.clone();
                menu = menu.item(PopupMenuItem::new(track.title()).checked(id == current).on_click(
                    move |_, _, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            if view.subtitles.video == video
                                && let Some(s) = view.selected_subtitles()
                                && let Some(i) = view.subtitles.tracks.iter().position(|t| t.id == id)
                            {
                                view.choose_subtitles(s.pick(lower, i), cx);
                            }
                        });
                    },
                ));
            }
            menu.max_h(px(280.)).scrollable(true)
        })
    }

    fn subtitle_export_menu(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if !ui_core::capabilities().local_filesystem {
            return None;
        }
        let tracks: Vec<_> = self
            .subtitles
            .menu_tracks()
            .into_iter()
            .filter(|track| matches!(track.source, TrackSource::Online(_)))
            .map(|track| (track.id, track.title()))
            .collect();
        let &(first, _) = tracks.first()?;
        let video = self.subtitles.video.clone();
        let owner = cx.weak_entity();
        let formats = move |menu: PopupMenu, id| {
            SubtitleFormat::ALL.into_iter().fold(menu, |menu, (label, format)| {
                let owner = owner.clone();
                let video = video.clone();
                menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        if view.subtitles.video == video {
                            view.export_subtitle(id, format, window, cx);
                        }
                    });
                }))
            })
        };
        let export = player::sidebar_tool_button("export-subtitle", "download", "导出在线字幕")
            .disabled(self.subtitles.dialog.is_some());
        Some(
            export.dropdown_menu_with_anchor(Anchor::TopCenter, move |mut menu, window, cx| {
                if tracks.len() == 1 {
                    return formats(menu, first);
                }
                for (id, label) in &tracks {
                    let id = *id;
                    let formats = formats.clone();
                    menu = menu.submenu(label.clone(), window, cx, move |menu, _, _| formats(menu, id));
                }
                menu.max_h(px(280.)).scrollable(true)
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::download::Subtitle;
    use gpui_kit::{AssetSource, TestAppContext, TestDispatcher};

    #[test]
    fn subtitle_menus_match_the_clicked_picker_bounds() {
        struct Row(f32, bool, f32);
        impl Render for Row {
            fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                window.set_rem_size(ui::BASE_REM_SIZE * self.2);
                let layout = PickerLayout::new(px(self.0), self.1, window);
                let mut subtitles = Subtitles::default();
                subtitles.replace_cached(&["中文", "English (auto-generated)"].map(|label| Subtitle {
                    label: label.to_owned(),
                    automatic: false,
                    vtt: String::new(),
                }));
                let choices = |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                    menu.item(PopupMenuItem::new("中文").checked(true))
                        .item(PopupMenuItem::new("英语 · AI 生成"))
                };
                let upper = subtitles.tracks[0].picker(
                    if self.1 { "上方" } else { "语言" },
                    layout,
                    Palette::DARK,
                    choices,
                );
                let lower = self
                    .1
                    .then(|| subtitles.tracks[1].picker("下方", layout, Palette::DARK, choices));
                div().p(px(40.)).child(
                    div()
                        .w(px(self.0))
                        .debug_selector(|| "picker-row".into())
                        .child(layout.row(upper, lower, swap_button())),
                )
            }
        }
        let mut app = TestAppContext::build(TestDispatcher::new(0), None);
        app.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::component::set_icon_resolver(cx, |path, _| {
                assert!(ui::icons::Icons.load(path).unwrap().is_some(), "{path}");
                None
            });
            cx.set_global(Palette::DARK);
        });
        for (width, dual, right, scale) in [
            (224., false, false, 1.),
            (224., true, false, 1.),
            (224., true, true, 1.),
            (MENU_WIDTH, false, false, 1.),
            (MENU_WIDTH, true, false, 1.),
            (MENU_WIDTH, true, true, 1.),
            (351., true, false, 1.25),
            (351., true, true, 1.25),
        ] {
            let (_, cx) = app.add_window_view(|_, _| Row(width, dual, scale));
            cx.run_until_parked();
            let row = cx.debug_bounds("picker-row").unwrap();
            let upper = cx.debug_bounds("subtitle-upper").unwrap();
            assert_eq!(upper.left(), row.left());
            if dual {
                let lower = cx.debug_bounds("subtitle-lower").unwrap();
                let swap = cx.debug_bounds("subtitle-swap").unwrap();
                assert_eq!(lower.right(), row.right());
                assert_eq!(upper.top(), lower.top());
                assert!((upper.size.width - lower.size.width).abs() <= px(1.));
                assert!((swap.center().x - row.center().x).abs() <= px(1.));
                assert!(upper.right() <= swap.left() && swap.right() <= lower.left());
            } else {
                assert_eq!(upper.right(), row.right());
            }
            let trigger = if right {
                cx.debug_bounds("subtitle-lower").unwrap()
            } else {
                upper
            };
            cx.simulate_click(trigger.center(), Default::default());
            cx.run_until_parked();
            let menu = cx.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &"popup-menu".into())
                    .unwrap()
                    .bounds()
            });
            assert!((menu.left() - trigger.left()).abs() <= px(1.), "{menu:?} {trigger:?}");
            assert!((menu.right() - trigger.right()).abs() <= px(1.), "{menu:?} {trigger:?}");
            assert!(trigger.size.height >= px(28.));
        }
    }

    #[test]
    fn menu_groups_sources_without_changing_playback_indices() {
        let mut subtitles = Subtitles::default();
        subtitles.replace_cached(
            &[
                "中文（简体）",
                "中文（自动翻译）",
                "English (auto-generated)",
                "English(US)",
            ]
            .map(|label| Subtitle {
                label: label.into(),
                automatic: false,
                vtt: String::new(),
            }),
        );
        let items = subtitles.menu_tracks();
        assert_eq!(
            items.iter().map(|track| track.title()).collect::<Vec<_>>(),
            ["中文（简体）", "英语（美国）", "中文 · AI 翻译", "英语 · AI 生成"]
        );
        for track in items {
            assert_eq!(
                subtitles.track(track.id).map(|t| t.label.as_str()),
                Some(track.label.as_str())
            );
        }
    }
}
