//! Real NSH tree and guest catalog. Media time is provided by the test.
//! Do not dump native source props, signed addresses or the transcript.

use crate::common::*;
use nsh_testing::{DialogAnswer, Headless, Screen};
use serde_json::{Value, json};
use std::time::Duration;

fn selecting(screen: &Screen, enabled: bool) -> bool {
    screen
        .native_component("id:native-player")
        .ok()
        .flatten()
        .is_some_and(|v| v.props.get("subtitles") == Some(&Value::Bool(enabled)))
}

fn with_cues(screen: &Screen) -> bool {
    screen
        .native_component("id:native-player")
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str::<Value>(v.props.get("overlay")?.as_str()?).ok())
        .is_some_and(|timeline| {
            timeline["subtitles"]
                .as_array()
                .is_some_and(|s| !s.is_empty())
        })
}

fn press(ui: &mut Headless, id: &'static str) -> Result<(), &'static str> {
    expect(ui, id)?;
    ui.press(id).map_err(|_| id)
}

#[test]
#[ignore = "uses a guest upload with aligned Chinese and English subtitle tracks"]
fn bilingual_caption_menu_can_swap_and_remember_tracks() -> Result<(), String> {
    use nsh_core::prelude::{Size, px};
    let (_private, mut ui) = guest_live_with_device(false, false, false, true, Some(390))?;
    ui.set_viewport(Size {
        width: px(390.),
        height: px(844.),
    })?;
    ui.wait_for("id:nav-mine")?;
    let id = open_upload(&mut ui, "https://www.bilibili.com/video/BV1E5m9zJEGx")?;
    ui.native_event(
        "id:native-player",
        "status",
        json!({"id":id,"phase":"ready","foreground":true,"playing":false,"firstFrame":true,
            "positionMs":59000,"durationMs":6951000}),
    )?;
    if ui.screen().id("id:player-captions").is_ok() {
        ui.press("id:player-captions")?;
    } else {
        ui.press("id:player-more")?;
        ui.press("id:more-captions")?;
    }
    ui.wait_for_within("id:caption-mode-2", Duration::from_secs(15))?;
    for id in [
        "id:caption-import",
        "id:caption-export",
        "id:caption-settings",
    ] {
        ui.wait_for(id)?;
    }
    ui.press("id:caption-export")?;
    ui.press("text:英语")?;
    ui.wait_for("text:SubRip (.srt)")?;
    ui.back()?;
    ui.wait_for("text:英语")?;
    ui.back()?;
    ui.wait_for("id:caption-mode-2")?;
    ui.press("id:caption-mode-2")?;
    ui.wait_for_within("id:caption-swap", Duration::from_secs(15))?;
    let line = |screen: &Screen| -> Option<String> {
        let native = screen.native_component("id:native-player").ok()??;
        let overlay = serde_json::from_str::<Value>(native.props.get("overlay")?.as_str()?).ok()?;
        let cue = overlay["subtitles"].as_array()?.iter().find(|s| {
            s["startMs"].as_u64().is_some_and(|t| t <= 59000)
                && s["endMs"].as_u64().is_some_and(|t| t > 59000)
        })?;
        Some(cue["text"].as_str()?.to_owned())
    };
    ui.wait_until("two lines", Duration::from_secs(5), |s| {
        line(s).is_some_and(|v| v.lines().count() == 2)
    })?;
    let original = line(ui.screen()).ok_or("missing pair")?;
    let reversed = original.lines().rev().collect::<Vec<_>>().join("\n");
    ui.press("id:caption-swap")?;
    ui.wait_until("reversed overlay", Duration::from_secs(5), |s| {
        line(s).as_ref() == Some(&reversed)
    })?;
    ui.press("id:caption-remember")?;
    ui.wait_until("saved pair", Duration::from_secs(5), |_| {
        mobile_client::load_preferences().is_ok_and(|p| {
            p.subtitle_languages.is_some_and(|l| {
                l.primary.name == "英语" && l.secondary.is_some_and(|s| s.name == "中文")
            })
        })
    })?;
    ui.set_viewport(Size {
        width: px(844.),
        height: px(390.),
    })?;
    ui.wait_for("id:caption-swap")?;
    ui.press("id:caption-mode-1")?;
    ui.wait_until("single line", Duration::from_secs(5), |s| {
        line(s).is_some_and(|v| v.lines().count() == 1)
    })?;
    ui.press("id:caption-mode-0")?;
    ui.wait_until("off", Duration::from_secs(5), |s| selecting(s, false))?;
    Ok(())
}

#[test]
#[ignore = "uses a public tutorial with one automatic Chinese subtitle track"]
fn mute_policy_transcript_search_and_return() -> Result<(), &'static str> {
    let (_private, mut ui) = guest_live()?;
    expect(&mut ui, "id:rail-home")?;
    press(&mut ui, "id:rail-settings")?;
    open_setting(&mut ui, "id:settings-subtitles")?;
    expect(&mut ui, "text:默认字幕")?;
    for step in ["down", "down", "down", "ok"] {
        key(&mut ui, step)?;
    }
    expect(&mut ui, "text:已保存")?;
    key(&mut ui, "back")?;
    ui.answer_dialogs_myself();
    ui.send_url_scheme("https://www.bilibili.com/video/BV1vYsL6AEu2");
    ui.wait_until("preview", Duration::from_secs(4), |s| {
        !s.dialogs().is_empty()
    })
    .map_err(|_| "missing preview")?;
    ui.answer_dialog(DialogAnswer::Press("打开".into()))
        .map_err(|_| "accept")?;
    let id = wait_media(&mut ui, 0)?;
    ui.native_event(
        "id:native-player",
        "status",
        json!({"id":id,"phase":"ready","foreground":true,"playing":false,"firstFrame":true,
            "positionMs":40000,"durationMs":1228562}),
    )
    .map_err(|_| "first frame")?;
    assert!(selecting(ui.screen(), false));
    press(&mut ui, "label:静音")?;
    ui.wait_until("automatic captions", Duration::from_secs(16), |s| {
        selecting(s, true) && with_cues(s)
    })
    .map_err(|_| "AI track absent or not selected when muted")?;
    press(&mut ui, "label:取消静音")?;
    assert!(selecting(ui.screen(), false));
    press(&mut ui, "id:player-captions")?;
    expect(&mut ui, "text:字幕文本与搜索")?;
    for _ in 0..if ui.shows("双语") { 3 } else { 2 } {
        key(&mut ui, "down")?;
    }
    key(&mut ui, "ok")?;
    expect(&mut ui, "id:transcript")?;
    assert!(selecting(ui.screen(), false));
    let filter = "id:caption-filter";
    ui.type_text(filter, "G2").map_err(|_| "filter")?;
    ui.submit(filter).map_err(|_| "submit")?;
    ui.wait_until("matching rows", Duration::from_secs(4), |s| {
        s.texts().iter().any(|v| v.starts_with("匹配 ")) && s.id("id:caption-line >> nth=0").is_ok()
    })
    .map_err(|_| "expected filtered cue")?;
    key(&mut ui, "pageDown")?;
    key(&mut ui, "ok")?;
    press(&mut ui, "id:caption-follow")?;
    ui.type_text(filter, "NoMatchingCue007")
        .map_err(|_| "empty filter")?;
    ui.submit(filter).map_err(|_| "empty submit")?;
    expect(&mut ui, "text:没有匹配的字幕")?;
    key(&mut ui, "ok")?;
    ui.wait_until("unfiltered", Duration::from_secs(3), |s| {
        s.texts().iter().any(|v| v.ends_with("跟随播放"))
    })
    .map_err(|_| "follow")?;
    key(&mut ui, "back")?;
    assert_eq!(stage_size(&ui)?.width.0, 960.);
    assert!(ui.screen().id("id:transcript").is_err());
    assert_eq!(media_id(ui.screen()), Some(id));
    key(&mut ui, "back")?;
    key(&mut ui, "back")?;
    key(&mut ui, "search")?;
    expect(&mut ui, "id:search-input")?;
    assert!(ui.screen().id("id:clear-searches").is_err());
    Ok(())
}
