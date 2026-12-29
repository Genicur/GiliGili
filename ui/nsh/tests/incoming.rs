//! Exercise the engine's actual URL queue and native alert replies.
//! Never log the received URL, the access tree or source props.
mod common;

use std::{collections::BTreeSet, time::Duration};

use common::*;
use nsh_core::prelude::{Size, point, px};
use nsh_testing::{DialogAnswer, DragOptions, Headless};
use serde_json::json;

#[test]
fn manifest_and_nsh_claim_the_same_explicit_web_hosts() {
    let manifest = include_str!("../../../apps/android/app/src/main/AndroidManifest.xml");
    let hosts: BTreeSet<_> = manifest
        .split("android:host=\"")
        .skip(1)
        .filter_map(|attribute| attribute.split_once('"').map(|(value, _)| value))
        .collect();
    let links = ui_nsh::incoming_links();
    let claimed: BTreeSet<_> = links.web().iter().map(|link| link.host()).collect();
    assert_eq!(hosts, claimed);
    assert_eq!(claimed.len(), mobile_client::incoming::web_hosts().count());
    assert!(!manifest.contains("autoVerify=\"true\""));
    assert!(!manifest.contains("android:host=\"*"));
    assert!(links.schemes().is_empty());
    assert!(links.check("https://example.org/").is_err());
    assert!(links.check("file:///tmp/file").is_err());
}

fn receive(ui: &mut Headless, value: &str) -> Result<(), &'static str> {
    let count = ui.screen().dialogs().len();
    ui.send_url_scheme(value);
    ui.wait_until("dialog", Duration::from_secs(6), move |s| {
        s.dialogs().len() > count
    })
    .map_err(|_| "missing preview")
}

fn open(ui: &mut Headless) -> Result<(), &'static str> {
    ui.answer_dialog(DialogAnswer::Press("打开".into()))
        .map_err(|_| "accept share")
}

fn media_state(ui: &Headless) -> Option<(u64, bool)> {
    let v = ui.screen().native_component("id:native-player").ok()??;
    let source = v.props.get("source")?;
    Some((
        source.get("positionMs")?.as_u64()?,
        source.get("playing")?.as_bool()?,
    ))
}

#[test]
#[ignore = "requires a public video and guest catalog"]
fn newer_offer_supersedes_old_and_return_restores_paused_parent() -> Result<(), &'static str> {
    let (_private, mut ui) = guest()?;
    ui.answer_dialogs_myself();
    receive(&mut ui, "https://b23.tv/abc?tracking=discard")?;
    let old = ui.pending_dialog().ok_or("preview")?.id;
    receive(
        &mut ui,
        "https://www.bilibili.com/video/BV1B7411m7LV?t=12&tag=discard",
    )?;
    assert!(ui.screen().dialog_closed(old));
    assert!(media_id(ui.screen()).is_none());
    let summary = ui
        .pending_dialog()
        .and_then(|d| d.message.as_deref())
        .ok_or("new preview")?;
    assert!(summary.contains("12 秒") && !summary.contains("discard"));
    open(&mut ui)?;
    let first = wait_media(&mut ui, 0)?;
    assert_eq!(media_state(&ui), Some((12000, true)));
    ui.native_event(
        "id:native-player",
        "status",
        json!({"id": first, "phase":"ready", "foreground":true,"playing":false, "firstFrame":true,
            "positionMs":28750, "durationMs":590000}),
    )
    .map_err(|_| "parent location")?;
    receive(&mut ui, "https://www.bilibili.com/video/BV1B7411m7LV?t=75")?;
    ui.answer_dialog(DialogAnswer::Dismiss)
        .map_err(|_| "decline")?;
    assert_eq!(media_id(ui.screen()), Some(first));
    receive(&mut ui, "https://www.bilibili.com/video/BV1B7411m7LV?t=75")?;
    open(&mut ui)?;
    let next = wait_media(&mut ui, first)?;
    assert_eq!(media_state(&ui), Some((75000, true)));
    key(&mut ui, "back")?;
    key(&mut ui, "back")?;
    wait_media(&mut ui, next)?;
    assert_eq!(media_state(&ui), Some((28750, false)));
    key(&mut ui, "back")?;
    expect(&mut ui, "id:video-card-0")?;
    key(&mut ui, "search")?;
    expect(&mut ui, "id:search-input")?;
    assert!(ui.screen().id("id:clear-searches").is_err());
    Ok(())
}

#[test]
fn phone_offers_only_the_latest_link_and_can_decline_without_playing() -> Result<(), String> {
    let (_root, mut ui) = guest_with_device(false, false, false, false, Some(390))?;
    ui.set_environment("Android 13", |env| env.os_version = (33, 0))?;
    ui.send_url_scheme("https://b23.tv/abc?tracking=discard");
    expect(&mut ui, "id:incoming-cancel")?;
    let glass = panel_alpha(&ui)?;
    assert!(glass < 128);
    assert!(ui.screen().id("id:incoming-listen").is_err());
    ui.press("id:incoming-collapse")?;
    expect(&mut ui, "id:incoming-capsule")?;
    assert!(ui.screen().id("id:incoming-accept").is_err());
    ui.press("id:incoming-capsule")?;
    expect(&mut ui, "id:incoming-cancel")?;
    ui.drag(
        "id:incoming-card",
        point(px(0.), px(-18.)),
        DragOptions::default(),
    )?;
    expect(&mut ui, "id:incoming-card")?;
    ui.drag(
        "id:incoming-card",
        point(px(0.), px(-48.)),
        DragOptions::default(),
    )?;
    expect(&mut ui, "id:incoming-capsule")?;
    ui.press("id:incoming-capsule")?;
    expect(&mut ui, "id:incoming-accept")?;
    ui.press("id:incoming-accept")?;
    ui.send_url_scheme("https://www.bilibili.com/video/BV1B7411m7LV?t=73&tag=discard");
    expect(&mut ui, "id:incoming-listen")?;
    assert!(
        ui.screen()
            .texts()
            .iter()
            .any(|text| text.contains("73 秒"))
    );
    assert!(
        !ui.screen()
            .texts()
            .iter()
            .any(|text| text.contains("discard"))
    );
    assert_eq!(media_id(ui.screen()), None);
    ui.back()?;
    ui.wait_until("closed", Duration::from_secs(3), |s| {
        s.id("id:incoming-card").is_err()
    })?;
    assert_eq!(media_id(ui.screen()), None);
    ui.set_environment("Android 12 with reduced motion", |env| {
        env.os_version = (31, 0);
        env.reduce_motion = true;
    })?;
    paste_preserves_search_and_respects_safe_insets(&mut ui, glass)
}

fn panel_alpha(ui: &Headless) -> Result<u8, String> {
    let style = ui
        .screen()
        .view_style("id:incoming-card")?
        .ok_or("missing card")?;
    assert_eq!(style.effective_opacity, 1.);
    Ok(style.background_color.unwrap_or_default().to_be_bytes()[3])
}

fn paste_preserves_search_and_respects_safe_insets(
    ui: &mut Headless,
    glass: u8,
) -> Result<(), String> {
    ui.set_viewport(Size {
        width: px(320.),
        height: px(640.),
    })?;
    ui.set_environment("phone", |env| env.safe_area.top = px(48.))?;
    expect(ui, "id:search-open")?;
    ui.press("id:search-open")?;
    expect(ui, "id:search-paste")?;
    ui.set_clipboard(Some("【分享】 https://b23.tv/abc?tag=discard".into()));
    ui.press("id:search-paste")?;
    expect(ui, "id:incoming-card")?;
    assert!(panel_alpha(ui)? > glass);
    let rect = ui
        .screen()
        .layout("id:incoming-card")?
        .ok_or("missing link card")?
        .bounds;
    assert!(rect.origin.y.0 >= 48. && rect.size.width.0 <= 296.);
    ui.set_viewport(Size {
        width: px(640.),
        height: px(320.),
    })?;
    let button = ui
        .screen()
        .layout("id:incoming-accept")?
        .ok_or("missing confirmation button")?
        .bounds;
    assert!(button.origin.y.0 + button.size.height.0 <= 320.);
    ui.press("id:incoming-close")?;
    ui.wait_until("closed", Duration::from_secs(3), |s| {
        s.id("id:incoming-card").is_err()
    })?;
    assert_eq!(ui.screen().input_text("id:search-input")?, Some(""));
    assert!(ui.screen().id("id:search-paste").is_ok());
    Ok(())
}
