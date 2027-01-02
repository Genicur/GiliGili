use media_core::time::Instant;
use std::time::Duration;

use app_core::{
    Application, RequestError,
    accounts::Identity,
    history::{WatchedCoverage, WatchedKey, WatchedMedia, WatchedRevision, WatchedSave},
    timeline::{PlaybackPhase, PlaybackSample, TimeRange, WatchedIntervals, WatchedRanges},
};
use media_core::playback::Phase;

use crate::catalog::{Clip, Detail};

const SAVE_INTERVAL: Duration = Duration::from_secs(10);

fn storage_error(_: impl std::fmt::Display) -> RequestError {
    RequestError::Retryable("无法访问本地已看区间，请重试。".into())
}

pub fn media_for(detail: &Detail, clip: &Clip) -> Option<WatchedMedia> {
    if !detail.records_progress() || detail.video.interactive {
        return None;
    }
    let cid = clip.cid(detail).ok()?;
    Some(WatchedMedia::Part {
        bvid: detail.video.bvid.clone(),
        cid,
    })
}

pub fn load(
    app: &Application,
    identity: Identity,
    media: WatchedMedia,
) -> Result<(WatchedKey, WatchedCoverage), RequestError> {
    let key = WatchedKey { identity, media };
    let coverage = app
        .history()
        .map_err(storage_error)?
        .watched_coverage(&key)
        .map_err(storage_error)?;
    Ok((key, coverage))
}

pub fn merge(
    app: &Application,
    key: &WatchedKey,
    revision: WatchedRevision,
    intervals: &WatchedIntervals,
) -> Result<WatchedSave, RequestError> {
    app.with_history(|history| history.merge_watched_coverage(key, revision, intervals))
        .map_err(storage_error)
}

pub fn clear_all(app: &Application) -> Result<(), RequestError> {
    app.history()
        .map_err(storage_error)?
        .clear_watched_coverage()
        .map_err(storage_error)
}

struct Persisted {
    key: WatchedKey,
    revision: WatchedRevision,
    visible: WatchedIntervals,
    pending: WatchedIntervals,
    next_save: Instant,
}

impl Persisted {
    fn track(&mut self, range: TimeRange) {
        self.visible.for_each_uncovered(range, |gap| {
            self.pending.insert(gap);
        });
        self.visible.insert(range);
    }
}

pub struct PendingWrite {
    pub key: WatchedKey,
    pub revision: WatchedRevision,
    pub intervals: WatchedIntervals,
}

#[derive(Default)]
pub struct Tracker {
    media: Option<WatchedMedia>,
    session: WatchedRanges,
    pending_start: Option<f64>,
    persisted: Option<Persisted>,
    seek_revision: u64,
}

impl Tracker {
    pub fn select(&mut self, media: Option<WatchedMedia>) {
        if self.media != media {
            *self = Self {
                media,
                ..Self::default()
            };
        }
    }

    pub fn media(&self) -> Option<&WatchedMedia> {
        self.media.as_ref()
    }

    pub fn start(&mut self, position_secs: f64) {
        self.session.break_continuity();
        self.pending_start = Some(if position_secs.is_finite() && position_secs >= 0. {
            position_secs
        } else {
            0.
        });
    }

    pub fn seek_started(&mut self) {
        self.seek_revision = self.seek_revision.wrapping_add(1);
        self.pending_start = None;
        self.session.break_continuity();
    }

    pub fn break_continuity(&mut self) {
        self.pending_start = None;
        self.session.break_continuity();
    }

    pub fn bind(&mut self, key: WatchedKey, coverage: WatchedCoverage, now: Instant) -> bool {
        if self.media.as_ref() != Some(&key.media) {
            return false;
        }
        let mut persisted = Persisted {
            key,
            revision: coverage.revision,
            visible: coverage.intervals,
            pending: WatchedIntervals::default(),
            next_save: now + SAVE_INTERVAL,
        };
        for &range in self.session.ranges() {
            persisted.track(range);
        }
        self.persisted = Some(persisted);
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn observe(
        &mut self,
        phase: Phase,
        position_secs: f64,
        duration_secs: f64,
        rate: f64,
        external_seek_revision: u64,
        confirmed: bool,
        skip: bool,
    ) -> bool {
        if skip
            || self.media.is_none()
            || !confirmed
            || !duration_secs.is_finite()
            || duration_secs <= 0.
            || !position_secs.is_finite()
            || position_secs < 0.
        {
            self.session.break_continuity();
            return false;
        }
        let playback_phase = match phase {
            Phase::Playing => Some(PlaybackPhase::Playing),
            Phase::Paused => Some(PlaybackPhase::Paused),
            Phase::Ended => Some(PlaybackPhase::Ended),
            _ => None,
        };
        let Some(playback_phase) = playback_phase else {
            self.session.break_continuity();
            return false;
        };
        let revision = self.seek_revision.wrapping_add(external_seek_revision);
        let sample = PlaybackSample {
            position: position_secs.min(duration_secs),
            rate: if rate.is_finite() && rate > 0. {
                rate
            } else {
                1.
            },
            seek_revision: revision,
            phase: playback_phase,
        };
        if let Some(start) = self.pending_start.take()
            && playback_phase == PlaybackPhase::Playing
            && revision == 0
        {
            self.session.observe(PlaybackSample {
                position: start.min(duration_secs),
                ..sample
            });
        }
        if let Some(range) = self.session.observe(sample) {
            if let Some(persisted) = &mut self.persisted {
                persisted.track(range);
            }
            true
        } else {
            false
        }
    }

    pub fn ranges(&self) -> &[TimeRange] {
        self.persisted.as_ref().map_or_else(
            || self.session.ranges(),
            |persisted| persisted.visible.as_slice(),
        )
    }

    pub fn take_pending(&mut self, force: bool, now: Instant) -> Option<PendingWrite> {
        let persisted = self.persisted.as_mut()?;
        if persisted.pending.is_empty() || (!force && now < persisted.next_save) {
            return None;
        }
        persisted.next_save = now + SAVE_INTERVAL;
        let intervals = std::mem::take(&mut persisted.pending);
        Some(PendingWrite {
            key: WatchedKey {
                identity: persisted.key.identity,
                media: persisted.key.media.clone(),
            },
            revision: persisted.revision,
            intervals,
        })
    }

    pub fn finish_write(
        &mut self,
        write: &PendingWrite,
        result: &Result<WatchedSave, RequestError>,
    ) -> bool {
        let Some(persisted) = &mut self.persisted else {
            return false;
        };
        if persisted.key != write.key || persisted.revision != write.revision {
            return false;
        }
        match result {
            Ok(WatchedSave::Saved) => false,
            Ok(WatchedSave::Cleared) => {
                self.clear();
                true
            }
            Err(_) => {
                for &range in write.intervals.as_slice() {
                    persisted.pending.insert(range);
                }
                false
            }
        }
    }

    pub fn clear(&mut self) {
        let media = self.media.take();
        *self = Self {
            media,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use app_core::links::Bvid;

    use super::*;

    fn part(cid: u64) -> WatchedMedia {
        WatchedMedia::Part {
            bvid: Bvid::parse("BV1mK4y1C7Bz").unwrap(),
            cid: NonZeroU64::new(cid).unwrap(),
        }
    }

    fn range(start: f64, end: f64) -> TimeRange {
        TimeRange::new(start, end).unwrap()
    }

    #[test]
    fn tracks_continuous_playback_and_leaves_seek_gaps() {
        let mut tracker = Tracker::default();
        tracker.select(Some(part(10)));
        tracker.start(0.);
        assert!(tracker.observe(Phase::Playing, 0.25, 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 0.5, 60., 1., 0, true, false));
        tracker.seek_started();
        assert!(!tracker.observe(Phase::Playing, 10., 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 10.2, 60., 1., 0, true, false));
        assert_eq!(tracker.ranges(), &[range(0., 0.5), range(10., 10.2)]);
    }

    fn key(identity: Identity, cid: u64) -> WatchedKey {
        WatchedKey {
            identity,
            media: part(cid),
        }
    }

    fn bind_ranges(
        tracker: &mut Tracker,
        identity: Identity,
        cid: u64,
        revision: u64,
        saved: &[TimeRange],
    ) {
        let mut intervals = WatchedIntervals::default();
        for &item in saved {
            intervals.insert(item);
        }
        assert!(tracker.bind(
            key(identity, cid),
            WatchedCoverage {
                revision: WatchedRevision(revision),
                intervals,
            },
            Instant::now(),
        ));
    }

    #[test]
    fn failed_write_restores_pending_ranges_without_dropping_newer_coverage() {
        let mut tracker = Tracker::default();
        tracker.select(Some(part(10)));
        bind_ranges(&mut tracker, Identity::Guest, 10, 0, &[range(0., 2.)]);
        assert!(!tracker.observe(Phase::Playing, 5., 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 5.5, 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 6., 60., 1., 0, true, false));

        let first = tracker.take_pending(true, Instant::now()).unwrap();
        assert_eq!(first.intervals.as_slice(), &[range(5., 6.)]);

        assert!(tracker.observe(Phase::Playing, 6.5, 60., 1., 0, true, false));
        assert!(!tracker.finish_write(&first, &Err(RequestError::Retryable("disk error".into()))));

        let retry = tracker.take_pending(true, Instant::now()).unwrap();
        assert_eq!(retry.intervals.as_slice(), &[range(5., 6.5)]);
        assert!(!tracker.finish_write(&retry, &Ok(WatchedSave::Saved)));
        assert!(tracker.take_pending(true, Instant::now()).is_none());
        assert_eq!(tracker.ranges(), &[range(0., 2.), range(5., 6.5)]);
    }

    #[test]
    fn cleared_write_invalidates_current_entry_and_allows_rebinding() {
        let mut tracker = Tracker::default();
        tracker.select(Some(part(10)));
        bind_ranges(&mut tracker, Identity::Guest, 10, 0, &[range(0., 2.)]);
        assert!(!tracker.observe(Phase::Playing, 5., 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 5.5, 60., 1., 0, true, false));

        let write = tracker.take_pending(true, Instant::now()).unwrap();
        assert!(tracker.observe(Phase::Playing, 6., 60., 1., 0, true, false));

        assert!(tracker.finish_write(&write, &Ok(WatchedSave::Cleared)));
        assert!(tracker.media() == Some(&part(10)));
        assert!(tracker.ranges().is_empty());
        assert!(tracker.take_pending(true, Instant::now()).is_none());

        bind_ranges(&mut tracker, Identity::Guest, 10, 1, &[]);
        assert!(!tracker.observe(Phase::Playing, 8., 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 8.5, 60., 1., 0, true, false));
        assert_eq!(tracker.ranges(), &[range(8., 8.5)]);
        let next = tracker.take_pending(true, Instant::now()).unwrap();
        assert_eq!(next.revision, WatchedRevision(1));
        assert_eq!(next.intervals.as_slice(), &[range(8., 8.5)]);
    }

    #[test]
    fn late_write_cannot_restore_or_clear_after_part_account_or_revision_change() {
        let other_account = Identity::Saved(NonZeroU64::new(42).unwrap());
        for result in [
            Err(RequestError::Retryable("failed".into())),
            Ok(WatchedSave::Cleared),
        ] {
            for (next_identity, next_cid, next_revision) in [
                (Identity::Guest, 11, 0),
                (other_account, 10, 0),
                (Identity::Guest, 10, 1),
            ] {
                let mut tracker = Tracker::default();
                tracker.select(Some(part(10)));
                bind_ranges(&mut tracker, Identity::Guest, 10, 0, &[]);
                assert!(!tracker.observe(Phase::Playing, 1., 60., 1., 0, true, false));
                assert!(tracker.observe(Phase::Playing, 1.25, 60., 1., 0, true, false));
                let old = tracker.take_pending(true, Instant::now()).unwrap();

                if next_cid != 10 {
                    tracker.select(Some(part(next_cid)));
                } else {
                    tracker.clear();
                }
                bind_ranges(
                    &mut tracker,
                    next_identity,
                    next_cid,
                    next_revision,
                    &[range(3., 4.)],
                );
                assert!(!tracker.observe(Phase::Playing, 5., 60., 1., 0, true, false));
                assert!(tracker.observe(Phase::Playing, 5.25, 60., 1., 0, true, false));

                assert!(!tracker.finish_write(&old, &result));
                assert_eq!(tracker.ranges(), &[range(3., 4.), range(5., 5.25)]);
                let current = tracker.take_pending(true, Instant::now()).unwrap();
                assert!(current.key == key(next_identity, next_cid));
                assert_eq!(current.revision, WatchedRevision(next_revision));
                assert_eq!(current.intervals.as_slice(), &[range(5., 5.25)]);
            }
        }
    }

    #[test]
    fn finish_write_handles_out_of_order_dual_writes_and_unbound_tracker() {
        let mut unbound = Tracker::default();
        unbound.select(Some(part(10)));
        unbound.start(2.);
        assert!(unbound.observe(Phase::Playing, 2.5, 60., 1., 0, true, false));
        let mut synthetic_intervals = WatchedIntervals::default();
        synthetic_intervals.insert(range(1., 2.));
        let synthetic = PendingWrite {
            key: key(Identity::Guest, 10),
            revision: WatchedRevision(0),
            intervals: synthetic_intervals,
        };
        for result in [
            Ok(WatchedSave::Saved),
            Ok(WatchedSave::Cleared),
            Err(RequestError::Retryable("unbound".into())),
        ] {
            assert!(!unbound.finish_write(&synthetic, &result));
        }
        assert_eq!(unbound.ranges(), &[range(2., 2.5)]);
        assert!(unbound.take_pending(true, Instant::now()).is_none());

        let mut tracker = Tracker::default();
        tracker.select(Some(part(10)));
        bind_ranges(&mut tracker, Identity::Guest, 10, 0, &[range(0., 1.)]);
        assert!(!tracker.observe(Phase::Playing, 5., 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 5.5, 60., 1., 0, true, false));
        assert!(tracker.observe(Phase::Playing, 6., 60., 1., 0, true, false));
        let first = tracker.take_pending(true, Instant::now()).unwrap();
        assert_eq!(first.intervals.as_slice(), &[range(5., 6.)]);

        assert!(!tracker.observe(Phase::Playing, 7., 60., 1., 1, true, false));
        assert!(tracker.observe(Phase::Playing, 7.5, 60., 1., 1, true, false));
        assert!(tracker.observe(Phase::Playing, 8., 60., 1., 1, true, false));
        let second = tracker.take_pending(true, Instant::now()).unwrap();
        assert_eq!(second.intervals.as_slice(), &[range(7., 8.)]);

        assert!(!tracker.finish_write(&second, &Ok(WatchedSave::Saved)));
        assert!(tracker.take_pending(true, Instant::now()).is_none());
        assert!(!tracker.finish_write(&first, &Err(RequestError::Retryable("disk".into()))));
        let retry_first = tracker.take_pending(true, Instant::now()).unwrap();
        assert_eq!(retry_first.intervals.as_slice(), &[range(5., 6.)]);

        assert!(!tracker.finish_write(&second, &Err(RequestError::Retryable("disk".into()))));
        assert!(!tracker.finish_write(&retry_first, &Err(RequestError::Retryable("disk".into()))));
        let merged = tracker.take_pending(true, Instant::now()).unwrap();
        assert_eq!(merged.intervals.as_slice(), &[range(5., 6.), range(7., 8.)]);

        let third = {
            assert!(!tracker.observe(Phase::Playing, 10., 60., 1., 2, true, false));
            assert!(tracker.observe(Phase::Playing, 10.5, 60., 1., 2, true, false));
            tracker.take_pending(true, Instant::now()).unwrap()
        };
        assert!(tracker.finish_write(&third, &Ok(WatchedSave::Cleared)));
        assert!(tracker.ranges().is_empty());
        assert!(!tracker.finish_write(&merged, &Err(RequestError::Retryable("late".into()))));
        assert!(!tracker.finish_write(&merged, &Ok(WatchedSave::Cleared)));
        assert!(tracker.take_pending(true, Instant::now()).is_none());
    }
}
