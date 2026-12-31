use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use media_core::playback::{CdnEndpoint, Command, Phase, PlaybackInfo, Status, Volume, stream::RouteTrack};
use mobile_client::preferences::Preferences;
use serde_json::{Value, json};
use url::Url;
use ui_model::export;

use super::Events;
use crate::{
    bridge,
    output::Wake,
    video::{Frame, Player},
};

fn ms(seconds: f64) -> u64 {
    (seconds * 1000.).round() as u64
}

fn skip_ms(source: &Value) -> u64 {
    source["skipSeconds"]
        .as_u64()
        .filter(|n| (1..=60).contains(n))
        .unwrap_or_else(|| u64::from(Preferences::default().skip_seconds))
        * 1000
}

struct Routes {
    video: Vec<u64>,
    audio: Vec<u64>,
}

impl Routes {
    fn from_source(source: &Value) -> Self {
        let tracks = |key: &str| {
            source[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| Url::parse(item.as_str()?).ok())
                .map(|url| Self::key(&url[..url::Position::AfterPath]))
                .collect()
        };
        Self { video: tracks("video"), audio: tracks("audio") }
    }

    fn key(path: &str) -> u64 {
        let mut hash = DefaultHasher::new();
        path.hash(&mut hash);
        hash.finish()
    }

    fn index(&self, info: Option<&PlaybackInfo>) -> Option<u32> {
        let info = info?;
        let locate = |routes: &[u64], endpoint: Option<&CdnEndpoint>| {
            let key = Self::key(&endpoint?.url);
            let mut matches = routes.iter().enumerate().filter(|(_, route)| **route == key);
            let (index, _) = matches.next()?;
            matches.next().is_none().then_some(index)
        };
        if self.video.is_empty() {
            return Some(locate(&self.audio, info.audio_cdn.as_ref())? as u32);
        }
        let video = if self.audio.is_empty() {
            info.video_cdn.as_ref().or(info.audio_cdn.as_ref())
        } else {
            info.video_cdn.as_ref()
        };
        let video = locate(&self.video, video)?;
        let audio = if self.audio.is_empty() {
            0
        } else {
            locate(&self.audio, info.audio_cdn.as_ref())?
        };
        Some((video * self.audio.len().max(1) + audio) as u32)
    }
}

#[derive(Default)]
struct Clock {
    start: u64,
    expected: u64,
    limit: u64,
    live: bool,
    pending_seek: Option<(u64, u64)>,
}

impl Clock {
    fn duration(&self, status: &Status) -> u64 {
        if self.live {
            return 0;
        }
        let known = ms(status.duration);
        let duration = if known == 0 { self.expected } else { known };
        if self.limit == 0 {
            duration
        } else if duration == 0 {
            self.limit
        } else {
            self.limit.min(duration)
        }
    }

    fn clamp(&self, status: &Status, position: u64) -> u64 {
        match self.duration(status) {
            0 => position,
            duration => position.min(duration),
        }
    }

    fn position(&self, status: &Status) -> u64 {
        let position = match status.phase {
            Phase::Loading if status.confirmed_position.is_none() => self.start,
            Phase::Ended if self.duration(status) > 0 => self.duration(status),
            _ => ms(status.position),
        };
        self.clamp(status, position)
    }

    fn target(&self, status: &Status) -> u64 {
        self.pending_seek
            .map_or_else(|| self.position(status), |(_, ms)| self.clamp(status, ms))
    }

    fn observe(&mut self, previous: &Status, status: &mut Status) {
        if status.confirmed_position.is_some()
            && self
                .pending_seek
                .is_some_and(|(revision, _)| revision == status.seek_revision)
        {
            self.pending_seek = None;
        }
        if matches!(status.phase, Phase::Failed(_)) {
            status.position = self.target(previous) as f64 / 1000.;
            status.duration = self.duration(previous) as f64 / 1000.;
        }
    }
}

pub(super) struct Playback {
    pub id: i64,
    pub player: Player,
    pub frame: Option<Frame>,
    clock: Clock,
    status: Status,
    audio_only: bool,
    started: Instant,
    emitted: Instant,
    first_frame: Option<u64>,
    frames: u64,
    step: u64,
    routes: Routes,
    rate: f64,
    requested: bool,
    capture: Option<thread::JoinHandle<()>>,
}

impl Playback {
    pub fn open(
        id: i64,
        value: &Value,
        size: [u32; 2],
        kitty: bool,
        wake: Wake,
    ) -> Result<Self, String> {
        let started = Instant::now();
        let rate = value["speed"].as_f64().unwrap_or(1.);
        Ok(Self {
            id,
            player: Player::from_json(value, size, kitty, wake)?,
            frame: None,
            clock: Clock {
                start: value["positionMs"].as_u64().unwrap_or_default(),
                expected: value["expectedMs"].as_u64().unwrap_or_default(),
                limit: value["limitMs"].as_u64().unwrap_or_default(),
                live: value["live"] == true,
                pending_seek: None,
            },
            status: Status { speed: rate, ..Default::default() },
            audio_only: value["audioOnly"] == true,
            started,
            emitted: started,
            first_frame: None,
            frames: 0,
            step: skip_ms(value),
            routes: Routes::from_source(value),
            rate,
            requested: value["playing"] != false,
            capture: None,
        })
    }

    pub fn state(&self) -> (&Phase, bool) {
        (&self.status.phase, self.requested)
    }

    pub fn poll(&mut self, events: &Events) -> bool {
        let mut next_frame = false;
        let mut report = false;
        while let Some(update) = self.player.poll() {
            if let Some(frame) = update.frame {
                next_frame = true;
                self.frames += 1;
                if self.frame.is_none() {
                    self.first_frame = Some(self.started.elapsed().as_millis() as u64);
                    report = true;
                }
                if frame.caption != self.frame.as_ref().and_then(|f| f.caption) {
                    let bounds =
                        frame.caption.map_or_else(|| json!({"id": self.id}), |rect| json!(rect));
                    events.emit("captionBounds", bounds);
                }
                self.frame = Some(frame);
            }
            if let Some(mut status) = update.status {
                report |= self.status.phase != status.phase
                    || self.status.seek_revision != status.seek_revision
                    || self.status.speed != status.speed
                    || self.status.display_size != status.display_size
                    || self.emitted.elapsed()
                        >= Duration::from_millis(if self.clock.live { 1000 } else { 200 });
                self.clock.observe(&self.status, &mut status);
                self.status = status;
            }
        }
        if report {
            self.emitted = Instant::now();
            events.emit("status", self.report());
            if matches!(self.status.phase, Phase::Failed(_)) {
                events.emit("error", json!({"id": self.id}));
            }
        }
        next_frame
    }

    fn dropped(&self) -> u64 {
        let stats = &self.status.stats;
        stats
            .decoder_dropped_frames
            .unwrap_or_default()
            .saturating_add(stats.output_dropped_frames.unwrap_or_default())
    }

    fn report(&self) -> Value {
        let s = &self.status;
        let phase = match s.phase {
            Phase::Loading => "loading",
            Phase::Playing => "ready",
            Phase::Paused => "paused",
            Phase::Buffering => "buffering",
            Phase::Ended => "ended",
            Phase::Failed(_) => "error",
        };
        let error = if let Phase::Failed(message) = &s.phase {
            Some(message)
        } else {
            None
        };
        let buffered = s.stats.buffer_end_seconds.map(ms).unwrap_or_else(|| {
            self.clock
                .position(s)
                .saturating_add(ms(s.stats.buffer_seconds.unwrap_or_default()))
        });
        let [width, height] = s.display_size.unwrap_or_default();
        let decoder = s
            .info
            .as_ref()
            .and_then(|info| info.video.as_ref())
            .and_then(|video| video.decoder.as_deref())
            .unwrap_or_default();
        let position = self.clock.position(s);
        let duration = self.clock.duration(s);
        json!({
            "id": self.id, "phase": phase, "state": phase, "foreground": true,
            "candidate": self.routes.index(s.info.as_deref()).unwrap_or(u32::MAX),
            "requested": self.requested, "playing": s.phase == Phase::Playing,
            "positionMs": position, "durationMs": duration, "bufferedMs": self.clock.clamp(s, buffered),
            "confirmedPositionMs": self
                .clock
                .pending_seek
                .is_none()
                .then_some(s.confirmed_position)
                .flatten()
                .map(|position| position.as_millis()),
            "speed": if s.speed > 0. { s.speed } else { self.rate },
            "firstFrame": self.first_frame.is_some(), "firstFrameMs": self.first_frame.unwrap_or_default(),
            "audioReady": self.audio_only && matches!(s.phase, Phase::Playing | Phase::Paused),
            "width": width, "height": height, "pixelRatio": 1., "decoder": decoder,
            "renderedFrames": self.frames, "droppedFrames": self.dropped(),
            "error": error, "errorCategory": if s.exhausted_routes.is_some() { "io" } else { "" },
            "videoFailure": s.exhausted_routes.is_some_and(|v| v.track == RouteTrack::Video)
        })
    }

    fn statistics(&self, request: &Value) -> Value {
        use media_core::playback::{DynamicRange, HardwareDecoder};

        let s = &self.status;
        let video = s.info.as_ref().and_then(|info| info.video.as_ref());
        let audio = s.info.as_ref().and_then(|info| info.audio.as_ref());
        let [width, height] = video.and_then(|v| v.resolution).or(s.display_size).unwrap_or_default();
        let decoder_kind =
            video
                .and_then(|v| v.hardware_decoder.as_ref())
                .map(|decoder| match decoder {
                    HardwareDecoder::Hardware(_) => "hardware",
                    HardwareDecoder::Software => "software",
                });
        let range = video.and_then(|v| v.color.dynamic_range).map(|kind| match kind {
            DynamicRange::Sdr => "sdr",
            DynamicRange::Hlg => "hlg",
            DynamicRange::Hdr10 | DynamicRange::Pq => "pq",
            DynamicRange::DolbyVision { .. } => "dv",
        });
        json!({
            "candidate": self.routes.index(s.info.as_deref()),
            "id": self.id, "request": request, "width": width, "height": height,
            "decoder": video.and_then(|v| v.decoder.as_deref()), "decoderKind": decoder_kind,
            "videoCodec": video.and_then(|v| v.codec.as_deref()),
            "audioCodec": audio.and_then(|a| a.codec.as_deref()),
            "videoBitrate": s.stats.video_bitrate, "audioBitrate": s.stats.audio_bitrate,
            "sourceFps": video.and_then(|v| v.source_fps), "range": range,
            "primaries": video.and_then(|v| v.color.primaries.as_deref()),
            "bitDepth": video.and_then(|v| v.color.bit_depth),
            "sampleRate": audio.and_then(|a| a.sample_rate), "channels": audio.and_then(|a| a.channel_count),
            "firstFrameMs": self.first_frame, "renderedFrames": self.frames, "droppedFrames": self.dropped(),
            "bufferMs": s.stats.buffer_seconds.map(ms)
        })
    }

    pub fn command(&mut self, events: &Events, name: &str, value: &Value) -> bool {
        let ended = self.status.phase == Phase::Ended;
        match name {
            "toggle" | "play" | "pause" => {
                self.requested = name == "play"
                    || (name == "toggle" && !self.player.resuming() && (ended || !self.requested));
                let revision = self.player.seek_revision();
                self.player.set_playing(&self.status, self.requested);
                if self.player.seek_revision() != revision {
                    self.clock.pending_seek = Some((self.player.seek_revision(), 0));
                }
            }
            "seek" | "forward" | "rewind" if !self.clock.live => {
                let position = self.clock.target(&self.status);
                let target = match name {
                    "forward" => position.saturating_add(self.step),
                    "rewind" => position.saturating_sub(self.step),
                    _ => match value.as_u64() {
                        Some(ms) => ms,
                        None => return false,
                    },
                };
                let target = self.clock.clamp(&self.status, target);
                let revision = self.player.seek(target as f64 / 1000.);
                self.clock.pending_seek = Some((revision, target));
            }
            "rate" | "hold" if !self.clock.live => {
                let Some(mut rate) = value.as_f64() else {
                    return false;
                };
                if name == "hold" && rate == 0. {
                    rate = self.rate;
                }
                if !(0.25..=4.).contains(&rate) {
                    return false;
                }
                if name == "rate" {
                    self.rate = rate;
                }
                self.player.send(Command::SetSpeed(rate));
            }
            "mute" if value.is_boolean() => self.player.set_muted(value == true),
            "volume" if value.is_number() => {
                let level = Volume::default().set_fraction(value.as_f64().unwrap_or_default() as f32);
                self.player.send(Command::SetVolume(level));
            }
            "audioDelayMs" => {
                let Some(delay) = value.as_i64().and_then(|n| n.try_into().ok()) else {
                    return false;
                };
                self.player.send(Command::SetAudioDelay(delay));
            }
            "previous" | "next" => events.emit("skip", json!({"id": self.id, "direction": name})),
            "statistics" => events.emit("statistics", self.statistics(value)),
            "captureFrame" if value["id"] == self.id => self.capture(events, value),
            _ => return false,
        }
        true
    }

    fn capture(&mut self, events: &Events, value: &Value) {
        let id = self.id;
        if let Some(frame) = self.frame.as_ref()
            && self.capture.as_ref().is_none_or(|task| task.is_finished())
        {
            let host = events.clone();
            let [width, height] = [frame.width, frame.height];
            let pixels = frame.rgb.to_vec();
            let title = value["title"].as_str().map(str::to_owned);
            let position = Duration::from_millis(self.clock.position(&self.status));
            self.capture = thread::Builder::new()
                .name("tui-screenshot".into())
                .spawn(move || {
                    let context = export::ScreenshotContext {
                        title: title.as_deref(),
                        position: Some(position),
                        ..Default::default()
                    };
                    let name = export::render_screenshot_stem(
                        export::ScreenshotPrefs::DEFAULT_TEMPLATE,
                        &context,
                        export::now(),
                    );
                    let path = save_screenshot(&name, width, height, &pixels);
                    let message = path
                        .as_ref()
                        .map(|file| format!("截图已保存至 {}", file.display()))
                        .ok();
                    host.emit("screenshot", json!({"id": id, "ok": path.is_ok(), "message": message}));
                })
                .ok();
            if self.capture.is_some() {
                return;
            }
        }
        events.emit("screenshot", json!({"id": id, "ok": false}));
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        if let Some(handle) = self.capture.take() {
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                bridge::track_exit_worker(handle);
            }
        }
    }
}

fn save_screenshot(name: &str, width: u32, height: u32, pixels: &[u8]) -> io::Result<PathBuf> {
    let dir = dirs::picture_dir()
        .or_else(|| dirs::home_dir().map(|dir| dir.join("Pictures")))
        .ok_or_else(|| io::Error::other("未找到图片目录"))?
        .join("GiliGili");
    fs::create_dir_all(&dir)?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(pixels, width, height, ExtendedColorType::Rgb8)
        .map_err(io::Error::other)?;
    bridge::save(&dir, name, "png", png.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_uses_host_seconds_with_mobile_defaults() {
        assert_eq!(skip_ms(&json!({"skipSeconds": 15})), 15_000);
        for invalid in [json!(0), json!(61), json!(null), json!(-1)] {
            assert_eq!(skip_ms(&json!({"skipSeconds": invalid})), 10_000);
        }
    }

    #[test]
    fn report_uses_the_active_video_and_audio_pair() {
        let source = json!({
            "video": ["https://video.test/a", "https://video.test/b?ephemeral=1"],
            "audio": ["https://audio.test/a", "https://audio.test/b", "https://audio.test/c"]
        });
        let routes = Routes::from_source(&source);
        let mut info = PlaybackInfo {
            video_cdn: Some(CdnEndpoint {
                host: "video.test".into(),
                url: "https://video.test/b".into(),
            }),
            audio_cdn: Some(CdnEndpoint {
                host: "audio.test".into(),
                url: "https://audio.test/c".into(),
            }),
            ..Default::default()
        };
        assert_eq!(routes.index(Some(&info)), Some(5));
        assert_eq!(
            Routes::from_source(&json!({"video":source["video"]})).index(Some(&info)),
            Some(1)
        );
        info.video_cdn = None;
        assert_eq!(routes.index(Some(&info)), None);
        assert_eq!(
            Routes::from_source(&json!({"audio":source["audio"]})).index(Some(&info)),
            Some(2)
        );
        let ambiguous = Routes::from_source(
            &json!({"audio": ["https://audio.test/c?i=1", "https://audio.test/c?i=2"]}),
        );
        assert_eq!(ambiguous.index(Some(&info)), None);
    }

    #[test]
    fn preview_limits_seeks_and_reported_progress_before_and_after_metadata() {
        let clock = Clock {
            expected: 60_000,
            limit: 15_000,
            start: 3_000,
            live: false,
            pending_seek: None,
        };
        let mut s = Status::default();
        assert_eq!(clock.duration(&s), 15_000);
        assert_eq!(clock.position(&s), 3_000);
        assert_eq!(clock.clamp(&s, 50_000), 15_000);
        s.phase = Phase::Playing;
        s.position = 15.1;
        s.duration = 60.;
        assert_eq!(clock.position(&s), 15_000);
        s.duration = 14.5;
        s.phase = Phase::Ended;
        assert_eq!(clock.position(&s), 14_500);
        assert_eq!(clock.duration(&s), 14_500);
    }

    #[test]
    fn failed_seek_uses_latest_target_until_the_matching_position_is_confirmed() {
        let mut clock = Clock {
            start: 30_000,
            pending_seek: Some((1, 2_800_000)),
            ..Default::default()
        };
        let loading = Status::default();
        clock.pending_seek = Some((2, clock.target(&loading) + 10_000));
        let mut stale = Status {
            phase: Phase::Paused,
            seek_revision: 1,
            position: 2800.,
            confirmed_position: Some(Duration::from_secs(2800)),
            ..Default::default()
        };
        clock.observe(&loading, &mut stale);
        assert_eq!(clock.target(&stale), 2_810_000);
        let mut buffering = Status { seek_revision: 2, ..Default::default() };
        clock.observe(&stale, &mut buffering);
        let mut failed = RouteTrack::Video.failure(false);
        clock.observe(&buffering, &mut failed);
        assert_eq!(clock.position(&failed), 2_810_000);
        assert!(failed.confirmed_position.is_none());
        assert_eq!(failed.exhausted_routes.unwrap().track, RouteTrack::Video);

        let mut playing = Status {
            phase: Phase::Playing,
            seek_revision: 2,
            position: 2811.,
            confirmed_position: Some(Duration::from_secs(2811)),
            ..Default::default()
        };
        clock.observe(&buffering, &mut playing);
        clock.observe(&playing, &mut failed);
        assert_eq!(clock.position(&failed), 2_811_000);
    }

    #[test]
    fn replay_failure_does_not_resume_at_the_previous_end() {
        let mut clock = Clock { pending_seek: Some((2, 0)), ..Default::default() };
        let mut ended = Status {
            phase: Phase::Ended,
            seek_revision: 1,
            duration: 90.,
            confirmed_position: Some(Duration::from_secs(90)),
            ..Default::default()
        };
        clock.observe(&Status::default(), &mut ended);
        let mut failed = RouteTrack::Audio.failure(true);
        clock.observe(&ended, &mut failed);
        assert_eq!(clock.position(&failed), 0);
        assert_eq!(clock.duration(&failed), 90_000);
        assert!(failed.exhausted_routes.unwrap().paused);
    }

    #[test]
    fn unknown_duration_does_not_prevent_seeking_to_resume_position() {
        let s = Status::default();
        let clock = Clock { start: 35_000, ..Default::default() };
        assert_eq!(clock.position(&s), 35_000);
        assert_eq!(clock.clamp(&s, 40_000), 40_000);
    }
}
