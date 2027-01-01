use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use media_core::{
    playback::{
        Buffer, HardwareDecode, HdrOutput, Mode, NORMAL_RATE, Options, OutputOptions, Start,
        VideoOptions, Volume,
    },
    source::{AudioCandidates, LocalMedia, LocalTracks, Media, MediaCandidate, Source},
};
use mobile_client::preferences::Preferences;
use serde::Deserialize;
use url::Url;

const INVALID: &str = "播放地址或参数无效";
const LOCAL_ERROR: &str = "本地缓存文件不可用";

pub(super) struct Request {
    pub media: Source,
    pub options: Options,
    pub title: String,
    pub agent: String,
    pub gain: f64,
    pub muted: bool,
    pub silent_preview: bool,
    pub limit: Option<Duration>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Segment {
    uri: String,
    duration_ms: u64,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Properties {
    video: Vec<String>,
    audio: Vec<String>,
    segments: Vec<Segment>,
    user_agent: Option<String>,
    referer: String,
    title: String,
    live: bool,
    audio_only: bool,
    playing: Option<bool>,
    muted: bool,
    preview: bool,
    auxiliary: bool,
    position_ms: u64,
    limit_ms: u64,
    volume: Option<f32>,
    volume_gain_db: f64,
    speed: Option<f64>,
    audio_delay_ms: i32,
    hardware_decode: String,
    buffer: Option<Buffer>,
}

impl Properties {
    fn tracks(&mut self) -> Result<Source, &'static str> {
        let local = !self.segments.is_empty()
            || self.video.iter().chain(&self.audio).any(|url| url.starts_with("file:"));
        if local {
            if self.live || self.user_agent.is_some() || !self.referer.is_empty() {
                return Err(INVALID);
            }
            let path = |uri: &str| {
                Url::parse(uri)
                    .ok()
                    .filter(|url| url.query().is_none() && url.fragment().is_none())
                    .and_then(|url| url.to_file_path().ok())
                    .ok_or(INVALID)
            };
            let tracks = match (&self.video[..], &self.audio[..], &self.segments[..]) {
                ([], [audio], []) => LocalTracks::Audio(path(audio)?),
                ([video], audio, []) if audio.len() <= 1 => LocalTracks::Video {
                    parts: vec![(path(video)?, 0)],
                    audio: audio.first().map(|url| path(url)).transpose()?,
                },
                ([], [], segments) if (1..=256).contains(&segments.len()) => {
                    let mut total = 0_u64;
                    let mut parts = Vec::with_capacity(segments.len());
                    for segment in segments {
                        total = total.checked_add(segment.duration_ms).ok_or(INVALID)?;
                        if segment.duration_ms == 0 || total > i64::MAX as u64 / 1000 {
                            return Err(INVALID);
                        }
                        parts.push((path(&segment.uri)?, segment.duration_ms));
                    }
                    LocalTracks::Video { parts, audio: None }
                }
                _ => return Err(INVALID),
            };
            return Ok(Source::Local(LocalMedia { tracks, volume: None }));
        }
        if self.video.len() > 4
            || self.audio.len() > 4
            || self.video.iter().chain(&self.audio).any(|url| {
                url.len() > 16384 || url.contains(char::is_control) || app_core::https_url(url).is_none()
            })
        {
            return Err(INVALID);
        }
        if self.video.is_empty() {
            if self.audio.is_empty()
                || !self.audio_only
                || self.live
                || self.preview
                || self.limit_ms > 0
            {
                return Err(INVALID);
            }
            std::mem::swap(&mut self.video, &mut self.audio);
        }
        let mut audio = self.audio.drain(..);
        let audio = audio
            .next()
            .map(|primary| Arc::new(AudioCandidates { primary, backups: audio.collect() }));
        Ok(Source::Online(Media {
            audio_key: None,
            volume: None,
            candidates: self
                .video
                .drain(..)
                .map(|url| MediaCandidate { url, audio: audio.clone() })
                .collect(),
            referer: std::mem::take(&mut self.referer),
            user_agent: self.user_agent.clone(),
        }))
    }
}

impl Request {
    pub fn parse(value: &serde_json::Value) -> Result<Self, String> {
        let mut props = Properties::deserialize(value).map_err(|_| INVALID)?;
        let speed = props.speed.unwrap_or(1.);
        let volume = props.volume.unwrap_or(1.);
        if !(0.25..=4.).contains(&speed)
            || !(0.0..=1.0).contains(&volume)
            || props.live && (props.position_ms != 0 || props.limit_ms != 0 || speed != 1.)
            || props.limit_ms != 0 && props.position_ms >= props.limit_ms
            || props.position_ms > i64::MAX as u64 / 1000
            || props.limit_ms > i64::MAX as u64 / 1000
            || props
                .user_agent
                .as_ref()
                .is_some_and(|s| s.len() > 512 || s.contains(char::is_control))
            || props.referer.len() > 4096
            || props.referer.contains(char::is_control)
        {
            return Err(INVALID.into());
        }
        let mode = if props.live {
            Mode::Live { audio_only: props.audio_only }
        } else {
            Mode::vod(props.video.is_empty() && props.segments.is_empty())
        };
        let silent_preview = props.auxiliary && props.preview && props.muted && props.audio.is_empty();
        let media = props.tracks()?;
        let mut buffer = props.buffer.unwrap_or(if props.live {
            Buffer::LIVE
        } else if props.preview {
            Buffer { mib: 16, seconds: 8 }
        } else {
            Buffer::VOD
        });
        buffer.normalize();
        let mut volume_options = Volume::default();
        volume_options.set_fraction(volume);
        let hardware = match props.hardware_decode.as_str() {
            "software" => HardwareDecode::Off,
            "compatible" => HardwareDecode::AutoCopy,
            _ => HardwareDecode::Auto,
        };
        Ok(Self {
            media,
            title: props.title,
            agent: props.user_agent.unwrap_or_else(|| "GiliGili".into()),
            options: Options {
                mode,
                window_id: 0,
                start: Start {
                    paused: !props.playing.unwrap_or(true),
                    position: (props.position_ms > 0).then(|| Duration::from_millis(props.position_ms)),
                },
                video: VideoOptions {
                    rate: (speed * f64::from(NORMAL_RATE)).round() as u16,
                    ..Default::default()
                },
                output: output(hardware, volume_options, buffer, props.audio_delay_ms),
                target: None,
                mode_switch: false,
                startup_trace: None,
            },
            gain: if props.live {
                0.
            } else {
                props.volume_gain_db.clamp(-96., 12.)
            },
            muted: props.muted,
            silent_preview,
            limit: (props.limit_ms > 0).then(|| Duration::from_millis(props.limit_ms)),
        })
    }

    pub fn file(path: PathBuf, prefs: &Preferences) -> Self {
        Self {
            title: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            media: Source::File(path),
            options: Options {
                window_id: 0,
                mode: Mode::Video,
                start: Start::default(),
                video: VideoOptions { rate: prefs.rate_percent, ..Default::default() },
                output: output(
                    prefs.hardware_decode,
                    prefs.volume(),
                    prefs.vod_buffer,
                    prefs.audio_delay_ms,
                ),
                target: None,
                mode_switch: false,
                startup_trace: None,
            },
            agent: "GiliGili".into(),
            muted: prefs.muted,
            silent_preview: false,
            gain: 0.,
            limit: None,
        }
    }

    pub fn check_files(&mut self) -> Result<(), String> {
        let media = match &mut self.media {
            Source::Online(_) => return Ok(()),
            Source::File(path) => {
                *path = path.canonicalize().map_err(|_| "无法打开本地文件")?;
                return path.is_file().then_some(()).ok_or_else(|| "请选择可播放的文件".into());
            }
            Source::Local(media) => media,
        };
        let root = storage::offline::media_root()?;
        if !root.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err(LOCAL_ERROR.into());
        }
        let validate = |file: &Path| -> Result<(), String> {
            let mut current = root.clone();
            for part in file.strip_prefix(&root).map_err(|_| LOCAL_ERROR)?.components() {
                let Component::Normal(name) = part else {
                    return Err(LOCAL_ERROR.into());
                };
                current.push(name);
                if !current.symlink_metadata().is_ok_and(|meta| !meta.is_symlink()) {
                    return Err(LOCAL_ERROR.into());
                }
            }
            current.is_file().then_some(()).ok_or_else(|| LOCAL_ERROR.into())
        };
        match &media.tracks {
            LocalTracks::Audio(path) => validate(path),
            LocalTracks::Video { parts, audio } => {
                for file in parts.iter().map(|(file, _)| file).chain(audio) {
                    validate(file)?;
                }
                Ok(())
            }
        }
    }
}

fn output(
    hardware: HardwareDecode,
    volume: Volume,
    buffer: Buffer,
    audio_delay_ms: i32,
) -> OutputOptions {
    OutputOptions {
        hardware,
        volume,
        buffer,
        audio_delay_ms,
        hardware_frames: None,
        render_precision: Default::default(),
        super_resolution: Default::default(),
        hdr: HdrOutput::Off,
        interpolation: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn split_streams_keep_audio_fallbacks_session_limits_and_tuning() -> Result<(), String> {
        let request = Request::parse(&json!({
            "video": ["https://example.com/video", "https://example.org/video"],
            "audio": ["https://example.com/audio", "https://example.org/audio"],
            "playing": false, "speed": 1.25, "muted": true, "volume": 0.42,
            "positionMs": 5000, "limitMs": 30000, "volumeGainDb": -5,
            "audioDelayMs": -125, "buffer": {"mib": 64, "seconds": 30}
        }))?;
        let Source::Online(media) = request.media else {
            return Err("预期在线源".into());
        };
        assert_eq!(media.candidates.len(), 2);
        for candidate in media.candidates {
            let audio = candidate.audio.ok_or("缺少音轨")?;
            assert_eq!(audio.primary, "https://example.com/audio");
            assert_eq!(audio.backups, ["https://example.org/audio"]);
        }
        assert!(request.muted && request.options.start.paused);
        assert_eq!(request.options.start.position, Some(Duration::from_secs(5)));
        assert_eq!(request.limit, Some(Duration::from_secs(30)));
        assert_eq!(request.options.output.volume.level, 42);
        assert_eq!(request.options.output.audio_delay_ms, -125);
        assert_eq!(request.options.video.rate, 125);
        assert_eq!(request.options.output.buffer, Buffer { mib: 64, seconds: 30 });
        assert_eq!(request.gain, -5.);
        Ok(())
    }

    #[test]
    fn preview_uses_bounded_demuxer_buffer() -> Result<(), String> {
        let request = Request::parse(&json!({
            "video": ["https://example.com/video"],
            "preview": true,
            "limitMs": 30000,
            "muted": true
        }))?;
        assert_eq!(request.options.output.buffer, Buffer { mib: 16, seconds: 8 });
        assert!(!request.silent_preview);

        let silent = Request::parse(&json!({
            "video": ["https://example.com/video"],
            "preview": true,
            "auxiliary": true,
            "muted": true
        }))?;
        assert!(silent.silent_preview);

        let with_audio = Request::parse(&json!({
            "video": ["https://example.com/video"],
            "audio": ["https://example.com/audio"],
            "preview": true,
            "auxiliary": true,
            "muted": true
        }))?;
        assert!(!with_audio.silent_preview);

        let unmuted = Request::parse(&json!({
            "video": ["https://example.com/video"],
            "preview": true,
            "auxiliary": true,
            "muted": false
        }))?;
        assert!(!unmuted.silent_preview);
        Ok(())
    }

    #[test]
    fn rejects_mixed_local_and_online_tracks_and_unsupported_access() {
        for data in [
            json!({"video":["https://example.com/video"], "audio":["file:///tmp/audio"]}),
            json!({"video":["file:///tmp/video"], "userAgent":"GiliGili"}),
            json!({"video":["https://example.com/video"], "positionMs": 101, "limitMs":100}),
            json!({"video":["https://example.com/video"], "live":true, "speed":1.25}),
            json!({"audio":["https://example.com/audio"], "audioOnly":true, "preview":true}),
            json!({"segments":[{"uri":"file:///tmp/part", "durationMs":0}]}),
        ] {
            assert!(Request::parse(&data).is_err());
        }
    }
}
