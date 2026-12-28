pub use ui_nsh_widgets::icons;

#[cfg(test)]
mod tests {
    #[test]
    fn icon_motion_tokens_match_ui_model() {
        use ui_model::motion as model;
        use ui_nsh_widgets::tokens::motion as nsh;

        assert_eq!(nsh::CHEVRON_TURN_MS, model::CHEVRON_TURN_MS as f32);
        assert_eq!(nsh::CONFIRM_POP_UP_MS, model::CONFIRM_POP_UP_MS as f32);
        assert_eq!(
            nsh::CONFIRM_POP_SETTLE_MS,
            model::CONFIRM_POP_SETTLE_MS as f32
        );
        assert_eq!(nsh::CONFIRM_POP_START_SCALE, model::CONFIRM_POP_START_SCALE);
        assert_eq!(nsh::CONFIRM_POP_PEAK_SCALE, model::CONFIRM_POP_PEAK_SCALE);
        assert_eq!(
            nsh::TOGGLE_PULSE_START_SCALE,
            model::TOGGLE_PULSE_START_SCALE
        );
        assert_eq!(nsh::TOGGLE_PULSE_PEAK_SCALE, model::TOGGLE_PULSE_PEAK_SCALE);
        assert_eq!(
            nsh::TOGGLE_PULSE_UP_MS + nsh::TOGGLE_PULSE_SETTLE_MS,
            model::TOGGLE_PULSE_MS as f32
        );
        assert_eq!(
            nsh::REJECT_SHAKE_STEP_MS * 4.,
            model::REJECT_SHAKE_MS as f32
        );
        assert_eq!(nsh::REJECT_SHAKE_PX, model::REJECT_SHAKE_PX);
    }
}
pub(crate) mod local;
mod paint;
pub(crate) use paint::{TV_FONT_TIERS, dark_for, install, tv_font_tier};
pub mod tokens;
