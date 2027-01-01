use std::{pin::pin, time::Duration};

use futures_util::future::{Either, select};
use gpui_kit::{App, AsyncWindowContext, Task};
use media_core::{
    playback::{
        Phase,
        adaptive::{Alignment, Picture, PictureSync, Reference},
    },
    source::Source,
};
use media_output::{Command, Options, Player, Update, Updates};

use crate::{
    services::{application, playback_backend},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub size: [u32; 2],
    pub compact: bool,
}

#[derive(Default)]
pub struct Adaptive {
    observed: Option<(Viewport, Instant)>,
    attempts: u8,
    retry_at: Option<Instant>,
    recovering_until: Option<Instant>,
    task: Option<Task<()>>,
}

impl Adaptive {
    pub fn buffering(&mut self, now: Instant) {
        if self.observed.is_some() || self.recovering_until.is_some() {
            *self = Self {
                recovering_until: Some(now + Duration::from_secs(4)),
                ..Self::default()
            };
        }
    }

    pub fn observe(&mut self, viewport: Option<Viewport>, now: Instant) -> bool {
        if self.recovering_until.is_some_and(|deadline| now < deadline) {
            return false;
        }
        let Some(viewport) = viewport.filter(|view| !view.size.contains(&0)) else {
            *self = Self::default();
            return false;
        };
        let since = match self.observed {
            Some((previous, since)) if previous == viewport => since,
            _ => {
                *self = Self {
                    observed: Some((viewport, now)),
                    ..Default::default()
                };
                return false;
            }
        };
        if self.attempts == 0 {
            let settle = if viewport.compact { 800 } else { 200 };
            if now.saturating_duration_since(since) < Duration::from_millis(settle) {
                return false;
            }
        } else {
            if viewport.compact && self.attempts >= 2 {
                return false;
            }
            if self.task.as_ref().is_some_and(Task::is_ready) {
                self.task = None;
                self.schedule_retry(now);
            }
            if self.retry_at.is_none_or(|deadline| now < deadline) {
                return false;
            }
            self.retry_at = None;
        }
        self.attempts = self.attempts.saturating_add(1);
        true
    }

    fn schedule_retry(&mut self, now: Instant) {
        let delay = match self.attempts {
            1 if self.observed.is_some_and(|(view, _)| view.compact) => 2_000,
            1 => 500,
            2 => 2_000,
            3 => 5_000,
            4 => 15_000,
            _ => 30_000,
        };
        self.retry_at = Some(now + Duration::from_millis(delay));
    }

    pub fn retry_count(&self) -> u8 {
        self.attempts.saturating_sub(1)
    }

    pub fn start(&mut self, task: Task<()>) {
        self.task = Some(task);
    }
}

struct LivePictures {
    original: async_channel::Receiver<Picture>,
    replacement: async_channel::Receiver<Picture>,
    sync: PictureSync,
}

impl LivePictures {
    fn offset(&mut self) -> Option<f64> {
        while let Ok(picture) = self.original.try_recv() {
            self.sync.push(picture, false);
        }
        while let Ok(picture) = self.replacement.try_recv() {
            self.sync.push(picture, true);
        }
        self.sync.offset()
    }
}

pub struct Alternative {
    pictures: Option<LivePictures>,
    pub player: Box<dyn Player>,
    pub updates: Updates,
}

pub struct Handoff {
    pub player: Box<dyn Player>,
    pub updates: Updates,
    pub first: Update,
}

impl Alternative {
    pub fn open(
        current: &dyn Player,
        source: Source,
        title: String,
        options: Options,
        viewport: Viewport,
        cx: &App,
    ) -> Option<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        let live = matches!(options.mode, media_core::playback::Mode::Live { audio_only: false });
        let (player, updates) = playback_backend(cx)
            .start_alternative(
                &current.output_gate(),
                source,
                title,
                options,
                application(cx).catalog().user_agent(),
            )
            .ok()?;
        player.resize(viewport.size[0] as f32, viewport.size[1] as f32, 1.);
        #[cfg(not(target_arch = "wasm32"))]
        let pictures = live.then(|| LivePictures {
            original: current.output_gate().subscribe_pictures(),
            replacement: player.output_gate().subscribe_pictures(),
            sync: PictureSync::default(),
        });
        #[cfg(target_arch = "wasm32")]
        let pictures = None;
        Some(Self { player, updates, pictures })
    }

    pub async fn prepare(
        mut self,
        cx: &AsyncWindowContext,
        current: impl Fn() -> Option<Reference>,
    ) -> Option<Handoff> {
        let live = self.pictures.is_some();
        let limit = if live { 12 } else { 8 };
        let calibration = std::cell::Cell::new(Duration::ZERO);
        let timeout = async {
            cx.background_executor().timer(Duration::from_secs(limit)).await;
            let extension = calibration.get();
            if !extension.is_zero() {
                cx.background_executor().timer(extension).await;
            }
        };
        let prepare = async {
            let mut status = None;
            let mut frames = 0;
            let mut picture_offset = None;
            let mut matching_since: Option<Instant> = None;
            let mut depleted_since = None;
            while let Some(update) = self.updates.next().await {
                if let Some(next) = update.status {
                    if matches!(next.phase, Phase::Ended | Phase::Failed(_)) {
                        return None;
                    }
                    if live
                        && next.stats.buffer_seconds.is_some_and(|buffer| {
                            buffer < media_core::playback::adaptive::MIN_BUFFER_SECONDS
                        })
                    {
                        if depleted_since.get_or_insert_with(Instant::now).elapsed()
                            >= Duration::from_secs(2)
                        {
                            return None;
                        }
                    } else {
                        depleted_since = None;
                    }
                    if next.phase != Phase::Playing {
                        frames = 0;
                    }
                    status = Some(next);
                }
                let Some(frame) = update.frame else { continue };
                frames += 1;
                let Some(candidate) = status.as_ref() else {
                    continue;
                };
                if frames < 2 {
                    continue;
                }
                let reference = current()?;
                if let Some(pictures) = self.pictures.as_mut() {
                    if !reference.needs_pictures(candidate) {
                        self.pictures = None;
                    } else if let Some(offset) = pictures.offset() {
                        if let Some(since) = matching_since {
                            calibration.set(since.elapsed().min(Duration::from_secs(6)));
                        }
                        picture_offset = Some(offset);
                        self.pictures = None;
                    } else {
                        let since = matching_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_secs(1)
                            && candidate.speed > 0.9
                            && candidate.stats.buffer_seconds.is_some_and(|buffer| buffer < 1.)
                        {
                            self.player.send(Command::SetSpeed(0.4));
                            status = None;
                        }
                        continue;
                    }
                }
                match reference.align_with(candidate, Instant::now(), picture_offset) {
                    Alignment::Reject => return None,
                    Alignment::Hold(duration) => {
                        self.player.send(Command::SetPaused(true));
                        cx.background_executor().timer(duration).await;
                        current()?;
                        self.player.send(Command::SetPaused(false));
                        depleted_since = None;
                        frames = 0;
                        status = None;
                    }
                    Alignment::Wait => {}
                    Alignment::Adjust(speed) => {
                        self.player.send(Command::SetSpeed(speed));
                        status = None;
                    }
                    Alignment::Ready => {
                        return Some(Handoff {
                            player: self.player,
                            updates: self.updates,
                            first: Update { status, frame: Some(frame) },
                        });
                    }
                }
            }
            None
        };
        match select(pin!(prepare), pin!(timeout)).await {
            Either::Left((result, _)) => result,
            Either::Right(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_buffering_suspends_preloading_until_playback_stabilizes() {
        let now = Instant::now();
        let mut state = Adaptive::default();
        let viewport = Some(Viewport { size: [640, 360], compact: true });
        assert!(!state.observe(viewport, now));
        assert!(state.observe(viewport, now + Duration::from_secs(1)));
        state.buffering(now + Duration::from_secs(2));
        assert!(!state.observe(viewport, now + Duration::from_secs(4)));
        state.buffering(now + Duration::from_secs(5));
        assert!(!state.observe(viewport, now + Duration::from_secs(8)));
        assert!(!state.observe(viewport, now + Duration::from_secs(9)));
        assert!(state.observe(viewport, now + Duration::from_secs(10)));
    }

    #[test]
    fn compact_retry_is_bounded_and_resize_resets_the_attempt() {
        let now = Instant::now();
        let mut state = Adaptive::default();
        let mut viewport = Viewport { size: [640, 360], compact: true };
        assert!(!state.observe(Some(viewport), now));
        assert!(state.observe(Some(viewport), now + Duration::from_secs(1)));
        assert_eq!(state.retry_count(), 0);
        state.start(Task::ready(()));
        assert!(!state.observe(Some(viewport), now + Duration::from_secs(2)));
        assert!(!state.observe(Some(viewport), now + Duration::from_secs(3)));
        assert!(state.observe(Some(viewport), now + Duration::from_secs(4)));
        assert_eq!(state.retry_count(), 1);
        state.start(Task::ready(()));
        assert!(!state.observe(Some(viewport), now + Duration::from_secs(60)));
        viewport.size = [1280, 720];
        assert!(!state.observe(Some(viewport), now + Duration::from_secs(61)));
        assert!(state.observe(Some(viewport), now + Duration::from_secs(62)));
        assert_eq!(state.retry_count(), 0);
    }

    #[test]
    fn continuous_resize_defers_loading_and_exit_retries_restore() {
        let start = Instant::now();
        let mut state = Adaptive::default();
        let mut viewport = Viewport { size: [640, 360], compact: true };
        let mut tick = |viewport, ms| state.observe(Some(viewport), start + Duration::from_millis(ms));
        assert!(!tick(viewport, 0));
        viewport.size = [720, 405];
        assert!(!tick(viewport, 700));
        assert!(!tick(viewport, 1499));
        assert!(tick(viewport, 1500));
        assert!(!tick(viewport, 60000));
        viewport.compact = false;
        assert!(!tick(viewport, 60001));
        assert!(tick(viewport, 60201));
        assert!(!tick(viewport, 61000));
        assert!(!tick(viewport, 90801));
        state.start(Task::ready(()));
        assert!(!state.observe(Some(viewport), start + Duration::from_millis(91000)));
        assert!(!state.observe(Some(viewport), start + Duration::from_millis(91499)));
        assert!(state.observe(Some(viewport), start + Duration::from_millis(91500)));
        state.start(Task::ready(()));
        assert!(!state.observe(Some(viewport), start + Duration::from_millis(92000)));
        assert!(!state.observe(Some(viewport), start + Duration::from_millis(93999)));
        assert!(state.observe(Some(viewport), start + Duration::from_millis(94000)));
    }
}
