mod common;

use common::*;
use mobile_client::preferences::{Preferences, SuperResolutionMode};
use nsh_core::prelude::{Size, px};

#[test]
fn phone_hides_manual_decode_and_exposes_super_resolution_setting() -> Result<(), String> {
    let (_root, mut ui) = guest_with_device(false, false, false, false, Some(360))?;
    ui.set_viewport(Size {
        width: px(360.),
        height: px(740.),
    })?;
    ui.wait_for("text:我的")?;
    ui.press("text:我的")?;
    ui.wait_for("id:mine-settings")?;
    ui.press("id:mine-settings")?;
    ui.wait_for("id:settings-quality")?;
    assert!(ui.screen().id("id:settings-hardware-decode").is_err());
    wait_selected(&mut ui, "id:settings-super-resolution-option-0")?;

    ui.press("id:settings-super-resolution-option-2")?;
    wait_selected(&mut ui, "id:settings-super-resolution-option-2")?;
    assert_eq!(
        Preferences::load()
            .map_err(|_| "load prefs")?
            .super_resolution,
        SuperResolutionMode::Quality
    );

    ui.press("id:settings-search")?;
    ui.type_text("id:settings-query", "Anime4K")?;
    ui.wait_for("id:find-settings-super-resolution")?;
    ui.press("id:find-settings-super-resolution")?;
    ui.press("id:settings-super-resolution-option-1")?;
    wait_selected(&mut ui, "id:settings-super-resolution-option-1")?;
    assert_eq!(
        Preferences::load()
            .map_err(|_| "load updated sr")?
            .super_resolution,
        SuperResolutionMode::Performance
    );
    Ok(())
}
