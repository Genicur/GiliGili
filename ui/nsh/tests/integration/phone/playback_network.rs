use crate::common::*;
use media_core::playback::Buffer;
use nsh_core::{
    Checked, TextAlign,
    prelude::{Size, px},
};
use std::time::Duration;

#[test]
fn phone_playback_loudness_buffers_reset_search_and_rotation() -> Result<(), String> {
    let (_root, mut ui) = guest_with_device(false, false, true, true, Some(390))?;
    ui.set_viewport(Size {
        width: px(390.),
        height: px(844.),
    })?;
    expect(&mut ui, "id:nav-mine")?;
    ui.press("id:nav-mine")?;
    ui.press("id:mine-settings")?;
    expect(&mut ui, "id:settings-autoplay")?;

    ui.press("id:settings-player")?;
    ui.wait_for("id:player-settings")?;
    let defaults = mobile_client::load_preferences().map_err(|_| "load defaults")?;
    assert!(defaults.volume_balance);
    assert_eq!(defaults.vod_buffer, Buffer::VOD);
    assert_eq!(defaults.live_buffer, Buffer::LIVE);
    assert!(!defaults.has_custom_buffers());

    let volume = "id:settings-volume-balance";
    let vod_size = "id:settings-vod-buffer-size";
    let vod_duration = "id:settings-vod-buffer-duration";
    let live_size = "id:settings-live-buffer-size";
    let live_duration = "id:settings-live-buffer-duration";
    let reset = "id:settings-reset-buffers";

    let nodes = ui.screen().layout_nodes();
    for id in [
        "id:settings-audio-delay",
        vod_size,
        vod_duration,
        live_size,
        live_duration,
    ] {
        let value = ui.screen().id(&format!("{id}-value"))?;
        let label = nodes
            .iter()
            .find(|node| node.parent == value)
            .and_then(|node| node.text.as_ref())
            .ok_or_else(|| format!("missing value for {id}"))?;
        assert_eq!(label.text.align, TextAlign::Center, "{id}");
    }

    assert_eq!(
        ui.screen().accessibility_state(volume)?.checked,
        Some(Checked::True)
    );
    assert!(ui.screen().id("id:settings-volume-balance-help").is_ok());
    assert!(ui.screen().id("id:settings-pause-disconnect").is_err());
    ui.press(volume)?;
    wait_checked(&mut ui, volume, Checked::False)?;
    assert!(
        !mobile_client::load_preferences()
            .map_err(|_| "load volume")?
            .volume_balance
    );

    assert!(ui.shows("编码与解码") && ui.shows("网络缓冲"));
    for id in [
        "id:settings-vod-buffer-size-help",
        "id:settings-vod-buffer-duration-help",
        "id:settings-live-buffer-size-help",
        "id:settings-live-buffer-duration-help",
    ] {
        assert!(ui.screen().id(id).is_ok(), "missing {id}");
    }
    assert!(ui.screen().id(reset).is_err());

    ui.press(vod_size)?;
    ui.wait_for("id:settings-picker")?;
    let portrait_picker = ui
        .screen()
        .layout("id:settings-picker")?
        .ok_or("portrait picker")?;
    assert!(!portrait_picker.hidden && !portrait_picker.clipped);

    ui.set_viewport(Size {
        width: px(844.),
        height: px(390.),
    })?;
    let landscape_picker = ui
        .screen()
        .layout("id:settings-picker")?
        .ok_or("landscape picker")?;
    assert!(!landscape_picker.hidden && !landscape_picker.clipped);

    ui.press("id:setting-choice >> nth=2")?;
    ui.wait_for(reset)?;

    for (id, option) in [
        (vod_duration, "id:setting-choice >> nth=7"),
        (live_size, "id:setting-choice >> nth=1"),
        (live_duration, "id:setting-choice >> nth=3"),
    ] {
        ui.press(id)?;
        ui.wait_for("id:settings-picker")?;
        ui.press(option)?;
        ui.wait_for_gone("id:settings-picker", Duration::from_secs(4))?;
    }

    let custom = mobile_client::load_preferences().map_err(|_| "load custom buffers")?;
    assert!(!custom.volume_balance);
    assert_eq!(
        custom.vod_buffer,
        Buffer {
            mib: 32,
            seconds: 30
        }
    );
    assert_eq!(
        custom.live_buffer,
        Buffer {
            mib: 16,
            seconds: 10
        }
    );
    assert!(custom.has_custom_buffers());

    ui.press("id:settings-search")?;
    ui.type_text("id:settings-query", "响度")?;
    ui.wait_for("id:settings-results >> text:自动平衡视频音量")?;
    ui.clear("id:settings-query")?;
    ui.type_text("id:settings-query", "缓冲")?;
    for hit in [
        "id:settings-results >> text:点播缓冲大小",
        "id:settings-results >> text:点播缓冲时长",
        "id:settings-results >> text:直播缓冲大小",
        "id:settings-results >> text:直播缓冲时长",
        "id:settings-results >> text:恢复默认缓冲设置",
    ] {
        ui.wait_for(hit)?;
    }
    ui.clear("id:settings-query")?;
    ui.type_text("id:settings-query", "恢复默认 缓冲")?;
    ui.wait_for("id:settings-results >> text:恢复默认缓冲设置")?;
    ui.press("id:settings-results >> text:恢复默认缓冲设置")?;
    ui.wait_for(reset)?;

    ui.press(reset)?;
    ui.wait_until("reset buffers row hidden", Duration::from_secs(4), |s| {
        s.id(reset).is_err()
    })?;
    let restored = mobile_client::load_preferences().map_err(|_| "load restored buffers")?;
    assert_eq!(restored.vod_buffer, Buffer::VOD);
    assert_eq!(restored.live_buffer, Buffer::LIVE);
    assert!(!restored.has_custom_buffers());
    assert!(!restored.volume_balance);

    ui.press("id:settings-search")?;
    ui.type_text("id:settings-query", "恢复默认 缓冲")?;
    ui.wait_for("text:没有匹配的设置")?;
    assert!(
        ui.screen()
            .id("id:settings-results >> text:恢复默认缓冲设置")
            .is_err()
    );
    ui.back()?;

    for (width, height) in [(320., 640.), (844., 390.), (390., 844.)] {
        ui.set_viewport(Size {
            width: px(width),
            height: px(height),
        })?;
        assert!(ui.screen().id(vod_size).is_ok());
        assert!(ui.screen().id(reset).is_err());
    }

    ui.back()?;
    ui.wait_for("id:settings-player")?;
    assert!(ui.screen().id(vod_size).is_err());
    ui.back()?;
    assert!(ui.screen().id("id:settings").is_err());
    ui.press("id:mine-settings")?;
    ui.press("id:settings-player")?;
    expect(&mut ui, volume)?;
    assert_eq!(
        ui.screen().accessibility_state(volume)?.checked,
        Some(Checked::False)
    );
    assert!(ui.screen().id(reset).is_err());
    Ok(())
}
