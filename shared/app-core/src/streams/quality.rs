use serde::{Deserialize, Serialize};

use super::{AudioQuality, LiveQuality, VideoQuality};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<VideoQuality>", into = "Vec<VideoQuality>")]
pub struct VideoQualityFilter {
    hidden: u16,
}

impl VideoQualityFilter {
    fn mask(quality: VideoQuality) -> u16 {
        let index = VideoQuality::ALL
            .iter()
            .position(|&candidate| candidate == quality)
            .unwrap_or(0);
        1 << index
    }

    pub fn allows(&self, quality: u32) -> bool {
        VideoQuality::from_code(quality).is_none_or(|quality| self.allows_known(quality))
    }

    pub fn allows_known(&self, quality: VideoQuality) -> bool {
        self.hidden & Self::mask(quality) == 0
    }

    pub fn set_allowed(&mut self, quality: VideoQuality, allowed: bool) -> bool {
        let mask = Self::mask(quality);
        if allowed {
            if self.hidden & mask == 0 {
                return false;
            }
            self.hidden &= !mask;
            return true;
        }
        if self.hidden & mask != 0 || self.hidden.count_ones() as usize + 1 >= VideoQuality::ALL.len() {
            return false;
        }
        self.hidden |= mask;
        true
    }

    pub fn hidden_count(&self) -> usize {
        self.hidden.count_ones() as usize
    }

    pub fn hidden_qualities(&self) -> impl Iterator<Item = VideoQuality> + '_ {
        VideoQuality::ALL
            .iter()
            .copied()
            .filter(|&quality| !self.allows_known(quality))
    }
}

impl From<VideoQualityFilter> for Vec<VideoQuality> {
    fn from(filter: VideoQualityFilter) -> Self {
        filter.hidden_qualities().collect()
    }
}

impl TryFrom<Vec<VideoQuality>> for VideoQualityFilter {
    type Error = String;

    fn try_from(hidden: Vec<VideoQuality>) -> Result<Self, Self::Error> {
        let mut filter = Self::default();
        for quality in hidden {
            if !filter.allows_known(quality) {
                continue;
            }
            filter.hidden |= Self::mask(quality);
        }
        if filter.hidden.count_ones() as usize >= VideoQuality::ALL.len() {
            return Err("at least one video quality must stay enabled".into());
        }
        Ok(filter)
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_filter_round_trips_and_keeps_one_quality_enabled() {
        let mut filter = VideoQualityFilter::default();
        assert_eq!(filter.hidden_count(), 0);
        assert!(filter.set_allowed(VideoQuality::P4k, false));
        assert!(filter.set_allowed(VideoQuality::P1080, false));
        assert!(!filter.set_allowed(VideoQuality::P1080, false));
        assert!(!filter.allows_known(VideoQuality::P4k));
        assert!(!filter.allows(VideoQuality::P1080.code()));
        assert!(filter.allows(VideoQuality::P1080High.code()));
        assert!(filter.allows(VideoQuality::P8k.code()));
        assert!(filter.allows(9999));
        let value = serde_json::to_value(filter).unwrap();
        assert_eq!(value, serde_json::json!(["P4k", "P1080"]));
        assert_eq!(serde_json::from_value::<VideoQualityFilter>(value).unwrap(), filter);
        for quality in VideoQuality::ALL {
            if filter.allows_known(*quality) {
                if filter.hidden_count() == VideoQuality::ALL.len() - 1 {
                    assert!(!filter.set_allowed(*quality, false));
                } else {
                    assert!(filter.set_allowed(*quality, false));
                }
            }
        }
        assert_eq!(filter.hidden_count(), VideoQuality::ALL.len() - 1);
        assert!(filter.set_allowed(VideoQuality::P4k, true));
        assert!(filter.allows_known(VideoQuality::P4k));
        assert!(
            serde_json::from_value::<VideoQualityFilter>(
                serde_json::to_value(VideoQuality::ALL).unwrap()
            )
            .is_err()
        );
    }
}
