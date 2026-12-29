//! Real public stream choices and layout, simulated platform reports.
use crate::common::*;
use nsh_core::{
    Command,
    prelude::{Size, px},
};
use nsh_testing::{Headless, Screen};
use serde_json::json;
use std::time::Duration;

fn separated(s: &Screen) -> Option<bool> {
    let background = s.layout("id:background-audio").ok()??;
    let cover = s.layout("id:audio-cover").ok()??;
    let progress = s.layout("id:player-progress").ok()??;
    Some(
        !background.clipped
            && !cover.clipped
            && !cover.hidden
            && background.bounds.origin.y.0 + background.bounds.size.height.0
                <= cover.bounds.origin.y.0
            && cover.bounds.origin.y.0 + cover.bounds.size.height.0 <= progress.bounds.origin.y.0,
    )
}

fn issued(ui: &Headless, id: i64) -> bool {
    ui.screen().commands().iter().any(|(_, c)| matches!(c,
        Command::Native {name, args} if name.as_ref()=="backgroundAudio" && args.as_i64() == Some(id)))
}

#[test]
#[ignore = "uses an ordinary guest video with an independent audio track"]
fn shared_link_background_audio_waits_for_the_first_playing_track() -> Result<(), String> {
    let (_private, mut ui) = guest_live_with_device(false, false, false, false, Some(390))?;
    ui.send_url_scheme("https://www.bilibili.com/video/BV1vYsL6AEu2?t=42");
    expect(&mut ui, "id:incoming-listen")?;
    ui.press("id:incoming-listen")?;
    expect(&mut ui, "id:audio-strip-resume")?;
    expect(&mut ui, "id:audio-strip-toggle")?;
    ui.press("id:audio-strip-resume")?;
    let id = wait_media(&mut ui, 0)?;
    expect(&mut ui, "id:background-audio")?;
    let player = ui
        .screen()
        .native_component("id:native-player")?
        .ok_or("player")?;
    let source = player.props.get("source").ok_or("audio source")?;
    assert!(source["audioOnly"] == true && source["positionMs"] == 42000);
    if source["title"] == "GiliGili" {
        assert!(source.get("artist").is_none() && source.get("shareUrl").is_none());
    } else {
        assert!(source["artist"].as_str().is_some_and(|v| !v.is_empty()));
        let url = source["shareUrl"].as_str().ok_or("public address")?;
        assert!(url.starts_with("https://www.bilibili.com/video/") && !url.contains("t=42"));
    }
    assert!(!issued(&ui, id));
    let mut playing = json!({"id": id, "foreground": true, "phase": "ready", "playing": true,
        "audioReady": true, "positionMs": 42000, "durationMs": 1200000});
    ui.native_event("id:native-player", "status", playing.clone())?;
    ui.settle();
    assert!(issued(&ui, id));
    ui.clear_commands();
    playing["positionMs"] = json!(43000);
    ui.native_event("id:native-player", "status", playing)?;
    ui.settle();
    assert!(!issued(&ui, id));
    Ok(())
}

#[test]
#[ignore = "uses an ordinary guest video with an independent audio track"]
fn only_the_current_playing_audio_page_can_request_a_background_session() -> Result<(), &'static str>
{
    let (_private, mut ui) = guest_live_platform(false, true, true)?;
    expect(&mut ui, "id:video-card-0")?;
    ui.answer_dialogs_myself();
    accept_incoming(&mut ui, "https://www.bilibili.com/video/BV1vYsL6AEu2?t=42")?;
    let first = wait_media(&mut ui, 0)?;
    assert!(ui.screen().id("id:background-audio").is_err());
    ui.send_host_event("giligili.shortcut", json!("a"))
        .map_err(|_| "audio")?;
    let id = wait_media(&mut ui, first)?;
    expect(&mut ui, "id:background-audio")?;
    ui.clear_commands();
    ui.press("id:background-audio")
        .map_err(|_| "start before ready")?;
    assert!(!issued(&ui, id));
    let report = |ui: &mut Headless, session: i64, active: bool| {
        ui.native_event(
            "id:native-player",
            "status",
            json!({
                "id":session,"phase":"ready","positionMs":42000,"durationMs":1200000,
                "foreground":true,"playing":true,"audioReady":true,"backgroundAudio":active
            }),
        )
        .map_err(|_| "status")
    };
    report(&mut ui, id, false)?;
    ui.press("id:background-audio").map_err(|_| "request")?;
    assert!(issued(&ui, id));
    let selected = |ui: &Headless| {
        ui.screen()
            .accessibility_state("id:background-audio")
            .is_ok_and(|s| s.selected)
    };
    report(&mut ui, first, true)?;
    assert!(!selected(&ui));
    report(&mut ui, id, true)?;
    assert!(selected(&ui));
    for (w, h) in [(432., 920.), (634., 800.), (1280., 800.), (960., 450.)] {
        ui.set_viewport(Size {
            width: px(w),
            height: px(h),
        })
        .map_err(|_| "viewport")?;
        ui.wait_until("cover and controls", Duration::from_secs(2), |s| {
            separated(s) == Some(true)
        })
        .map_err(|_| {
            eprintln!("layout {w}x{h}");
            "audio layout"
        })?;
        assert!(selected(&ui));
    }
    ui.send_host_event("giligili.shortcut", json!("a"))
        .map_err(|_| "video")?;
    wait_media(&mut ui, id)?;
    assert!(ui.screen().id("id:background-audio").is_err());
    key(&mut ui, "back")?;
    Ok(())
}
