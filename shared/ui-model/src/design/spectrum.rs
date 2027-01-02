const SPREAD_SPEED: f32 = 1.5;
const EDGE_SAMPLE: f32 = 79. / SPREAD_SPEED;
const SAMPLES: usize = EDGE_SAMPLE as usize + 3;

fn smoothstep(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

fn wave_height(samples: &[f32; SAMPLES], distance: f32) -> f32 {
    let index = distance * EDGE_SAMPLE;
    let j = index.floor() as usize;
    let t = index.fract();
    let u = 1. - t;
    let inner_weight = |x: f32| 4. - 6. * x * x + 3. * x.powi(3);
    let height = (smoothstep(samples[j.abs_diff(1)]) * u.powi(3)
        + smoothstep(samples[j]) * inner_weight(t)
        + smoothstep(samples[j + 1]) * inner_weight(u)
        + smoothstep(samples[j + 2]) * t.powi(3))
        / 6.;
    height * (1. - distance.powi(4))
}

#[derive(Clone, Copy, PartialEq)]
pub struct Waveform {
    samples: [f32; SAMPLES],
}

impl Default for Waveform {
    fn default() -> Self {
        Self { samples: [0.; SAMPLES] }
    }
}

impl Waveform {
    pub fn push(&mut self, level: f32) -> bool {
        if !(0.0..=1.0).contains(&level) || (level == 0. && self.samples.iter().all(|&v| v == 0.)) {
            return false;
        }
        self.samples.rotate_right(1);
        self.samples[0] = level;
        true
    }

    pub fn bars(&self, width: f32, height: f32, style: Style) -> impl Iterator<Item = Bar> {
        let count = (width / 4.).clamp(2., 480.) as usize;
        let pitch = width / count as f32;
        let bar_width = pitch * 0.5;
        (0..count).filter_map(move |i| {
            let center = i as f32 + 0.5;
            let distance = (2 * i + 1).abs_diff(count) as f32 / count as f32;
            let level = wave_height(&self.samples, distance);
            let h = height * level;
            if h < 0.5 {
                return None;
            }
            let (tip_color, base_color) = style.colors_at(center, count);
            Some(Bar {
                left: pitch * center - bar_width * 0.5,
                width: bar_width,
                height: h,
                radius: 1_f32.min(h).min(bar_width * 0.5),
                tip_color,
                base_color,
                tip: 0.30 + (style.peak - 0.30) * level,
            })
        })
    }
}

pub struct Bar {
    pub left: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub tip_color: u32,
    pub base_color: u32,
    pub tip: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Style {
    colors: [u32; 3],
    pub base: f32,
    peak: f32,
}

impl Style {
    pub fn new(dark: bool, accent: u32, shifted: impl Fn(f32) -> u32) -> Self {
        let colors = if accent != super::theme::Accent::Blue.colors(dark).fill {
            [shifted(16.), accent, shifted(42.)]
        } else if dark {
            [0x38c2db, 0x54acff, 0x43edb4]
        } else {
            [0x009bb4, 0x0987eb, 0x00a17a]
        };
        let (base, peak) = if dark { (0.22, 0.48) } else { (0.18, 0.46) };
        Self { colors, base, peak }
    }

    fn colors_at(self, center: f32, count: usize) -> (u32, u32) {
        let phase = center / count as f32 * std::f32::consts::TAU;
        let broad = 0.76 * (phase * 2.63 + 1.87).sin() + 0.31 * (phase * 4.81 - 0.65).sin() - 0.08;
        let secondary = 0.69 * (phase * 4.54 - 0.7).sin() + 0.31 * (phase * 1.84 + 2.).cos();
        let detail = 0.68 * (center * 2.12 + 0.5).sin() + 0.29 * (phase * 6.21).cos();
        let tip = self.tint(broad, 0.51 * broad + detail);
        let base = self.tint(0.77 * broad + 0.23 * secondary, 0.55 * broad + 0.39 * detail);
        (tip, base)
    }

    fn tint(self, broad: f32, detail: f32) -> u32 {
        let [cyan, blue, mint] = self.colors;
        let weight = (0.75 * broad + 0.25 * detail).clamp(-1., 1.);
        let toward = if weight < 0. { blue } else { mint };
        let channel = |shift: u32| {
            let value = |color: u32| ((color >> shift) & 0xff) as f32;
            let mixed = value(cyan) + (value(toward) - value(cyan)) * weight.abs();
            (mixed.round() as u32) << shift
        };
        channel(16) | channel(8) | channel(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_colors_follow_bar_locations_as_the_wave_moves() {
        for dark in [false, true] {
            let accent = super::super::theme::Accent::Blue.colors(dark).fill;
            let style = Style::new(dark, accent, |_| 0);
            for width in [390., 1024., 1677.] {
                let mut wave = Waveform { samples: [0.85; SAMPLES] };
                let colors = |wave: &Waveform| {
                    wave.bars(width, 20., style)
                        .map(|bar| (bar.left, bar.tip_color, bar.base_color))
                        .collect::<Vec<_>>()
                };
                let before = colors(&wave);
                wave.push(0.25);
                assert_eq!(colors(&wave), before);
                assert!(before.iter().any(|&(_, tip, base)| tip != base));
                let blues: Vec<_> = before.iter().map(|(_, tip, _)| (tip & 255) as i32).collect();
                let cyan = (style.colors[0] & 255) as i32;
                let mut bands: Vec<_> = blues
                    .chunks(8)
                    .map(|bars| bars.iter().sum::<i32>() / bars.len() as i32)
                    .filter(|&blue| (blue - cyan).abs() > 5)
                    .map(|blue| blue > cyan)
                    .collect();
                bands.dedup();
                assert!(bands.len() >= 5);
                assert!(blues.windows(3).any(|v| v[1] > v[0] + 4 && v[1] > v[2] + 4));
            }
        }
    }

    #[test]
    fn pulses_spread_from_the_center_and_fade_out_in_silence() {
        let mut samples = [0.; SAMPLES];
        assert_eq!(wave_height(&samples, 0.), 0.);
        samples[0] = 1.;
        let peak = wave_height(&samples, 0.);
        assert!(peak > 0.6 && peak < 0.8);
        samples.rotate_right(20);
        assert_eq!(wave_height(&samples, 0.), 0.);
        assert!(wave_height(&samples, 20. * 1.5 / 79.) > 0.6);
        assert_eq!(wave_height(&samples, 20. / 79.), 0.);
        assert_eq!(wave_height(&[1.; SAMPLES], 0.5), 0.9375);
        assert_eq!(wave_height(&[1.; SAMPLES], 1.), 0.);
    }

    #[test]
    fn a_rising_level_spreads_over_multiple_samples_without_overshoot() {
        let mut samples = [0.65; SAMPLES];
        samples[..12].fill(0.85);
        let height = |index: f32| {
            let x = index / EDGE_SAMPLE;
            wave_height(&samples, x) / (1. - x.powi(4))
        };
        let high = height(8.);
        let low = height(15.);
        let mut previous = high;
        for step in 1..=28 {
            let current = height(8. + step as f32 / 4.);
            assert!(current <= previous + 0.00001);
            assert!(previous - current < (high - low) * 0.2);
            previous = current;
        }
    }

    #[test]
    fn small_level_changes_move_each_tip_without_lifting_the_whole_wave() {
        let mut samples = [0.8; SAMPLES];
        let center = wave_height(&samples, 0.);
        let distant = wave_height(&samples, 0.5);
        samples[0] = 0.85;
        let peak = wave_height(&samples, 0.);
        assert!((0.02..0.05).contains(&(peak - center)));
        assert_eq!(wave_height(&samples, 0.5), distant);
        samples[0] = 0.75;
        assert!((0.02..0.05).contains(&(center - wave_height(&samples, 0.))));
        samples[0] = 0.85;
        samples.rotate_right(12);
        let distance = 12. / EDGE_SAMPLE;
        assert!((wave_height(&samples, distance) - peak * (1. - distance.powi(4))).abs() < 0.001);
    }

    #[test]
    fn vertical_contrast_separates_quiet_and_loud_levels() {
        let height = |level| wave_height(&[level; SAMPLES], 0.);
        assert_eq!(height(0.), 0.);
        assert!(height(0.25) < 0.25);
        assert_eq!(height(0.5), 0.5);
        assert!(height(0.75) > 0.75);
        assert_eq!(height(1.), 1.);
    }
}
