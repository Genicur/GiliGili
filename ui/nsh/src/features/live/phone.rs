use super::*;
use nsh_client::comments::{Control, LiveDanmaku};

pub(super) const QUALITY_WIDTH: f32 = 92.;

pub(super) fn inline_refresh(ctx: crate::policy::UiContext) -> bool {
    ctx.viewport.width.0 - ctx.fullscreen_hud_insets().horizontal()
        >= 7. * tokens::MIN_TOUCH_TARGET + QUALITY_WIDTH
}

pub(super) fn inline_quality(ctx: crate::policy::UiContext) -> bool {
    ctx.viewport.width.0 - ctx.fullscreen_hud_insets().horizontal() >= 7. * tokens::MIN_TOUCH_TARGET
}

impl Room {
    pub(super) fn phone_controls(self) -> View {
        view()
            .test_id("live-controls-phone")
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(self.control(Tool::Play))
            .child(when(
                move || inline_refresh(self.shell.policy()),
                move || self.control(Tool::Refresh),
            ))
            .child(self.control(Tool::Chat))
            .child(self.control(Tool::DanmakuSettings))
            .child(when(
                move || inline_quality(self.shell.policy()),
                move || self.control(Tool::Quality),
            ))
            .child(self.control(Tool::Sound))
            .child(self.control(Tool::More))
            .child(self.expand_button())
    }

    pub(super) fn save_danmaku(self) {
        let settings = self.shell.preferences.with_untracked(|p| p.live_danmaku);
        if self.shell.client.get().save_live_danmaku(settings).is_err() {
            self.notify("直播弹幕设置保存失败".into());
        }
    }

    pub(super) fn danmaku_sheet(self) -> View {
        let save = Task::new();
        let change = move |settings: Option<LiveDanmaku>| {
            if self.shell.preferences.with_untracked(|p| p.live_danmaku) == settings {
                return;
            }
            self.shell.preferences.update(|p| p.live_danmaku = settings);
            save.start(async move {
                timer(Duration::from_millis(250)).await;
                self.save_danmaku();
            });
        };
        let controls = player::danmaku_appearance(
            self.shell,
            move || self.danmaku.get(),
            Control::FullscreenSize,
            true,
            move |next| change(Some(LiveDanmaku::from(&next))),
        );
        let reset = view()
            .test_id("live-danmaku-reset")
            .role(AccessibilityRole::Button)
            .label("恢复默认")
            .h(px(tokens::MIN_TOUCH_TARGET))
            .items_center()
            .justify_center()
            .on_press(move || {
                self.shell.note_touch_input();
                change(None);
            })
            .child(
                text("恢复默认")
                    .text_size(px(14.))
                    .text_color(tokens::ACCENT),
            );
        let mut config = SheetConfig::new("live-options", "直播弹幕设置").translucent();
        config.content_height =
            Some(kit::sheet::bottom_sheet_chrome(false) + 5. * tokens::MIN_TOUCH_TARGET + 16.);
        adaptive_sheet(
            self.shell.ui_ctx,
            config,
            move || self.back(),
            scroll()
                .flex_1()
                .min_h_0()
                .child(view().p(px(8.)).child(controls).child(reset)),
        )
    }
}
