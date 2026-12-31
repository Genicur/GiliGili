use super::*;
use app_core::streams::LiveQuality;
use media_core::playback::adaptive::Reference;
use ui_core::{
    playback::adaptive::{Alternative, Viewport},
    time::Instant,
};

impl LiveView {
    fn adaptive_viewport(&self, cx: &App) -> Option<Viewport> {
        let active = self.active()?;
        if self.audio_only
            || self.quality.is_some()
            || self.prefs.stream.live.code().is_some()
            || active.paused
            || active.status.phase != Phase::Playing
        {
            return None;
        }
        let compact =
            self.player_window.shows_placeholder() || self.surface == PlaybackSurface::Embedded;
        if !compact
            && (self.player_window.in_pip()
                || self.surface == PlaybackSurface::Hidden
                || self.streams.as_ref()?.quality == active.original_quality)
        {
            return None;
        }
        let frame = self.frame.read(cx);
        (frame.visible() && frame.current.is_some())
            .then(|| Viewport { size: frame.viewport(), compact })
    }

    pub(super) fn adapt_quality(&mut self, retry: u8, window: &Window, cx: &mut Context<Self>) {
        let viewport = self.adaptive_viewport(cx);
        let State::Active(active) = &mut self.state else {
            return;
        };
        let now = Instant::now();
        if active.status.phase == Phase::Buffering {
            active.adaptive.buffering(now);
            return;
        }
        if !active.adaptive.observe(viewport, now) {
            return;
        }
        let (Some(viewport), Some(streams)) = (viewport, &self.streams) else {
            return;
        };
        let target = if viewport.compact {
            LiveQuality::viewport_quality(
                &streams.qualities,
                viewport.size,
                active.original_quality,
                streams.quality,
            )
        } else {
            active.original_quality
        };
        if streams.quality == target {
            return;
        }

        let attempt = active.adaptive.retry_count();
        let room = self.canonical_room();
        let api = application(cx);
        let task = cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn_read(Priority::Playback, async move {
                    let account = api.playback_account()?;
                    api.streams()
                        .live_room_play(room, Some(target), false, account.cookie.as_ref())
                })
                .await;
            let Ok(room_info) = result else { return };
            let Some(stream) = room_info.stream else { return };
            if room_info.info.id != room || stream.quality != target {
                return;
            }
            let endpoints = stream.cdn_probes();
            let Ok(Some(candidate)) = update_in_owner_window(&view, cx, |view, window, cx| {
                if view.canonical_room() != room || view.adaptive_viewport(cx) != Some(viewport) {
                    return None;
                }
                let source = stream.into_media_for_retry(view.cdn.host(view.preferred_cdn(cx)), attempt);
                Alternative::open(
                    view.active()?.player.as_ref(),
                    media_core::source::Source::Online(source),
                    view.title(),
                    view.player_options(false, window),
                    viewport,
                    cx,
                )
            }) else {
                return;
            };
            let Some(ready) = candidate
                .prepare(cx, || {
                    view.read_with(cx, |view, cx| {
                        if view.adaptive_viewport(cx) != Some(viewport) {
                            return None;
                        }
                        Reference::read(&view.active()?.status, true, Instant::now())
                    })
                    .ok()
                    .flatten()
                })
                .await
            else {
                return;
            };
            let _ = update_in_owner_window(&view, cx, |view, window, cx| {
                if view.adaptive_viewport(cx) != Some(viewport) {
                    return;
                }
                ready.player.send(Command::SetVolume(view.player_volume().level));
                ready.player.send(Command::SetAudioDelay(view.prefs.audio_delay_ms));
                let (State::Active(active), Some(streams)) = (&mut view.state, &mut view.streams) else {
                    return;
                };
                active.media_track.replace_player(ready.player.as_ref());
                active.player = ready.player;
                active._updates =
                    Self::player_updates(ready.updates, active.media_track.id(), retry, window, cx);
                streams.quality = target;
                streams.endpoints = endpoints;
                streams.probe = CdnProbe::default();
                view.update_playback(ready.first, retry, window, cx);
                view.player_window.refresh(cx);
                cx.notify();
            });
        });
        if let State::Active(active) = &mut self.state {
            active.adaptive.start(task);
        }
    }
}
