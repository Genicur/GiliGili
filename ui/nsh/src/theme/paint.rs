use mobile_client::preferences::{Preferences, appearance::AppearanceMode};
use nsh_core::prelude::*;
use ui_model::design::theme::{AccentChoice, DarkTheme, LightTheme, Palette};

use ui_nsh_widgets::tokens::{UiPalette, provide_palette};

pub(crate) const TV_FONT_TIERS: [(&str, u16); 3] = [("标准", 100), ("大", 115), ("超大", 125)];

pub(crate) fn tv_font_tier(scale: Option<u16>) -> usize {
    match scale {
        Some(v) if v >= 120 => 2,
        Some(v) if v >= 108 => 1,
        _ => 0,
    }
}

pub(crate) fn install(preferences: Signal<Preferences>, tv: bool) {
    let settings = computed(move || preferences.with(|p| p.appearance));
    let mode = computed(move || settings.get().mode);
    effect(move || {
        set_color_scheme(if tv {
            Appearance::Dark
        } else {
            match mode.get() {
                AppearanceMode::Light => Appearance::Light,
                AppearanceMode::Dark => Appearance::Dark,
                AppearanceMode::System => Appearance::System,
            }
        });
    });
    let scale = computed(move || settings.get().font_scale);
    effect(move || {
        let factor = if tv {
            Some(f32::from(TV_FONT_TIERS[tv_font_tier(scale.get())].1) / 100.)
        } else {
            scale.get().map(|value| f32::from(value) / 100.)
        };
        set_font_scale(factor);
    });
    let palette = computed(move || {
        preferences.with(|p| {
            let a = p.appearance;
            (a.mode, a.light, a.dark, a.accent, a.active_seed(p.visuals))
        })
    });
    let colors = computed(move || {
        if tv {
            return Palette::new(
                LightTheme::DEFAULT,
                DarkTheme::Default,
                AccentChoice::Theme,
                true,
            );
        }
        let (mode, light, night, accent, seed) = palette.get();
        let dark = match mode {
            AppearanceMode::System => dark(),
            AppearanceMode::Light => false,
            AppearanceMode::Dark => true,
        };
        match seed {
            Some(seed) => Palette::generated(seed, dark),
            None => Palette::new(light, night, accent, dark),
        }
    });
    provide_palette(computed(move || {
        let mut palette = widget_palette(colors.get());
        if !tv && let Some(effect) = super::local::backdrop() {
            palette.surface = palette.surface.opacity(f32::from(effect.surface) / 100.);
            palette.chrome = palette.chrome.opacity(f32::from(effect.chrome) / 100.);
        }
        palette
    }));
}

fn widget_palette(p: Palette) -> UiPalette {
    UiPalette {
        background: rgb(p.base.background),
        chrome: rgb(p.base.chrome),
        popover: rgb(p.base.popover),
        surface: rgb(p.base.surface),
        input: rgb(p.base.input),
        ink: rgb(p.base.ink),
        muted: rgb(p.base.muted),
        meta: rgb(p.base.meta),
        border: rgb(p.base.border),
        hover: rgb(p.base.hover),
        pressed: rgb(p.base.pressed),
        accent: rgb(p.accent.fill),
        player_accent: rgb(p.player_accent),
        accent_hover: rgb(p.accent.hover),
        accent_active: rgb(p.accent.active),
        selection: rgb(p.accent.selection),
        on_accent: rgb(p.on_accent),
        divider: rgb(p.divider),
        danger: rgb(p.status.danger.ink),
        danger_tint: rgb(p.status.danger.tint),
        warning: rgb(p.status.warning.ink),
        warning_tint: rgb(p.status.warning.tint),
        info_tint: rgb(p.status.info.tint),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widget_fallback_matches_default_dark_theme() {
        let settings = mobile_client::preferences::appearance::Appearance::default();
        assert_eq!(
            UiPalette::default(),
            widget_palette(Palette::new(
                settings.light,
                settings.dark,
                settings.accent,
                true
            ))
        );
    }

    #[test]
    fn tv_font_tier_maps_scales_into_three_viewing_distance_tiers() {
        assert_eq!(tv_font_tier(None), 0);
        assert_eq!(tv_font_tier(Some(85)), 0);
        assert_eq!(tv_font_tier(Some(100)), 0);
        assert_eq!(tv_font_tier(Some(115)), 1);
        assert_eq!(tv_font_tier(Some(125)), 2);
        assert_eq!(TV_FONT_TIERS[0], ("标准", 100));
        assert_eq!(TV_FONT_TIERS[1], ("大", 115));
        assert_eq!(TV_FONT_TIERS[2], ("超大", 125));
    }
}
