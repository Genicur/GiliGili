use super::{Cue, Mode};
use std::{cell::RefCell, num::NonZeroU64, time::Instant};

thread_local! {
    static ACTIVE: RefCell<Option<Paints>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub struct Paints {
    drawn: Vec<bool>,
    last: Option<(f64, Instant)>,
    cues: Option<std::sync::Arc<Vec<Cue>>>,
    pub intervals_us: Vec<u64>,
    position: f64,
}

pub fn begin() {
    ACTIVE.set(Some(Paints { drawn: vec![false; 10_000], ..Default::default() }));
}

pub fn finished() -> bool {
    ACTIVE.with_borrow(|probe| probe.as_ref().is_some_and(|p| p.position >= 199.8))
}

pub fn take() -> Option<Paints> {
    ACTIVE.take()
}

pub(super) fn paint(id: Option<NonZeroU64>) {
    ACTIVE.with_borrow_mut(|probe| {
        if let (Some(p), Some(id)) = (probe, id)
            && let Some(slot) = p.drawn.get_mut(id.get() as usize - 1)
        {
            *slot = true;
        }
    });
}

pub(super) fn frame(position: f64, cues: &std::sync::Arc<Vec<Cue>>) {
    ACTIVE.with_borrow_mut(|probe| {
        let Some(p) = probe else { return };
        p.position = position;
        if p.cues.is_none() && cues.len() == 10_000 {
            p.cues = Some(cues.clone());
        }
        if !(5.0..185.0).contains(&position) || p.last.is_some_and(|(prev, _)| prev == position) {
            return;
        }
        let now = Instant::now();
        if let Some((_, last)) = p.last.replace((position, now)) {
            p.intervals_us.push(now.duration_since(last).as_micros() as u64);
        }
    });
}

impl Paints {
    pub fn counts(&self) -> [usize; 4] {
        let mut counts = [0; 4];
        for cue in self.cues.iter().flat_map(|cues| cues.iter()) {
            if let Some(entry) = cue.occurrences.first()
                && self.drawn.get(entry.id.get() as usize - 1) == Some(&true)
            {
                match cue.mode {
                    Mode::Scroll => counts[0] += 1,
                    Mode::Top => counts[1] += 1,
                    Mode::Bottom => counts[2] += 1,
                    Mode::Advanced if cue.advanced.is_some() => counts[3] += 1,
                    _ => {}
                }
            }
        }
        counts
    }
}
