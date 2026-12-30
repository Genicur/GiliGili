mod transcript;
pub use transcript::{Transcript, TranscriptFormat};

use crate::playback::SubtitlePolicy;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Language {
    pub name: String,
    pub automatic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Languages {
    pub primary: Language,
    pub secondary: Option<Language>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Single,
    Dual,
}

impl Mode {
    pub const ALL: [(Self, &'static str); 3] =
        [(Self::Off, "关闭"), (Self::Single, "单语"), (Self::Dual, "双语")];

    pub fn current(primary: bool, secondary: bool) -> Self {
        if !primary {
            Self::Off
        } else if secondary {
            Self::Dual
        } else {
            Self::Single
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selected {
    pub primary: usize,
    pub secondary: Option<usize>,
}

impl Selected {
    pub fn languages(self, tracks: &[Option<Language>]) -> Option<Languages> {
        Some(Languages {
            primary: tracks.get(self.primary)?.clone()?,
            secondary: match self.secondary {
                Some(i) => Some(tracks.get(i)?.clone()?),
                None => None,
            },
        })
    }

    pub fn resolve(
        tracks: &[Option<Language>],
        saved: Option<&Languages>,
        policy: SubtitlePolicy,
        muted: bool,
    ) -> Option<Self> {
        let allowed = |lang: &Language| policy.select([lang.automatic], muted).is_some();
        let find = |lang: &Language| tracks.iter().position(|t| t.as_ref() == Some(lang));
        if let Some(saved) = saved
            && allowed(&saved.primary)
            && let Some(primary) = find(&saved.primary)
        {
            let secondary = saved
                .secondary
                .as_ref()
                .filter(|s| allowed(s))
                .and_then(find)
                .filter(|&i| i != primary);
            return Some(Self { primary, secondary });
        }
        let primary =
            policy.select(tracks.iter().map(|t| t.as_ref().is_some_and(|l| l.automatic)), muted)?;
        Some(Self { primary, secondary: None })
    }

    pub fn with_mode(
        mode: Mode,
        tracks: &[Option<Language>],
        saved: Option<&Languages>,
        current: Option<Self>,
    ) -> Option<Self> {
        if mode == Mode::Off {
            return None;
        }
        let preferred = Self::resolve(tracks, saved, SubtitlePolicy::PreferManual, true)?;
        let primary = current.map_or(preferred.primary, |s| s.primary);
        let first = tracks.get(primary)?.as_ref();
        let secondary = if mode == Mode::Dual {
            let paired = if preferred.primary == primary {
                preferred.secondary
            } else if preferred.secondary == Some(primary) {
                Some(preferred.primary)
            } else {
                None
            };
            current.and_then(|s| s.secondary).or(paired).or_else(|| {
                (0..tracks.len()).filter(|&i| i != primary).min_by_key(|&i| {
                    let next = tracks[i].as_ref();
                    (
                        first.zip(next).is_some_and(|(a, b)| a.name == b.name),
                        next.is_some_and(|l| l.automatic),
                    )
                })
            })
        } else {
            None
        };
        Some(Self { primary, secondary })
    }

    pub fn pick(self, lower: bool, index: usize) -> Self {
        if lower {
            if self.primary == index {
                return Self {
                    primary: self.secondary.unwrap_or(index),
                    secondary: self.secondary.map(|_| index),
                };
            }
            Self { primary: self.primary, secondary: Some(index) }
        } else {
            Self {
                primary: index,
                secondary: self.secondary.map(|i| if i == index { self.primary } else { i }),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    WebVtt,
    Srt,
}

#[derive(Debug)]
pub enum CueTimingError {
    Start,
    End,
    Order,
}

pub struct Cue {
    from: f64,
    start_ms: u64,
    end_ms: u64,
    text: String,
}

impl Cue {
    pub fn new(from: f64, to: f64, text: String) -> Result<Self, CueTimingError> {
        let start_ms = milliseconds(from).ok_or(CueTimingError::Start)?;
        let end_ms = milliseconds(to).ok_or(CueTimingError::End)?;
        if to <= from {
            return Err(CueTimingError::Order);
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        Ok(Self {
            from: if from == 0.0 { 0.0 } else { from },
            start_ms,
            end_ms: end_ms.max(start_ms + 1),
            text,
        })
    }

    /// Reuse the exact validated text and millisecond rounding in native players.
    pub fn into_parts(self) -> (u64, u64, String) {
        (self.start_ms, self.end_ms, self.text)
    }
}

pub fn ordered(mut cues: Vec<Cue>) -> Vec<Cue> {
    cues.retain(|cue| !cue.text.is_empty());
    cues.sort_by(|left, right| left.from.total_cmp(&right.from));
    cues
}

pub fn render(cues: Vec<Cue>, format: TextFormat) -> String {
    let cues = ordered(cues);
    let (mut output, separator) = match format {
        TextFormat::WebVtt => (String::from("WEBVTT\n\n"), '.'),
        TextFormat::Srt => (String::new(), ','),
    };
    for (index, cue) in cues.into_iter().enumerate() {
        if format == TextFormat::Srt {
            output.push_str(&(index + 1).to_string());
            output.push('\n');
        }
        let start = timestamp(cue.start_ms, separator);
        let end = timestamp(cue.end_ms, separator);
        let text = if format == TextFormat::WebVtt {
            cue.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        } else {
            cue.text
        };
        output.push_str(&start);
        output.push_str(" --> ");
        output.push_str(&end);
        output.push('\n');
        output.push_str(&text);
        output.push_str("\n\n");
    }
    output
}

fn milliseconds(seconds: f64) -> Option<u64> {
    let millis = (seconds * 1_000.0).round();
    (seconds >= 0.0 && millis < u64::MAX as f64).then_some(millis as u64)
}

fn timestamp(millis: u64, separator: char) -> String {
    let hours = millis / 3_600_000;
    let minutes = millis / 60_000 % 60;
    let seconds = millis / 1_000 % 60;
    let fraction = millis % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}{separator}{fraction:03}")
}
