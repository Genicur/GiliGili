use super::*;
use crate::{
    kit::controls::{ButtonVariant, button},
    theme::icons::{BRAND_MARK, EXTERNAL, STAR, icon},
    updates::{ProgressBar, VERSION},
};
use ui_nsh_widgets::focus::{focus_border_width, shows_focus};

const SUPPORT_TEXT: &str = "如果觉得好用，求个免费的 Star 支持～";

fn brand_badge() -> View {
    view()
        .size(px(28.))
        .flex_none()
        .rounded(px(tokens::radius::SM))
        .bg(rgb(0xF5F6F8))
        .items_center()
        .justify_center()
        .child(icon(BRAND_MARK, 18., || rgb(0x111318)))
}

fn version_pill(ctx: Memo<policy::UiContext>) -> View {
    view()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(tokens::radius::XS))
        .bg(tokens::SEGMENT_TROUGH)
        .child(
            text(format!("v{VERSION}"))
                .text_size(move || px(TypeScale::for_distance(ctx.get().distance).meta))
                .text_color(tokens::MUTED)
                .number_of_lines(1),
        )
}

fn link_button(
    ctx: Memo<policy::UiContext>,
    id: &'static str,
    leading: Option<&'static str>,
    caption: &'static str,
    variant: ButtonVariant,
    press: impl Fn() + 'static,
) -> View {
    let base = button(
        ctx,
        leading,
        caption,
        variant,
        || false,
        || false,
        || true,
        press,
    );
    base.test_id(id)
        .child(icon(EXTERNAL, 13., || tokens::MUTED.rgba()))
}

impl Editor {
    pub(super) fn open_external(self, url: String) {
        spawn_in(self.save.owner, async move {
            if !open_url(url).await {
                self.message.set("无法打开浏览器".into());
            }
        });
    }

    pub(super) fn app_update_row(self, focused: impl Fn() -> bool + Copy + 'static) -> View {
        let ctx = self.shell.ui_ctx;
        let shell = self.shell;
        let install_supported = shell.app_update;
        let can_open_url = !shell.tv;
        let focus_visible = move || shows_focus(ctx.get(), focused());
        view()
            .w_full()
            .flex_col()
            .gap(px(tokens::space::SM))
            .py(px(tokens::space::XS))
            .rounded(px(tokens::radius::SM))
            .border(move || {
                px(if focus_visible() {
                    focus_border_width(ctx.get())
                } else {
                    0.
                })
            })
            .border_color(move || {
                if focus_visible() {
                    tokens::FOCUS_RING.rgba()
                } else {
                    tokens::transparent()
                }
            })
            .bg(move || {
                if focus_visible() {
                    tokens::FOCUS_FILL.rgba()
                } else {
                    tokens::transparent()
                }
            })
            .child(dynamic(move || {
                let card = shell.updates.snapshot(install_supported, can_open_url);
                let status_text = card.status.clone();
                let failed = card.failed;
                let notes_url = card.notes_url.clone();
                let percent = card.percent.clone();
                let cancel_label = card.cancel;
                let action = card.action;
                let bar = card.bar;

                let identity = view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(tokens::space::SM))
                    .flex_1()
                    .min_w(px(180.))
                    .child(brand_badge())
                    .child(
                        text(app_core::APP_NAME)
                            .text_size(move || px(TypeScale::for_distance(ctx.get().distance).body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens::INK)
                            .number_of_lines(1),
                    )
                    .child(version_pill(ctx))
                    .children(notes_url.map(move |url| {
                        link_button(
                            ctx,
                            "app-update-notes",
                            None,
                            "更新日志",
                            ButtonVariant::Ghost,
                            move || {
                                shell.note_touch_input();
                                self.focus_item(Setting::AppUpdate);
                                self.open_external(url.clone());
                            },
                        )
                    }));

                let controls = view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(tokens::space::SM))
                    .child(
                        text(status_text)
                            .test_id("app-update-status")
                            .text_size(move || px(TypeScale::for_distance(ctx.get().distance).meta))
                            .text_color(move || {
                                if failed {
                                    tokens::status::DANGER.rgba()
                                } else {
                                    tokens::MUTED.rgba()
                                }
                            }),
                    )
                    .children(percent.map(move |value| {
                        text(value)
                            .test_id("app-update-percent")
                            .text_size(move || px(TypeScale::for_distance(ctx.get().distance).meta))
                            .text_color(tokens::MUTED)
                            .number_of_lines(1)
                    }))
                    .children(cancel_label.map(move |label| {
                        button(
                            ctx,
                            None,
                            label,
                            ButtonVariant::Outlined,
                            || false,
                            || false,
                            || true,
                            move || {
                                shell.note_touch_input();
                                self.focus_item(Setting::AppUpdate);
                                shell.updates.cancel();
                            },
                        )
                        .test_id("app-update-cancel")
                    }))
                    .children(action.map(move |kind| {
                        let variant = if kind.is_primary() {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Outlined
                        };
                        button(
                            ctx,
                            None,
                            kind.label(),
                            variant,
                            || false,
                            || false,
                            || true,
                            move || {
                                shell.note_touch_input();
                                self.focus_item(Setting::AppUpdate);
                                match kind {
                                    crate::updates::PrimaryAction::Check => {
                                        shell.start_update_check()
                                    }
                                    crate::updates::PrimaryAction::Download => {
                                        shell.start_update_download()
                                    }
                                    crate::updates::PrimaryAction::Install => {
                                        shell.install_update()
                                    }
                                    crate::updates::PrimaryAction::Retry => shell.retry_update(),
                                }
                            },
                        )
                        .test_id("app-update-action")
                    }));

                view()
                    .w_full()
                    .flex_col()
                    .gap(px(tokens::space::SM))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(tokens::space::SM))
                            .child(identity)
                            .child(controls),
                    )
                    .children(bar.map(move |progress| {
                        let fill = match progress {
                            ProgressBar::Download(fraction) => view()
                                .h_full()
                                .w(relative(fraction.clamp(0.02, 1.)))
                                .rounded(px(2.))
                                .bg(tokens::ACCENT),
                            ProgressBar::Busy => view()
                                .h_full()
                                .w(relative(0.35))
                                .rounded(px(2.))
                                .bg(move || tokens::ACCENT.rgba().opacity(0.65)),
                        };
                        view()
                            .test_id("app-update-progress")
                            .w_full()
                            .h(px(4.))
                            .rounded(px(2.))
                            .overflow_hidden()
                            .bg(tokens::SEGMENT_TROUGH)
                            .child(fill)
                    }))
            }))
    }

    pub(super) fn support_links_row(self, focused: impl Fn() -> bool + Copy + 'static) -> View {
        let ctx = self.shell.ui_ctx;
        let shell = self.shell;
        let focus_visible = move || shows_focus(ctx.get(), focused());
        view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(tokens::space::SM))
            .py(px(tokens::space::XS))
            .rounded(px(tokens::radius::SM))
            .border(move || {
                px(if focus_visible() {
                    focus_border_width(ctx.get())
                } else {
                    0.
                })
            })
            .border_color(move || {
                if focus_visible() {
                    tokens::FOCUS_RING.rgba()
                } else {
                    tokens::transparent()
                }
            })
            .bg(move || {
                if focus_visible() {
                    tokens::FOCUS_FILL.rgba()
                } else {
                    tokens::transparent()
                }
            })
            .child(
                text(SUPPORT_TEXT)
                    .flex_1()
                    .min_w(px(160.))
                    .text_size(move || px(TypeScale::for_distance(ctx.get().distance).meta))
                    .text_color(tokens::MUTED),
            )
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(tokens::space::SM))
                    .child(link_button(
                        ctx,
                        "settings-feedback",
                        None,
                        "问题反馈",
                        ButtonVariant::Outlined,
                        move || {
                            shell.note_touch_input();
                            self.focus_item(Setting::SupportLinks);
                            self.open_external(format!("{}/issues", app_core::REPOSITORY_URL));
                        },
                    ))
                    .child(link_button(
                        ctx,
                        "settings-star",
                        Some(STAR),
                        "Star",
                        ButtonVariant::Outlined,
                        move || {
                            shell.note_touch_input();
                            self.focus_item(Setting::SupportLinks);
                            self.open_external(app_core::REPOSITORY_URL.to_owned());
                        },
                    )),
            )
    }
}
