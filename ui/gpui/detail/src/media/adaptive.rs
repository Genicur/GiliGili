use super::*;
use crate::Progress;
use media_core::playback::{Start, adaptive::Reference};
use ui_core::playback::{
    adaptive::{Alternative, Viewport},
    update_in_owner_window,
};

impl DetailView {
    pub(super) fn displayed_selection(&self, streams: &SelectedStreams) -> Selection {
        let video = self
            .playback
            .active()
            .and_then(|active| active.adapted_video)
            .unwrap_or(streams.selection.video);
        Selection { video, ..streams.selection }
    }

    fn adaptive_viewport(&self, cx: &gpui_kit::App) -> Option<Viewport> {
        let active = self.playback.active()?;
        if self.media.audio_only
            || !active.media_track.is_online()
            || !self.media.streams.as_ref()?.automatic
            || active.status.phase != Phase::Playing
            || !matches!(active.progress, Progress::Following)
            || self.previewing_segment()
        {
            return None;
        }
        let compact =
            self.player_window.shows_placeholder() || self.surface == PlaybackSurface::Embedded;
        if !compact
            && (self.player_window.in_pip()
                || self.surface == PlaybackSurface::Hidden
                || active.adapted_video.is_none())
        {
            return None;
        }
        let frame = self.frame.read(cx);
        (frame.visible() && frame.current.is_some())
            .then(|| Viewport { size: frame.viewport(), compact })
    }

    pub(crate) fn adapt_quality(&mut self, window: &Window, cx: &mut Context<Self>) {
        let viewport = self.adaptive_viewport(cx);
        let Some(active) = self.playback.active_mut() else {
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
        let (Some(viewport), Some(streams), Load::Ready(video)) =
            (viewport, &self.media.streams, &self.detail)
        else {
            return;
        };
        let original = &streams.catalog.video[streams.selection.video];
        let current = &streams.catalog.video[active.adapted_video.unwrap_or(streams.selection.video)];
        let target = if viewport.compact {
            streams
                .catalog
                .viewport_quality(viewport.size, original.quality, current.quality)
        } else {
            original.quality
        };
        if current.quality == target {
            return;
        }
        let Some(index) =
            streams
                .catalog
                .video_for_quality(target, original.codec, &streams.profile.codecs)
        else {
            return;
        };
        let position = active.status.position + 0.5 * active.status.speed;
        if active.status.duration > 0. && position + 2. >= active.status.duration {
            return;
        }
        let Ok(start) = Duration::try_from_secs_f64(position) else {
            return;
        };
        let selection = Selection { video: index, ..streams.selection };
        let source = self.api.vod_media(
            &streams.catalog,
            selection,
            self.media.cdn_host(&self.media_prefs),
            false,
        );
        let revision = self.seek_revision;
        let options = self.player_options(Start { position: Some(start), paused: false }, window, cx);
        let Some(active) = self.playback.active_mut() else {
            return;
        };
        let Some(candidate) = Alternative::open(
            active.player.as_ref(),
            Source::Online(source),
            video.detail.title.clone(),
            options,
            viewport,
            cx,
        ) else {
            return;
        };
        self.subtitles.restore(candidate.player.as_ref());
        active.adaptive.start(cx.spawn_in(window, async move |view, cx| {
            let Some(mut ready) = candidate
                .prepare(cx, || {
                    view.read_with(cx, |view, cx| {
                        if view.seek_revision != revision || view.adaptive_viewport(cx) != Some(viewport)
                        {
                            return None;
                        }
                        Reference::read(&view.playback.active()?.status, false, Instant::now())
                    })
                    .ok()
                    .flatten()
                })
                .await
            else {
                return;
            };
            let _ = update_in_owner_window(&view, cx, |view, window, cx| {
                if view.seek_revision != revision || view.adaptive_viewport(cx) != Some(viewport) {
                    return;
                }
                let Some(streams) = &view.media.streams else {
                    return;
                };
                ready.player.send(Command::SetVolume(view.player_volume().level));
                ready
                    .player
                    .send(Command::SetAudioDelay(view.media_prefs.audio_delay_ms));
                ready.player.send(Command::SetSegmentMute(view.segment_muted()));
                view.subtitles.restore(ready.player.as_ref());
                let Some(active) = view.playback.active_mut() else {
                    return;
                };
                let seek_revision = active.status.seek_revision;
                if let Some(status) = &mut ready.first.status {
                    status.seek_revision = seek_revision;
                }
                active.media_track.replace_player(ready.player.as_ref());
                active.player = ready.player;
                active._updates = Self::player_updates(
                    ready.updates,
                    active.media_track.id(),
                    seek_revision,
                    window,
                    cx,
                );
                active.adapted_video = (index != streams.selection.video).then_some(index);
                view.media.cdn_probe = CdnProbe::default();
                view.receive(ready.first, Some(window), cx);
                view.player_window.refresh(cx);
                cx.notify();
            });
        }));
    }
}
