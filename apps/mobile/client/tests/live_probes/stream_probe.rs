//! Inspect public stream metadata without retaining video, URL or account data.

use crate::common::{guest, public};
use app_core::streams::Codec;
use mobile_client::{catalog, playback::Playback};

#[test]
#[ignore = "compares guest HD preload and playback metadata for a public upload"]
fn cellular_next_preloads_the_selected_hd_tracks() -> Result<(), &'static str> {
    use app_core::streams::{VideoQuality, VideoQualityPreference};
    use mobile_client::{NetworkKind, NetworkState, playlist::Finish, preferences::Preferences};
    let (_private, app) = guest()?;
    let network = NetworkState::new(NetworkKind::Cellular, true);
    let link = catalog::direct("BV1et411b73Z").ok_or("link")?;
    let detail = public(catalog::detail(&app, link, true))?;
    for quality in [VideoQuality::P720, VideoQuality::P1080] {
        let prefs = Preferences {
            autoplay: true,
            cellular_quality: VideoQualityPreference::Fixed(quality),
            ..Preferences::default()
        };
        let next = Finish::Local(catalog::Destination::Part(std::num::NonZeroU32::MIN));
        let prepared = public(detail.prepare_next(&app, next, None))?.ok_or("catalog")?;
        let codecs = &[Codec::Avc];
        let options = prefs
            .cellular_next_options(codecs, network)
            .ok_or("options")?;
        let plan = prepared.preload(&app, options, None).ok_or("preload")?;
        let wire = serde_json::to_value(plan).map_err(|_| "wire")?;
        assert!(wire.get("startup").is_none());
        assert_eq!(wire["positionMs"], 0);
        let catalog::PreparedNext::Streams(streams) = prepared else {
            return Err("expected part");
        };
        detail.install_streams(streams);
        let mut playback = public(Playback::open(
            &app,
            &detail,
            std::num::NonZeroU32::MIN,
            prefs.streams_for(codecs, network),
            None,
        ))?;
        assert_eq!(playback.current_video_quality(), Some(quality.code()));
        let source = public(playback.source(std::time::Duration::ZERO))?;
        assert!(wire["video"].as_str() == source.video.first().map(String::as_str));
        assert!(wire["audio"].as_str() == source.audio.first().map(String::as_str));
        assert!(wire["referer"].as_str() == Some(source.referer.as_str()));
    }
    Ok(())
}

#[test]
#[ignore = "guest metadata for a public BV id supplied in GILIGILI_PROBE_VIDEO"]
fn stream_shape() -> Result<(), &'static str> {
    let id = std::env::var("GILIGILI_PROBE_VIDEO").map_err(|_| "set GILIGILI_PROBE_VIDEO")?;
    app_core::links::Bvid::parse(&id).ok_or("public BV id")?;
    let (_private, app) = guest()?;
    let link = catalog::direct(&id).ok_or("link")?;
    let detail = public(catalog::detail(&app, link, false))?;
    let (part, start) = public(detail.start())?;
    let mut media = public(Playback::open(
        &app,
        &detail,
        part,
        mobile_client::preferences::Preferences::default().streams(&[Codec::Avc]),
        None,
    ))?;
    let source = public(media.source(start))?;
    if source.access.is_limited() {
        assert!(!media.can_listen());
        assert!(media.download_quality().is_none());
    }
    eprintln!(
        "parts={} selected={} expected_s={:?} total_s={} interactive={} access={:?} qualities={} audio_tracks={} routes={}/{} standalone={}",
        detail.video.parts.len(),
        part,
        media.clip().expected(&detail).map(|d| d.as_secs()),
        detail
            .video
            .parts
            .iter()
            .filter_map(|p| p.duration)
            .map(|d| d.as_secs())
            .sum::<u64>(),
        detail.video.interactive,
        source.access,
        media.qualities().len(),
        media.audio_tracks().len(),
        source.video.len(),
        source.audio.len(),
        media.can_listen()
    );
    Ok(())
}
