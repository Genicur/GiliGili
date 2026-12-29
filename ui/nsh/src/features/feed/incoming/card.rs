use super::*;
use crate::policy::CapsuleStyle;
use nsh_base::dialog;

fn logo() -> impl IntoElement {
    svg(ImageSrc::svg_markup(include_str!(
        "../../../../../../assets/brand/logo.svg"
    )))
    .size(px(28.))
}

fn glass(style: CapsuleStyle, compact: bool) -> View {
    let (tint, radius, stiffness, damping) = match style {
        CapsuleStyle::Ios => (0x050609ed, 36., 355., 31.),
        CapsuleStyle::Left => (0x11191bd9, 23., 525., 38.),
        CapsuleStyle::HyperOs => (0x101123dc, 27., 465., 34.),
        CapsuleStyle::ColorOs => (0x081524d9, 30., 420., 31.),
        CapsuleStyle::Standard => (0x0b101bd9, 22., 480., 36.),
    };
    let base = view()
        .rounded(px(if compact { 24. } else { radius }))
        .overflow_hidden()
        .backdrop_blur(px(26.))
        .bg(rgba(tint))
        .border_1()
        .border_color(rgba(0xffffff54))
        .bg_linear_to_b()
        .gradient_from(rgba(0xaedbff29))
        .gradient_to(rgba(0x809bf00b));
    if untracked(reduce_motion) {
        return base;
    }
    let spring = animated_value(0.);
    let _ = spring.spring(
        1.,
        Spring {
            stiffness,
            damping,
            mass: 1.,
            velocity: None,
            frame_rate: None,
        },
    );
    cleanup(move || spring.stop());
    let start = if compact { 0.86 } else { 0.68 };
    let offset = if compact { -12. } else { -38. };
    base.bind_scale(&spring.interpolate(&[0., 1.], &[start, 1.]))
        .bind_translate_y(&spring.interpolate(&[0., 1.], &[offset, 0.]))
        .bind_opacity(&spring.interpolate(&[0., 0.65, 1.], &[0., 1., 1.]))
}

impl Inbox {
    fn close_button(self) -> View {
        view()
            .size(px(44.))
            .items_center()
            .justify_center()
            .test_id("incoming-close")
            .role(AccessibilityRole::Button)
            .label("关闭链接提示")
            .on_press(move || self.dismiss())
            .child(
                view()
                    .size(px(26.))
                    .rounded(px(13.))
                    .items_center()
                    .justify_center()
                    .bg(rgba(0xffffff18))
                    .child(icon(CLOSE, 15., || rgb(0xffffff))),
            )
    }

    pub(super) fn capsule(self) -> View {
        spawn(async move {
            timer(std::time::Duration::from_secs(10)).await;
            if self.compact.get_untracked() {
                self.dismiss();
            }
        });
        let style = self.browser.shell.capsule_style;
        let container = view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::BoxNone)
            .pt(|| safe_area().top + px(6.));
        let container = if style == CapsuleStyle::Left {
            container.items_start().pl(|| safe_area().left + px(12.))
        } else {
            container.items_center()
        };
        container.child(
            glass(style, true)
                .flex_row()
                .items_center()
                .on_pan_end(move |e: &PanEvent| {
                    if !e.cancelled && (e.translation.y.0 < -24. || e.translation.x.0.abs() > 40.) {
                        self.dismiss();
                    }
                })
                .child(
                    view()
                        .h(px(44.))
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .pl(px(10.))
                        .test_id("incoming-capsule")
                        .role(AccessibilityRole::Button)
                        .label("展开哔哩哔哩链接")
                        .on_press(move || self.compact.set(false))
                        .on_long_press(move || self.compact.set(false))
                        .child(logo())
                        .child(
                            text(move || {
                                self.pending.with(|p| match p {
                                    Some(Prompt::Resolved(_, _)) => "解析完成",
                                    Some(Prompt::Resolving) => "正在解析…",
                                    Some(Prompt::Failed(_)) => "重试解析",
                                    Some(Prompt::Unsupported) => "未识别链接",
                                    _ => "B 站链接",
                                })
                            })
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xffffff))
                            .text_size(px(14.)),
                        )
                        .child(icon(CHEVRON_DOWN, 15., || rgb(0xc2dcff))),
                )
                .child(self.close_button()),
        )
    }

    pub(super) fn surface(self) -> impl IntoElement {
        let panel = glass(self.browser.shell.capsule_style, false)
            .w_full()
            .max_w(px(408.))
            .test_id("incoming-card")
            .px(px(16.))
            .pt(px(5.))
            .pb(px(16.))
            .gap(px(6.))
            .on_press(|| {})
            .on_pan_end(move |e: &PanEvent| {
                if !e.cancelled && (e.translation.y.0 < -28. || e.translation.x.0.abs() > 52.) {
                    self.compact.set(true);
                }
            })
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .child(
                        view()
                            .flex_row()
                            .h(px(44.))
                            .gap(px(6.))
                            .items_center()
                            .flex_1()
                            .test_id("incoming-collapse")
                            .role(AccessibilityRole::Button)
                            .label("收起链接卡片")
                            .on_press(move || self.compact.set(true))
                            .child(logo())
                            .child(
                                text("GiliGili")
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xffffff)),
                            )
                            .child(view().flex_1())
                            .child(icon(LINK, 14., || rgb(0xdce8f8)))
                            .child(
                                text(move || {
                                    self.pending.with(|p| match p {
                                        Some(
                                            Prompt::Confirm(Incoming::Short(link))
                                            | Prompt::Failed(link),
                                        ) => link.host().to_owned(),
                                        _ => "哔哩哔哩".into(),
                                    })
                                })
                                .text_size(px(12.))
                                .text_color(rgb(0xdce8f8)),
                            ),
                    )
                    .child(self.close_button()),
            )
            .child(dynamic(move || {
                self.pending.get().map(|prompt| self.card(prompt))
            }));
        dialog()
            .animation(nsh_core::ModalAnimation::None)
            .auto_focus(false)
            .on_cancel(move || self.dismiss())
            .child(
                view()
                    .flex_1()
                    .items_center()
                    .pl(|| safe_area().left + px(12.))
                    .pr(|| safe_area().right + px(12.))
                    .pt(|| safe_area().top + px(6.))
                    .child(
                        view()
                            .absolute()
                            .inset_0()
                            .bg(rgba(0x05102a40))
                            .on_press(move || self.dismiss()),
                    )
                    .child(panel),
            )
    }

    fn card(self, prompt: Prompt) -> View {
        let cancel = match &prompt {
            Prompt::Confirm(_) => "忽略",
            Prompt::Resolving => "取消",
            _ => "关闭",
        };
        let mut poster = None;
        let mut listen = false;
        let (title, subtitle, primary) = match prompt {
            Prompt::Confirm(Incoming::Short(_)) => (
                "打开哔哩哔哩链接？".into(),
                "确认后联网解析短链接".into(),
                Some("解析链接"),
            ),
            Prompt::Confirm(Incoming::Content(target)) | Prompt::Resolved(target, None) => {
                listen = matches!(target, Target::Online(_)) && self.browser.shell.online_audio;
                let title = if matches!(target, Target::Online(_)) {
                    "打开分享的视频？"
                } else {
                    "打开分享的内容？"
                };
                (
                    title.into(),
                    Incoming::Content(target).description(),
                    Some("打开"),
                )
            }
            Prompt::Resolved(target, Some(data)) => {
                listen = matches!(target, Target::Online(_)) && self.browser.shell.online_audio;
                poster = data.cover;
                let mut subtitle = data.owner;
                if let Some(duration) = data.duration {
                    subtitle.push_str(&format!(" · {}", clock(duration.as_secs())));
                }
                if let Target::Online(link) = target {
                    if let Some(p) = link.part {
                        subtitle.push_str(&format!(" · P{p}"));
                    }
                    if let Some(t) = link.start {
                        subtitle.push_str(&format!(" · 从 {} 开始", clock(t.as_secs())));
                    }
                }
                (data.title, subtitle, Some("播放"))
            }
            Prompt::Resolving => ("正在解析链接…".into(), "仅打开支持的站内内容".into(), None),
            Prompt::Unsupported => (
                "未识别到支持的链接".into(),
                "请分享哔哩哔哩的站内内容".into(),
                None,
            ),
            Prompt::Failed(_) => (
                "暂时无法解析".into(),
                "请检查网络后重试".into(),
                Some("重试"),
            ),
        };
        let mut buttons = view().flex_row().gap(px(10.));
        if listen {
            buttons = buttons.child(action(
                "incoming-listen",
                if self.browser.shell.background_audio {
                    "后台听视频"
                } else {
                    "听视频"
                },
                Some(HEADSET),
                false,
                move || self.accept(true),
            ));
        } else {
            buttons = buttons.child(action("incoming-cancel", cancel, None, false, move || {
                self.dismiss()
            }));
        }
        if let Some(label) = primary {
            buttons = buttons.child(action(
                "incoming-accept",
                label,
                (label == "播放").then_some(PLAY_SOLID),
                true,
                move || self.accept(false),
            ));
        }
        view()
            .map(crate::kit::transition::fade(130.))
            .gap(px(15.))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(poster.map(|src| {
                        image(ImageSrc::from(src))
                            .w(px(82.))
                            .h(px(58.))
                            .rounded(px(10.))
                            .object_fit(nsh_core::ResizeMode::Cover)
                    }))
                    .child(
                        view()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                text(title)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xffffff))
                                    .text_size(px(16.))
                                    .number_of_lines(2),
                            )
                            .child(
                                text(subtitle)
                                    .text_color(rgb(0xdce8f8))
                                    .text_size(px(13.))
                                    .number_of_lines(2),
                            ),
                    ),
            )
            .child(buttons)
    }
}

fn action(
    id: &'static str,
    label: &'static str,
    glyph: Option<&'static str>,
    primary: bool,
    press: impl Fn() + 'static,
) -> View {
    let ink = rgb(if primary { 0x091d2b } else { 0xffffff });
    view()
        .test_id(id)
        .role(AccessibilityRole::Button)
        .flex_1()
        .flex_row()
        .gap(px(6.))
        .h(px(44.))
        .rounded(px(22.))
        .items_center()
        .justify_center()
        .bg(if primary {
            rgb(0xa6dcff)
        } else {
            rgba(0xffffff24)
        })
        .border_1()
        .border_color(rgba(0xffffff42))
        .on_press(press)
        .child(glyph.map(|source| icon(source, 17., move || ink)))
        .child(
            text(label)
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink),
        )
}
