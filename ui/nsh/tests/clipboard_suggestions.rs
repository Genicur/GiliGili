mod common;
use common::*;
use mobile_client::preferences::Preferences;
use nsh_core::prelude::{Size, px};
use serde_json::json;

#[test]
fn foreground_links_are_opt_in_and_never_replace_an_explicit_share() -> Result<(), String> {
    let (_root, mut ui) = guest_with_device(false, false, false, true, Some(800))?;
    ui.set_viewport(Size {
        width: px(1024.),
        height: px(960.),
    })?;
    expect(&mut ui, "id:rail-settings")?;
    let event = "giligili.clipboardSuggestion";
    let short = json!("https://b23.tv/abc?tag=discard");
    ui.send_host_event(event, short.clone())?;
    assert!(ui.screen().id("id:incoming-capsule").is_err());
    ui.press("id:rail-settings")?;
    ui.wait_for("id:settings-cat-4")?;
    ui.press("id:settings-cat-4")?;
    ui.wait_for("id:settings-clipboard-links")?;
    ui.press("id:settings-clipboard-links")?;
    wait_checked(
        &mut ui,
        "id:settings-clipboard-links",
        nsh_core::Checked::True,
    )?;
    assert!(
        Preferences::load()
            .map_err(|_| "read preferences")?
            .clipboard_links
    );
    ui.send_host_event(event, json!("ordinary text"))?;
    assert!(ui.screen().id("id:incoming-capsule").is_err());
    ui.send_host_event(event, short.clone())?;
    expect(&mut ui, "id:incoming-capsule")?;
    assert!(ui.screen().id("id:incoming-card").is_err());
    ui.send_url_scheme("https://www.bilibili.com/video/BV1B7411m7LV");
    expect(&mut ui, "id:incoming-listen")?;
    ui.send_host_event(event, short)?;
    ui.settle();
    assert!(ui.screen().id("id:incoming-listen").is_ok());
    ui.press("id:incoming-close")?;
    assert_eq!(media_id(ui.screen()), None);
    Ok(())
}
