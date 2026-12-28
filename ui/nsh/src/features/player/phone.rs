use super::*;
use crate::kit::player_chrome::hud_chip;

impl Player {
    pub(super) fn phone(self, height: Signal<f32>) -> View {
        self.chrome_touch(height, move || {
            let bar = self.layout();
            let ctx = self.shell.ui_ctx;
            let row = self.transport_row(bar);
            [
                self.touch_top_bar(
                    bar,
                    when(
                        move || bar.get().visible(Tool::DanmakuList),
                        move || {
                            hud_chip(
                                ctx,
                                "弹幕列表",
                                move || self.tool.get() == Some(Tool::DanmakuList),
                                move || self.drawer_tab() == Some(FullscreenDrawerTab::Danmaku),
                                move || self.hud_press(Tool::DanmakuList),
                            )
                            .test_id("player-drawer-danmaku")
                        },
                    ),
                ),
                self.bottom_panel(self.playback_actions(row, bar)),
            ]
        })
    }
}
