mod popover;
use nsh_core::prelude::*;
pub(crate) use popover::step_slider;
pub use popover::{Popover, percent_slider};
pub use ui_nsh_widgets::sheet::{SheetConfig, SheetPresentation, option_row, sheet_key, sheet_row};
use ui_nsh_widgets::sheet::{SheetLayout, modal_backdrop, sheet};
pub(crate) use ui_nsh_widgets::sheet::{back_row, styled_row};

use crate::{
    policy::{Inset, UiContext, UiFamily, WindowClass},
    tokens::{self, ControlScale, TypeScale},
};

impl From<UiContext> for SheetPresentation {
    fn from(ctx: UiContext) -> Self {
        if ctx.prefers_bottom_sheet() {
            Self::BottomSheet
        } else {
            Self::RightDrawer
        }
    }
}

pub(crate) struct ListSheetMetrics {
    pub max_rows: usize,
    pub header: f32,
    pub min_height: f32,
    pub extra_width: f32,
    pub min_width: f32,
}

impl ListSheetMetrics {
    pub fn layout(
        self,
        ctx: Memo<UiContext>,
        count: impl Fn() -> usize + 'static,
    ) -> Memo<SheetLayout> {
        computed(move || {
            let policy = ctx.get();
            let pad = policy.overscan_padding();
            let height = policy.sheet_row_height() * count().clamp(1, self.max_rows) as f32
                + self.header
                + pad.bottom;
            let max_height =
                (policy.viewport.height.0 * policy.sheet_max_height_ratio()).max(self.min_height);
            let max_width = (policy.viewport.width.0 - pad.left).max(self.min_width);
            let width = (policy.sheet_drawer_width() + self.extra_width + pad.right).min(max_width);
            sheet_layout(policy, policy.into(), width, height.min(max_height), true)
        })
    }
}

fn sheet_layout(
    policy: UiContext,
    presentation: SheetPresentation,
    drawer_width: f32,
    bottom_height: f32,
    dim: bool,
) -> SheetLayout {
    let pad = policy.overscan_padding();
    let safe = policy.safe_area;
    match presentation {
        SheetPresentation::BottomSheet => SheetLayout {
            presentation,
            width: policy.viewport.width.0,
            height: bottom_height,
            padding: Edges {
                top: tokens::space::SM,
                right: safe.right,
                bottom: pad.bottom,
                left: safe.left,
            },
            dim,
        },
        SheetPresentation::RightDrawer => {
            let top = pad.top.max(safe.top)
                + if policy.window == WindowClass::ShortWide && safe.top > 0. {
                    tokens::space::XS
                } else {
                    0.
                };
            SheetLayout {
                presentation,
                width: drawer_width,
                height: policy.viewport.height.0,
                padding: Edges {
                    top,
                    right: pad.right,
                    bottom: pad.bottom,
                    left: 0.,
                },
                dim,
            }
        }
    }
}

/// Render an adaptive sheet with scrim backdrop, tap-outside dismiss, and safe/overscan insets.
///
/// - **RightDrawer** (TV / Landscape): high-opacity obsidian (`0.95` when translucent, `CHROME`
///   when opaque) + whisper left hairline; omits the mouse `×` close button on TV.
///
/// Pair with [`sheet_key`] in the page's key handler to enforce consistent focus trapping and
/// back-dismiss semantics while the sheet is visible.
pub fn adaptive_sheet(
    ctx: Memo<UiContext>,
    config: SheetConfig,
    on_dismiss: impl Fn() + Copy + 'static,
    body: impl IntoElement + 'static,
) -> View {
    let layout = computed(move || {
        let policy = ctx.get();
        let reserved = if config.alongside_video {
            policy.playback_panel_insets()
        } else {
            Inset::ZERO
        };
        let pad = policy.overscan_padding();
        let presentation = if reserved.bottom > 0. {
            SheetPresentation::BottomSheet
        } else {
            policy.into()
        };
        let height = if reserved.bottom > 0. {
            reserved.bottom
        } else {
            (policy.viewport.height.0 * policy.sheet_max_height_ratio())
                .max(200.)
                .min(config.content_height.unwrap_or(f32::INFINITY) + policy.safe_area.bottom)
        };
        let width = if reserved.right > 0. {
            reserved.right
        } else if policy.family() == UiFamily::Phone && policy.window == WindowClass::ShortWide {
            policy.phone_landscape_drawer_width()
        } else {
            let width = policy.sheet_drawer_width();
            let width = if config.translucent && !policy.is_tv() {
                width.min(320.)
            } else {
                width
            };
            (width + pad.right).min((policy.viewport.width.0 - pad.left).max(240.))
        };
        sheet_layout(policy, presentation, width, height, reserved == Inset::ZERO)
    });
    sheet(
        ctx,
        config,
        layout,
        crate::kit::transition::panel(ctx),
        on_dismiss,
        body,
    )
}

pub fn confirmation_key(key: &str, focus: Signal<bool>, choose: impl Fn(bool)) {
    match key {
        "left" | "shiftTab" => focus.set(false),
        "right" | "tab" => focus.set(true),
        "back" => choose(false),
        "ok" => choose(focus.get_untracked()),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn confirmation_dialog(
    input: impl Into<super::InputContext>,
    title: impl IntoReactive<SharedString>,
    message: Option<SharedString>,
    action: &'static str,
    destructive: bool,
    focus: Signal<bool>,
    enabled: impl Fn() -> bool + Copy + 'static,
    choose: impl Fn(bool) + Copy + 'static,
) -> View {
    use super::controls::{ButtonVariant, button};
    let input = input.into();
    let ctx = input.ui_ctx;
    let press = move |confirm: bool| {
        input.note_touch();
        choose(confirm);
    };
    let actions = view()
        .flex_row()
        .gap(px(tokens::space::SM))
        .children([false, true].map(move |confirm| {
            let style = if !confirm {
                ButtonVariant::Outlined
            } else if destructive {
                ButtonVariant::Destructive
            } else {
                ButtonVariant::Primary
            };
            button(
                ctx,
                None,
                if confirm { action } else { "取消" },
                style,
                move || input.keys.get() && focus.get() == confirm,
                || false,
                move || !confirm || enabled(),
                move || press(confirm),
            )
            .flex_1()
            .h(move || px(ControlScale::for_distance(ctx.get().distance).button))
        }));
    modal_backdrop(rgb(tokens::player::SCRIM).opacity(0.65), move || {
        press(false)
    })
    .pt(move || px(ctx.get().overscan_padding().top + tokens::space::SM))
    .pb(move || px(ctx.get().overscan_padding().bottom + tokens::space::SM))
    .pl(move || px(ctx.get().overscan_padding().left + tokens::space::LG))
    .pr(move || px(ctx.get().overscan_padding().right + tokens::space::LG))
    .items_center()
    .justify_center()
    .child(
        view()
            .on_press(|| {})
            .w_full()
            .max_w(move || px(if ctx.get().is_tv() { 504. } else { 420. }))
            .p(px(tokens::space::LG))
            .gap(px(tokens::space::MD))
            .rounded(move || {
                px(if ctx.get().family() == UiFamily::LargeScreen {
                    tokens::radius::SM
                } else {
                    tokens::radius::XL
                })
            })
            .bg(tokens::POPOVER)
            .border_1()
            .border_color(tokens::hairline)
            .child(
                text(title)
                    .text_size(move || px(TypeScale::for_distance(ctx.get().distance).section))
                    .text_color(tokens::INK)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(message.map(|body| {
                text(body)
                    .text_color(tokens::MUTED)
                    .text_size(move || px(TypeScale::for_distance(ctx.get().distance).body))
            }))
            .child(actions),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{DeviceKind, InputMode, Inset};

    #[test]
    fn sheet_presentation_matches_form_factors() {
        let phone_p = UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::Touch,
            Size {
                width: px(412.),
                height: px(915.),
            },
            Inset::ZERO,
            Some(412.),
        );
        assert_eq!(
            SheetPresentation::from(phone_p),
            SheetPresentation::BottomSheet
        );

        let phone_l = UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::Touch,
            Size {
                width: px(915.),
                height: px(412.),
            },
            Inset::ZERO,
            Some(412.),
        );
        assert_eq!(
            SheetPresentation::from(phone_l),
            SheetPresentation::RightDrawer
        );

        let tablet_p = UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::Touch,
            Size {
                width: px(800.),
                height: px(1280.),
            },
            Inset::ZERO,
            Some(800.),
        );
        assert_eq!(
            SheetPresentation::from(tablet_p),
            SheetPresentation::RightDrawer
        );

        let tablet_l = UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::Touch,
            Size {
                width: px(1280.),
                height: px(800.),
            },
            Inset::ZERO,
            Some(800.),
        );
        assert_eq!(
            SheetPresentation::from(tablet_l),
            SheetPresentation::RightDrawer
        );

        let tv = UiContext::from_metrics(
            DeviceKind::AndroidTv,
            InputMode::DpadRemote,
            Size {
                width: px(960.),
                height: px(540.),
            },
            Inset::ZERO,
            Some(540.),
        );
        assert_eq!(SheetPresentation::from(tv), SheetPresentation::RightDrawer);
    }

    #[test]
    fn short_wide_right_drawer_respects_top_safe_area_and_aligns_over_right_pane() {
        let safe = Inset::new(24., 16., 16., 48.);
        let phone_l = UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::Touch,
            Size {
                width: px(915.),
                height: px(412.),
            },
            safe,
            Some(412.),
        );
        assert_eq!(phone_l.window, WindowClass::ShortWide);
        let drawer_w = phone_l.phone_landscape_drawer_width();
        let player_w = phone_l.phone_landscape_player_width();
        assert_eq!(915. - drawer_w, safe.left + player_w);
        assert_eq!(
            phone_l.playback_panel_insets(),
            Inset::new(0., drawer_w, 0., 0.)
        );

        let layout = sheet_layout(
            phone_l,
            SheetPresentation::RightDrawer,
            drawer_w,
            260.,
            false,
        );
        assert!(layout.padding.top >= safe.top);
        assert_eq!(layout.padding.top, safe.top + tokens::space::XS);
        assert_eq!(layout.padding.right, safe.right);
        assert_eq!(layout.padding.bottom, safe.bottom);
        assert_eq!(layout.width, drawer_w);
    }
}
