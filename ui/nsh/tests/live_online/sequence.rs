//! Use a real guest queue. Native end events are injected, media source
//! properties and player commands are produced by the normal UI.
use crate::common::*;
use nsh_core::{
    Command,
    platform::{Network, NetworkKind},
};
use nsh_testing::Headless;
use serde_json::json;

fn report(ui: &mut Headless, id: i64, phase: &str) -> Result<(), &'static str> {
    report_at(ui, id, phase, if phase == "ended" { 20000 } else { 6500 })
}

fn report_at(ui: &mut Headless, id: i64, phase: &str, position: u64) -> Result<(), &'static str> {
    ui.native_event(
        "id:native-player",
        "status",
        json!({
            "id":id,"phase":phase,"foreground":true,"playing":phase=="ready",
            "firstFrame":true,"bufferedMs":20000,"durationMs":20000,"positionMs":position
        }),
    )
    .map_err(|_| "player status")
}

fn controls(ui: &Headless) -> Option<(bool, bool)> {
    let props = ui
        .screen()
        .native_component("id:native-player")
        .ok()??
        .props;
    let source = props.get("source")?;
    Some((
        source["hasPrevious"].as_bool()?,
        source["hasNext"].as_bool()?,
    ))
}

fn plays(ui: &Headless) -> usize {
    ui.screen()
        .commands()
        .iter()
        .filter(|(_, cmd)| matches!(cmd, Command::Native {name,..} if name.as_ref()=="play"))
        .count()
}

fn repeat(ui: &mut Headless) -> Result<(), &'static str> {
    ui.send_host_event("giligili.shortcut", json!("shift-l"))
        .map_err(|_| "repeat")
}

fn start_queue(ui: &mut Headless) -> Result<i64, &'static str> {
    expect(ui, "id:card-more >> nth=0")?;
    ui.press("id:card-more >> nth=0").map_err(|_| "more")?;
    ui.press("text:播放列表").map_err(|_| "queue")?;
    ui.press("text:从这里连播").map_err(|_| "start")?;
    wait_media(ui, 0)
}

#[test]
#[ignore = "loads guest recommendations and stream catalogs"]
fn buffered_queue_advances_only_once_after_the_current_video_ends() -> Result<(), &'static str> {
    check_buffered_queue(Network::new(NetworkKind::Wifi), 6500)?;
    check_buffered_queue(Network::new(NetworkKind::Cellular).expensive(true), 15000)
}

fn check_buffered_queue(network: Network, position: u64) -> Result<(), &'static str> {
    let (_dir, mut ui) = guest_live()?;
    let first = start_queue(&mut ui)?;
    ui.set_environment("network", |e| e.network = network)
        .map_err(|_| "network")?;
    ui.clear_commands();
    report_at(&mut ui, first, "ready", position)?;
    ui.wait(std::time::Duration::from_secs(1))
        .map_err(|_| "playback")?;
    report_at(&mut ui, first, "ready", position + 1000)?;
    assert_eq!(media_id(ui.screen()), Some(first));
    assert_eq!(plays(&ui), 0);
    report(&mut ui, first, "ended")?;
    let next = wait_media(&mut ui, first)?;
    report(&mut ui, first, "ended")?;
    assert_eq!(media_id(ui.screen()), Some(next));
    Ok(())
}

#[test]
#[ignore = "loads guest recommendations and stream catalogs"]
fn repeat_temporarily_overrides_stop_and_reversing_keeps_the_current_session()
-> Result<(), &'static str> {
    let (_dir, mut ui) = guest_live()?;
    let first = start_queue(&mut ui)?;
    report(&mut ui, first, "ready")?;
    assert_eq!(controls(&ui), Some((false, true)));

    key(&mut ui, "down")?;
    key(&mut ui, "up")?;
    expect(&mut ui, "text:本次播放 · 播完后")?;
    key(&mut ui, "down")?;
    key(&mut ui, "ok")?;
    ui.clear_commands();
    report(&mut ui, first, "ended")?;
    assert_eq!(media_id(ui.screen()), Some(first));
    assert_eq!(plays(&ui), 0);
    repeat(&mut ui)?;
    report(&mut ui, first, "ready")?;
    report(&mut ui, first, "ended")?;
    report(&mut ui, first, "ended")?;
    assert_eq!(plays(&ui), 1);
    repeat(&mut ui)?;
    report(&mut ui, first, "ready")?;
    report(&mut ui, first, "ended")?;
    assert_eq!(media_id(ui.screen()), Some(first));
    assert_eq!(plays(&ui), 1);

    report(&mut ui, first, "ready")?;
    key(&mut ui, "back")?;
    expect(&mut ui, "id:queue-options")?;
    let selected_row = |s: &nsh_testing::Screen| -> Option<(usize, String)> {
        let position = s.texts().iter().find_map(|t| {
            let (_, text) = t.split_once("   ")?;
            let (part, _) = text.split_once(" / ")?;
            part.parse::<usize>().ok()
        })?;
        let id = format!("label:/^第 {position} 条 /");
        if !s.accessibility_state(&id).ok()?.selected {
            return None;
        }
        let title = s.accessibility(Some(&id)).ok()??.label?;
        Some((position, title.split_once("  ")?.1.to_owned()))
    };
    let (row, original) = selected_row(ui.screen()).ok_or("initial episode")?;
    assert_eq!(row, 1);
    ui.press("id:queue-options").map_err(|_| "options")?;
    key(&mut ui, "pageDown")?;
    key(&mut ui, "ok")?;
    expect(&mut ui, "text:播放顺序")?;
    key(&mut ui, "back")?;
    expect(&mut ui, "text:本次播放 · 播完后")?;
    key(&mut ui, "ok")?;
    key(&mut ui, "down")?;
    key(&mut ui, "ok")?;
    assert_eq!(media_id(ui.screen()), Some(first));
    assert_eq!(controls(&ui), Some((true, false)));
    expect(&mut ui, "id:queue-prev")?;
    ui.wait_until(
        "original video displayed last",
        std::time::Duration::from_secs(3),
        |s| selected_row(s).is_some_and(|(row, title)| row > 1 && title == original),
    )
    .map_err(|_| "reversed queue lost current video")?;
    assert!(ui.screen().id("id:queue-next").is_err());

    ui.press("id:queue-options").map_err(|_| "reopen")?;
    for key_name in ["down", "down", "down", "ok"] {
        key(&mut ui, key_name)?;
    }
    ui.send_host_event("giligili.shortcut", json!("f"))
        .map_err(|_| "full")?;
    ui.send_host_event("giligili.shortcut", json!("l"))
        .map_err(|_| "lock queue")?;
    expect(&mut ui, "id:locked-stage")?;
    report(&mut ui, first, "ended")?;
    let last = wait_media(&mut ui, first)?;
    expect(&mut ui, "id:locked-stage")?;
    assert!(ui.screen().id("id:player-stage").is_err());
    key(&mut ui, "back")?;
    expect(&mut ui, "id:tv-fullscreen-top-bar")?;
    assert!(ui.screen().id("id:locked-stage").is_err());
    assert_eq!(controls(&ui), Some((false, true)));
    report(&mut ui, first, "ended")?;
    assert_eq!(media_id(ui.screen()), Some(last));
    Ok(())
}
