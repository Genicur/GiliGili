use std::collections::VecDeque;

const COLUMNS: usize = 16;
const ROWS: usize = 9;
const HISTORY: usize = 200;

pub struct Picture {
    pts: f64,
    luma: [u8; COLUMNS * ROWS],
}

impl Picture {
    pub fn new(pts: f64, pixels: &[u8], width: u32, height: u32) -> Option<Self> {
        let w = width as usize;
        let h = height as usize;
        if !pts.is_finite() || w == 0 || h == 0 || w.checked_mul(h)?.checked_mul(4)? != pixels.len() {
            return None;
        }
        let luma = std::array::from_fn(|i| {
            let mut sum = 0u32;
            for y in 0..4 {
                let row = ((i / COLUMNS) * 8 + 2 * y + 1) * h / (ROWS * 8);
                for x in 0..4 {
                    let col = ((i % COLUMNS) * 8 + 2 * x + 1) * w / (COLUMNS * 8);
                    let p = (row * w + col) * 4;
                    sum +=
                        u32::from(pixels[p]) + 2 * u32::from(pixels[p + 1]) + u32::from(pixels[p + 2]);
                }
            }
            (sum / 64) as u8
        });
        Some(Self { pts, luma })
    }

    fn distance(&self, other: &Self) -> u32 {
        self.luma
            .iter()
            .zip(&other.luma)
            .map(|(&a, &b)| u32::from(a.abs_diff(b)).pow(2))
            .sum()
    }

    fn matching_time(&self, frames: &VecDeque<Self>) -> Option<f64> {
        let (index, distance) = frames
            .iter()
            .enumerate()
            .map(|(i, p)| (i, self.distance(p)))
            .min_by_key(|&(_, d)| d)?;
        if distance > 100 * self.luma.len() as u32 {
            return None;
        }
        let pts = frames[index].pts;
        let alternative = frames
            .iter()
            .filter(|p| (p.pts - pts).abs() > 0.18)
            .map(|p| self.distance(p))
            .min()?;
        (distance * 2 + (self.luma.len() as u32) < alternative).then_some(pts)
    }
}

#[derive(Default)]
pub struct PictureSync {
    frames: [VecDeque<Picture>; 2],
    matches: VecDeque<(f64, f64)>,
    offset: Option<f64>,
}

impl PictureSync {
    pub fn offset(&self) -> Option<f64> {
        self.offset
    }

    pub fn push(&mut self, picture: Picture, replacement: bool) {
        let side = usize::from(replacement);
        if self.offset.is_some() || self.frames[side].back().is_some_and(|p| picture.pts <= p.pts) {
            return;
        }
        if let Some(other) = picture.matching_time(&self.frames[1 - side]) {
            let (original, new) = if replacement {
                (other, picture.pts)
            } else {
                (picture.pts, other)
            };
            let delta = original - new;
            self.matches.push_back((original, delta));
            if self.matches.len() > 12 {
                self.matches.pop_front();
            }
            let mut count = 0;
            let mut earliest = original;
            let mut sum = 0.;
            for &(pts, diff) in &self.matches {
                if (diff - delta).abs() <= 0.06 {
                    count += 1;
                    earliest = earliest.min(pts);
                    sum += diff;
                }
            }
            if count >= 5 && original - earliest >= 0.18 {
                self.offset = Some(sum / f64::from(count));
            }
        }
        self.frames[side].push_back(picture);
        if self.frames[side].len() > HISTORY {
            self.frames[side].pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(pts: f64, level: u8) -> Picture {
        Picture::new(pts, &[level; 4], 1, 1).unwrap()
    }

    #[test]
    fn relative_clocks_are_calibrated_in_both_directions() {
        for replacement in [true, false] {
            let mut sync = PictureSync::default();
            for i in 0..32 {
                let pts = f64::from(i) * 0.05;
                sync.push(picture(pts + 100., i * 6), replacement);
                if i >= 8 {
                    sync.push(picture(pts - 0.4, (i - 8) * 6 + 2), !replacement);
                }
            }
            let expected = if replacement { -100. } else { 100. };
            assert!((sync.offset().unwrap() - expected).abs() < 0.04);
        }
    }

    #[test]
    fn static_or_unrelated_pictures_cannot_confirm_a_match() {
        let mut sync = PictureSync::default();
        for i in 0..300 {
            sync.push(picture(f64::from(i), 10), false);
            sync.push(picture(f64::from(i), if i < 150 { 10 } else { 90 }), true);
        }
        assert!(sync.offset().is_none());
        assert!(sync.frames.iter().all(|v| v.len() <= HISTORY));
    }
}
