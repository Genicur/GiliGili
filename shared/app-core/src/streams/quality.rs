use serde::{Deserialize, Serialize};

use super::{AudioQuality, LiveQuality, VideoQuality};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoQualityPreference {
    #[default]
    Automatic,
    Fixed(VideoQuality),
}

impl VideoQualityPreference {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Automatic => "自动",
            Self::Fixed(quality) => quality.label(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveQualityPreference {
    #[default]
    Automatic,
    Fixed(LiveQuality),
}

impl LiveQualityPreference {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Automatic => "自动",
            Self::Fixed(quality) => quality.label(),
        }
    }

    pub const fn code(self) -> Option<u32> {
        match self {
            Self::Automatic => None,
            Self::Fixed(quality) => Some(quality.code()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioQualityPreference {
    #[default]
    Automatic,
    Fixed(u32),
}

impl AudioQualityPreference {
    pub fn label(self) -> String {
        let AudioQualityPreference::Fixed(code) = self else {
            return "自动".to_owned();
        };
        match AudioQuality::from_code(code) {
            Some(quality @ (AudioQuality::Dolby | AudioQuality::Dolby30255)) => {
                format!("{} ({code})", quality.label())
            }
            Some(quality) => quality.label().to_owned(),
            None => code.to_string(),
        }
    }
}

fn fit_quality(
    tracks: impl Iterator<Item = (u32, u32)>,
    [width, height]: [u32; 2],
    original: u32,
    current: u32,
) -> u32 {
    let target = u64::from(width.min(height)) * 100;
    if target == 0 {
        return current;
    }
    tracks
        .filter(|&(code, pixels)| {
            let margin = if code < current {
                92
            } else if code == current {
                108
            } else {
                100
            };
            code <= original && u64::from(pixels) * margin >= target
        })
        .min_by_key(|&(code, pixels)| (pixels, code != original, code != current, code))
        .map_or(original, |(code, _)| code)
}

impl super::StreamCatalog {
    pub fn viewport_quality(&self, size: [u32; 2], original: u32, current: u32) -> u32 {
        let tracks = self.video.iter().filter_map(|track| {
            let pixels = track
                .sources
                .iter()
                .find_map(|source| {
                    let dash = source.manifest.dash?;
                    Some(dash.width.min(dash.height)).filter(|&n| n > 0)
                })
                .or_else(|| {
                    Some(match VideoQuality::from_code(track.quality)? {
                        VideoQuality::P240 => 240,
                        VideoQuality::P360 => 360,
                        VideoQuality::P480 => 480,
                        VideoQuality::P720 | VideoQuality::P720p60 => 720,
                        VideoQuality::P1080 | VideoQuality::P1080High | VideoQuality::P1080p60 => 1080,
                        VideoQuality::P4k => 2160,
                        _ => return None,
                    })
                })?;
            Some((track.quality, pixels))
        });
        fit_quality(tracks, size, original, current)
    }
}

impl LiveQuality {
    pub fn viewport_quality(
        qualities: &[(u32, String)],
        size: [u32; 2],
        original: u32,
        current: u32,
    ) -> u32 {
        let tracks = qualities.iter().filter_map(|(code, label)| {
            let pixels = label
                .split(['p', 'P'])
                .next()
                .and_then(|value| value.trim().parse::<u32>().ok())
                .filter(|value| (240..=4320).contains(value))
                .or_else(|| {
                    Some(match Self::from_code(*code)? {
                        Self::Fluent => 360,
                        Self::Hd => 480,
                        Self::UltraHd => 720,
                        Self::BluRay => 1080,
                        Self::Ultra2k => 1440,
                        Self::Ultra4k | Self::Original4k => 2160,
                        Self::Original | Self::Dolby => return None,
                    })
                })?;
            Some((*code, pixels))
        });
        fit_quality(tracks, size, original, current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_follows_physical_pixels_and_keeps_a_margin() {
        let tracks = [(16, 360), (32, 480), (64, 720), (80, 1080), (120, 2160)];
        let select = |size, current| fit_quality(tracks.into_iter(), size, 80, current);
        assert_eq!(select([480, 270], 80), 16);
        assert_eq!(select([406, 720], 80), 32);
        assert_eq!(select([1080, 608], 80), 64);
        assert_eq!(select([1600, 900], 64), 80);
        assert_eq!(select([3840, 2160], 64), 80);
        assert_eq!(select([854, 481], 32), 32);
        assert_eq!(select([850, 470], 64), 64);
        assert_eq!(select([0, 0], 64), 64);
    }

    #[test]
    fn live_viewport_only_uses_offered_renditions() {
        let tracks = [(80, "流畅".into()), (250, "720P".into()), (10000, "原画".into())];
        assert_eq!(LiveQuality::viewport_quality(&tracks, [720, 405], 10000, 10000), 250);
        assert_eq!(LiveQuality::viewport_quality(&tracks, [1600, 900], 10000, 250), 10000);
        assert_eq!(LiveQuality::viewport_quality(&tracks, [720, 405], 80, 80), 80);
    }
}
