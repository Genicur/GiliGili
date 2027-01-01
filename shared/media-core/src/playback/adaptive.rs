mod pictures;

pub use pictures::{Picture, PictureSync};

pub const MIN_BUFFER_SECONDS: f64 = 0.25;

use super::{Phase, Status};
use crate::time::Instant;

#[derive(Clone, Copy)]
pub struct Reference {
    position: f64,
    speed: f64,
    live: bool,
    origin: Option<f64>,
    aspect: Option<f64>,
    audio: bool,
}

#[derive(Debug, PartialEq)]
pub enum Alignment {
    Wait,
    Adjust(f64),
    Hold(std::time::Duration),
    Ready,
    Reject,
}

impl Reference {
    pub fn read(status: &Status, live: bool, now: Instant) -> Option<Self> {
        if status.phase != Phase::Playing || status.speed <= 0. || !status.speed.is_finite() {
            return None;
        }
        let (position, moving) = status.danmaku_clock.position(now)?;
        let aspect = status
            .display_size
            .and_then(|[w, h]| (w > 0 && h > 0).then(|| f64::from(w) / f64::from(h)));
        let audio = status.info.as_ref().is_some_and(|info| info.audio.is_some());
        (moving && position.is_finite()).then_some(Self {
            position,
            speed: status.speed,
            live,
            origin: status.demux_start.filter(|start| start.is_finite() && *start >= 1.),
            aspect,
            audio,
        })
    }

    pub fn needs_pictures(self, candidate: &Status) -> bool {
        self.live
            && (self.origin.is_none() || candidate.demux_start.is_none_or(|t| !t.is_finite() || t < 1.))
    }

    pub fn align(self, candidate: &Status, now: Instant) -> Alignment {
        self.align_with(candidate, now, None)
    }

    pub fn align_with(self, candidate: &Status, now: Instant, picture_offset: Option<f64>) -> Alignment {
        if matches!(candidate.phase, Phase::Ended | Phase::Failed(_)) {
            return Alignment::Reject;
        }
        let Some(next) = Self::read(candidate, self.live, now) else {
            return Alignment::Wait;
        };
        if self.audio && !next.audio {
            return Alignment::Wait;
        }
        if let Some((original, replacement)) = self.aspect.zip(next.aspect)
            && (replacement / original - 1.).abs() > 0.03
        {
            return Alignment::Reject;
        }
        let offset = if !self.live {
            0.
        } else if let Some((original, replacement)) = self.origin.zip(next.origin) {
            replacement - original
        } else if let Some(offset) = picture_offset.filter(|value| value.is_finite()) {
            offset
        } else {
            return Alignment::Wait;
        };
        let delta = next.position + offset - self.position;
        if self.live && (0.6..=8.5).contains(&delta) {
            return Alignment::Hold(std::time::Duration::from_secs_f64(
                (delta - 0.2) / self.speed.max(0.5),
            ));
        }
        let buffered = candidate.stats.buffer_seconds.unwrap_or_default();
        let can_catch_up = self.live && (-7.5..0.).contains(&delta) && buffered >= -delta * 0.6;
        if delta.abs() > 4. && !can_catch_up {
            return Alignment::Reject;
        }
        let speed = if (0.0..=0.080).contains(&delta) {
            self.speed
        } else {
            let catch_up = if self.live && buffered.is_finite() {
                (buffered - MIN_BUFFER_SECONDS - 0.1).clamp(0.5, 1.5)
            } else {
                0.5
            };
            self.speed + ((0.04 - delta) * 3.).clamp(-self.speed * 0.5, self.speed * catch_up)
        };
        if (next.speed - speed).abs() > 0.001 {
            Alignment::Adjust(speed)
        } else if (0.0..=0.080).contains(&delta)
            && candidate
                .stats
                .buffer_seconds
                .is_none_or(|buffer| buffer >= MIN_BUFFER_SECONDS)
        {
            Alignment::Ready
        } else {
            Alignment::Wait
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing(position: f64, origin: f64, now: Instant) -> Status {
        let mut status = Status {
            speed: 1.,
            phase: Phase::Playing,
            demux_start: Some(origin),
            ..Default::default()
        };
        status.danmaku_clock.observe(position, true, 1., now);
        status
    }

    #[test]
    fn live_alignment_requires_comparable_timestamps_and_forward_progress() {
        let now = Instant::now();
        let original = playing(10., 100., now);
        let current = Reference::read(&original, true, now).unwrap();
        assert_eq!(current.align(&playing(1.03, 109., now), now), Alignment::Ready);
        assert_eq!(
            current.align(&playing(1., 110., now), now),
            Alignment::Hold(std::time::Duration::from_millis(800))
        );
        assert_eq!(
            current.align(&playing(1., 114., now), now),
            Alignment::Hold(std::time::Duration::from_millis(4800))
        );
        assert_eq!(current.align(&playing(1., 109.5, now), now), Alignment::Adjust(0.5));
        assert_eq!(current.align(&playing(1., 108., now), now), Alignment::Adjust(1.5));
        assert_eq!(current.align(&playing(1., 300., now), now), Alignment::Reject);
        let mut behind = playing(1., 107., now);
        behind.stats.buffer_seconds = Some(2.5);
        assert_eq!(current.align(&behind, now), Alignment::Adjust(2.5));
        behind.demux_start = Some(103.5);
        assert_eq!(current.align(&behind, now), Alignment::Reject);
        behind.stats.buffer_seconds = Some(5.);
        assert_eq!(current.align(&behind, now), Alignment::Adjust(2.5));
        let relative = Reference::read(&playing(100., 0.018, now), true, now).unwrap();
        let replacement = playing(1.03, 0.036, now);
        assert_eq!(relative.align(&replacement, now), Alignment::Wait);
        assert_eq!(relative.align_with(&replacement, now, Some(99.)), Alignment::Ready);
        let zero = Reference::read(&playing(100., 0., now), true, now).unwrap();
        assert_eq!(zero.align_with(&replacement, now, Some(99.)), Alignment::Ready);
    }

    #[test]
    fn handoff_requires_the_same_picture_shape_and_audio() {
        let now = Instant::now();
        let mut active = playing(2., 0., now);
        active.display_size = Some([1920, 1080]);
        active.info = Some(std::sync::Arc::new(super::super::PlaybackInfo {
            audio: Some(Default::default()),
            ..Default::default()
        }));
        let current = Reference::read(&active, false, now).unwrap();
        let mut candidate = playing(2.04, 0., now);
        assert_eq!(current.align(&candidate, now), Alignment::Wait);
        candidate.info = active.info.clone();
        candidate.display_size = Some([640, 480]);
        assert_eq!(current.align(&candidate, now), Alignment::Reject);
        candidate.display_size = Some([854, 480]);
        assert_eq!(current.align(&candidate, now), Alignment::Ready);
    }

    #[test]
    fn vod_alignment_waits_for_buffer_and_normal_speed() {
        let now = Instant::now();
        let current = Reference::read(&playing(10., 0., now), false, now).unwrap();
        let mut candidate = playing(10.04, 9., now);
        candidate.stats.buffer_seconds = Some(0.1);
        assert_eq!(current.align(&candidate, now), Alignment::Wait);
        candidate.stats.buffer_seconds = Some(2.);
        candidate.speed = 1.5;
        assert_eq!(current.align(&candidate, now), Alignment::Adjust(1.));
        candidate.speed = 1.;
        assert_eq!(current.align(&candidate, now), Alignment::Ready);
        candidate.phase = Phase::Buffering;
        assert_eq!(current.align(&candidate, now), Alignment::Wait);
    }
}
