mod routes;
mod selection;

use routes::{Routes, candidates};
use selection::Plan;
pub(crate) use selection::Stalls;
pub use selection::{Choice, Choices, Recovery};

use media_core::time::Instant;
use std::time::Duration;

use app_core::{
    Application, RequestError,
    segments::Clips,
    streams::{
        AudioQualityPreference, AudioTranslation, Codec, PlaybackAccess, StreamCatalog,
        TranslationLanguage, VideoQuality, VideoQualityFilter, VideoQualityPreference,
    },
};

use media_core::source::{LocalMedia, LocalTracks, TrackVolume};
use serde::Serialize;
use ui_model::format::{playable_video_qualities_filtered, video_label};
#[cfg(not(target_arch = "wasm32"))]
use url::Url;

use crate::catalog;

#[derive(Clone, PartialEq)]
pub struct StreamOptions {
    pub video: VideoQualityPreference,
    pub audio: AudioQualityPreference,
    pub codecs: Vec<Codec>,
    pub filter: VideoQualityFilter,
}

pub struct Playback {
    clip: catalog::Clip,
    catalog: StreamCatalog,
    segments: Clips,
    app: Application,
    plan: Plan,
    interactive: bool,
    codecs: Vec<Codec>,
    routes: Routes,
    video_host: Option<String>,
    audio_host: Option<String>,
    bandwidth: app_core::offline::OnlinePlayback,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    uri: String,
    duration_ms: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupVideo {
    url: String,
    codec: Codec,
    #[serde(flatten)]
    intro: Option<StartupIntro>,
    target: app_core::streams::DashIndex,
    #[serde(skip_serializing_if = "Option::is_none")]
    aac_index: Option<app_core::streams::DashRange>,
    target_bps: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    routes: Option<StartupRoutes>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StartupRoutes {
    delay_ms: u64,
    video: Option<usize>,
    audio: Option<usize>,
    intro: Option<String>,
}

fn mirror(primary: &str, candidate: &str) -> bool {
    let (Ok(primary), Ok(backup)) = (url::Url::parse(primary), url::Url::parse(candidate)) else {
        return false;
    };
    routes::acceptable(candidate) && app_core::streams::startup_alternative(&primary, &backup)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StartupIntro {
    initial: app_core::streams::DashIndex,
    initial_bps: i32,
}

impl StartupVideo {
    fn select(
        app: &Application,
        catalog: &StreamCatalog,
        tracks: app_core::streams::Selection,
        selected_url: &str,
        video_host: Option<&str>,
        audio_host: Option<&str>,
        filter: VideoQualityFilter,
    ) -> Option<Self> {
        let start = catalog.dash_startup_selection_filtered(tracks, &filter)?;
        let target = &catalog.video[tracks.video];
        let codec = target.codec?;
        let selected = target.manifest_for(selected_url);
        let audio = catalog.selected_audio(tracks);
        let aac_index = audio
            .filter(|audio| {
                audio
                    .key
                    .as_ref()
                    .is_some_and(|key| key.codec == "mp4a.40.2")
            })
            .and_then(|audio| audio.dash_index);
        if start == tracks {
            if audio.is_some() && aac_index.is_none() {
                return None;
            }
            let mut startup = Self::direct(selected_url.to_owned(), codec, selected)?;
            startup.aac_index = aac_index;
            return Some(startup);
        }
        let media = app.vod_media_with_hosts(catalog, start, video_host, audio_host, false);
        let url = media
            .candidates
            .into_iter()
            .map(|c| c.url)
            .find(|url| routes::acceptable(url))?;
        let first = catalog.video[start.video].manifest_for(&url);
        let mut startup = StartupVideo::pair(url, codec, first, selected)?;
        startup.aac_index = aac_index;
        Some(startup)
    }

    fn direct(
        url: String,
        codec: Codec,
        selected: app_core::streams::VideoManifest,
    ) -> Option<Self> {
        Some(Self {
            url,
            codec,
            intro: None,
            routes: None,
            target: selected.dash?,
            aac_index: None,
            target_bps: i32::try_from(selected.bitrate_bps?.get()).ok()?,
        })
    }

    fn pair(
        url: String,
        codec: Codec,
        first: app_core::streams::VideoManifest,
        selected: app_core::streams::VideoManifest,
    ) -> Option<Self> {
        let mut startup = Self::direct(url, codec, selected)?;
        let initial = first.dash?;
        let initial_bps = i32::try_from(first.bitrate_bps?.get()).ok()?;
        if initial_bps >= startup.target_bps || !initial.can_switch_to(startup.target) {
            return None;
        }
        startup.intro = Some(StartupIntro {
            initial,
            initial_bps,
        });
        Some(startup)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preload {
    video: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<String>,
    referer: String,
    #[serde(skip)]
    pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    startup: Option<StartupVideo>,
    position_ms: u64,
    read_ahead_seconds: u64,
}

pub(crate) enum PreloadStart {
    Feed(Option<Duration>),
    Next(Option<Choices>),
}

impl Preload {
    pub(crate) fn select(
        app: &Application,
        catalog: &StreamCatalog,
        options: StreamOptions,
        start: PreloadStart,
    ) -> Option<Self> {
        let (resume, restored) = match start {
            PreloadStart::Feed(resume) => (resume.or(catalog.resume_position), None),
            PreloadStart::Next(choices) => (None, choices),
        };
        if catalog.access != PlaybackAccess::Full || restored.is_some_and(Choices::audio_only) {
            return None;
        }
        if !catalog.has_video_filtered(&options.filter) {
            return None;
        }
        let initial = catalog.default_selection_filtered(
            options.video,
            options.audio,
            &options.codecs,
            &options.filter,
        );
        let tracks = Plan::new(
            catalog,
            initial,
            &options.codecs,
            options.video,
            restored,
            options.filter,
        )
        .tracks;
        let track = catalog.video.get(tracks.video)?;
        if !track.separate_audio || !options.codecs.contains(&track.codec?) {
            return None;
        }
        let media = app.vod_media(catalog, tracks, None, false);
        let first = media
            .candidates
            .into_iter()
            .find(|c| routes::acceptable(&c.url))?;
        let startup = if cfg!(target_os = "ios")
            || matches!(start, PreloadStart::Next(_))
                && VideoQuality::from_code(track.quality)
                    .is_some_and(VideoQuality::supports_direct_dash_start)
        {
            None
        } else {
            Some(StartupVideo::select(
                app,
                catalog,
                tracks,
                &first.url,
                None,
                None,
                options.filter,
            )?)
        };
        Self::from_candidate(
            first,
            media.referer,
            media.user_agent,
            startup,
            resume,
            !catalog.audio.is_empty(),
        )
    }

    fn from_candidate(
        first: media_core::source::MediaCandidate,
        referer: String,
        user_agent: Option<String>,
        startup: Option<StartupVideo>,
        resume: Option<Duration>,
        has_audio_tracks: bool,
    ) -> Option<Self> {
        let audio = match first.audio {
            Some(audio) => Some(
                std::iter::once(&audio.primary)
                    .chain(&audio.backups)
                    .find(|url| routes::acceptable(url))?
                    .clone(),
            ),
            None if !has_audio_tracks => None,
            None => return None,
        };
        let position_ms = resume
            .and_then(app_core::history::resumable_position)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .ok()?;
        Some(Self {
            video: first.url,
            audio,
            referer,
            user_agent,
            startup,
            position_ms,
            read_ahead_seconds: media_core::playback::Buffer::STARTUP_READ_AHEAD.as_secs(),
        })
    }
}

#[derive(Clone)]
pub struct Source {
    pub startup: Option<StartupVideo>,
    pub segments: Vec<Segment>,
    pub video: Vec<String>,
    pub audio: Vec<String>,
    pub referer: String,
    pub user_agent: Option<String>,
    pub quality: String,
    volume: Option<TrackVolume>,
    pub access: PlaybackAccess,
    pub position: Duration,
    pub hdr: bool,
    pub source_height: Option<u32>,
    pub source_fps: Option<f64>,
}

impl Source {
    pub fn mode(&self) -> media_core::playback::Mode {
        media_core::playback::Mode::vod(
            self.video.is_empty() && self.segments.is_empty() && !self.audio.is_empty(),
        )
    }

    pub fn volume_gain(&self, balance: bool) -> f64 {
        self.volume
            .as_ref()
            .filter(|_| balance)
            .map_or(0., TrackVolume::gain)
    }

    pub fn local(media: LocalMedia, position: Duration) -> Result<Self, RequestError> {
        let LocalMedia { tracks, volume } = media;
        let invalid = || RequestError::Unavailable("本地媒体轨道不可用。".into());
        let (parts, audio, audio_only) = match tracks {
            LocalTracks::Video { parts, audio } => (parts, audio, false),
            LocalTracks::Audio(path) => (Vec::new(), Some(path), true),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let uri = |path: std::path::PathBuf| {
            Url::from_file_path(path)
                .map(String::from)
                .map_err(|_| invalid())
        };
        #[cfg(target_arch = "wasm32")]
        let uri = |_path: std::path::PathBuf| -> Result<String, RequestError> { Err(invalid()) };
        let mut segments = Vec::new();
        let mut video = Vec::new();
        match parts.len() {
            0 if audio_only => {}
            1 => {
                if let Some((path, _)) = parts.into_iter().next() {
                    video.push(uri(path)?);
                }
            }
            2..=256 if audio.is_none() => {
                for (path, duration_ms) in parts {
                    if duration_ms == 0 {
                        return Err(invalid());
                    }
                    segments.push(Segment {
                        uri: uri(path)?,
                        duration_ms,
                    });
                }
            }
            _ => return Err(invalid()),
        }
        Ok(Self {
            video,
            segments,
            audio: audio.map(uri).transpose()?.into_iter().collect(),
            quality: if audio_only { "仅音频" } else { "离线" }.into(),
            referer: String::new(),
            user_agent: None,
            volume,
            access: PlaybackAccess::Full,
            position,
            hdr: false,
            source_height: None,
            source_fps: None,
            startup: None,
        })
    }
}

impl Playback {
    pub fn open(
        app: &Application,
        detail: &catalog::Detail,
        clip: impl Into<catalog::Clip>,
        options: StreamOptions,
        restored: Option<Choices>,
    ) -> Result<Self, RequestError> {
        let StreamOptions {
            video,
            audio,
            codecs,
            filter,
        } = options;
        let bandwidth = app.online_playback();
        let clip = clip.into().resolve(app, detail)?;
        let mut catalog = detail.stream_catalog(app, &clip)?;
        catalog
            .video
            .retain(|track| track.codec.is_none_or(|c| codecs.contains(&c)));
        let selected = catalog::selection(&catalog, video, audio, &codecs, filter)?;
        let mut plan = Plan::new(&catalog, selected, &codecs, video, restored, filter);
        let interactive = detail.video.interactive || clip.scene().is_some();
        if interactive {
            plan.audio_only = false;
        }
        let mut segments = Clips::default();
        if !interactive && !catalog.access.is_limited() {
            segments.pgc = std::mem::take(&mut catalog.pgc_segments);
        }
        Ok(Self {
            clip,
            segments,
            app: app.clone(),
            plan,
            interactive,
            catalog,
            codecs,
            routes: Routes::default(),
            video_host: None,
            audio_host: None,
            bandwidth,
        })
    }

    pub fn fetch_translation(
        app: &Application,
        detail: &catalog::Detail,
        clip: &catalog::Clip,
        translation: AudioTranslation,
    ) -> Result<StreamCatalog, RequestError> {
        detail.stream_catalog_with_translation(app, clip, Some(translation))
    }

    pub fn is_limited(&self) -> bool {
        self.catalog.access.is_limited()
    }

    pub fn current_video_quality(&self) -> Option<u32> {
        self.catalog
            .video
            .get(self.plan.tracks.video)
            .map(|track| track.quality)
    }

    pub fn video_routes(&self) -> Vec<String> {
        self.catalog.cdn_hosts(self.plan.tracks)
    }

    pub fn audio_routes(&self) -> Vec<String> {
        self.catalog.audio_cdn_hosts(self.plan.tracks)
    }

    pub fn video_route(&self) -> Option<&str> {
        self.video_host.as_deref()
    }

    pub fn audio_route(&self) -> Option<&str> {
        self.audio_host.as_deref()
    }

    pub fn set_video_route(
        &mut self,
        host: Option<String>,
        position: Duration,
    ) -> Result<Option<Source>, RequestError> {
        if self.video_host == host {
            return Ok(None);
        }
        let previous = std::mem::replace(&mut self.video_host, host);
        match self.apply(self.plan, position) {
            Ok(source) => Ok(Some(source)),
            Err(error) => {
                self.video_host = previous;
                Err(error)
            }
        }
    }

    pub fn set_audio_route(
        &mut self,
        host: Option<String>,
        position: Duration,
    ) -> Result<Option<Source>, RequestError> {
        if self.audio_host == host {
            return Ok(None);
        }
        let previous = std::mem::replace(&mut self.audio_host, host);
        match self.apply(self.plan, position) {
            Ok(source) => Ok(Some(source)),
            Err(error) => {
                self.audio_host = previous;
                Err(error)
            }
        }
    }

    pub fn has_translations(&self) -> bool {
        !self.catalog.translations.is_empty()
    }

    pub fn translations(&self) -> &[TranslationLanguage] {
        &self.catalog.translations
    }

    pub fn translation(&self) -> &AudioTranslation {
        &self.catalog.translation
    }

    pub fn apply_translation(
        &mut self,
        mut catalog: StreamCatalog,
        position: Duration,
    ) -> Result<Source, RequestError> {
        let moved_translations = catalog.translations.is_empty();
        if moved_translations {
            catalog.translations = std::mem::take(&mut self.catalog.translations);
        }
        catalog
            .video
            .retain(|track| track.codec.is_none_or(|c| self.codecs.contains(&c)));
        let selected = match catalog::selection(
            &catalog,
            VideoQualityPreference::Automatic,
            AudioQualityPreference::Automatic,
            &self.codecs,
            self.plan.filter,
        ) {
            Ok(selected) => selected,
            Err(error) => {
                if moved_translations {
                    self.catalog.translations = catalog.translations;
                }
                return Err(error);
            }
        };
        let saved = self.plan.choices(&self.catalog);
        let mut plan = Plan::new(
            &catalog,
            selected,
            &self.codecs,
            VideoQualityPreference::Automatic,
            Some(saved),
            self.plan.filter,
        );
        if self.interactive {
            plan.audio_only = false;
        }
        let previous_catalog = std::mem::replace(&mut self.catalog, catalog);
        let previous_plan = self.plan;
        match self.apply(plan, position) {
            Ok(source) => Ok(source),
            Err(error) => {
                let mut failed = std::mem::replace(&mut self.catalog, previous_catalog);
                if moved_translations {
                    self.catalog.translations = std::mem::take(&mut failed.translations);
                }
                self.plan = previous_plan;
                Err(error)
            }
        }
    }

    pub fn clip(&self) -> &catalog::Clip {
        &self.clip
    }

    pub fn update(&mut self, phase: &media_core::playback::Phase) {
        self.bandwidth.update(phase);
    }

    pub fn cdn_sample(&self, detail: &catalog::Detail) -> Option<app_core::streams::CdnSample> {
        if self.plan.audio_only || !detail.records_progress() || self.catalog.access.is_limited() {
            return None;
        }
        let episode = match detail.series() {
            Some(series) => Some(
                crate::series::episode(&series.info, series.selected)
                    .ok()?
                    .playback(series.info.kind)?,
            ),
            None if detail.is_upload() => None,
            None => return None,
        };
        let track = self.catalog.video.get(self.plan.tracks.video)?;
        Some(app_core::streams::CdnSample {
            bvid: detail.video.bvid.clone(),
            cid: self.clip.cid(detail).ok()?,
            episode,
            title: detail.video.title.clone(),
            quality: track.quality,
            codec: track.codec,
        })
    }

    pub fn qualities(&self) -> Vec<(u32, &str)> {
        playable_video_qualities_filtered(&self.catalog, self.plan.filter).collect()
    }

    pub fn multiple_audio_tracks(&self) -> bool {
        self.catalog.audio.len() > 1
    }

    pub fn audio_tracks(&self) -> Vec<String> {
        self.catalog
            .audio
            .iter()
            .map(|track| track.label.clone())
            .collect()
    }

    pub fn community_target(&self, detail: &catalog::Detail) -> Option<crate::sponsor::Target> {
        if self.interactive
            || self.catalog.access.is_limited()
            || detail.series().is_some()
            || detail.local().is_some()
        {
            return None;
        }
        Some(crate::sponsor::Target {
            bvid: detail.video.bvid.clone(),
            cid: self.clip.cid(detail).ok()?,
        })
    }

    pub fn set_community(
        &mut self,
        detail: &catalog::Detail,
        target: &crate::sponsor::Target,
        clips: Vec<app_core::segments::CommunitySegment>,
    ) -> bool {
        if self.community_target(detail).as_ref() != Some(target) {
            return false;
        }
        self.segments.community = clips;
        true
    }

    pub fn segments(&self) -> &Clips {
        &self.segments
    }

    pub fn choices(&self) -> Choices {
        self.plan.choices(&self.catalog)
    }

    pub fn video_choice(&self) -> Option<u32> {
        (!self.plan.automatic).then(|| self.catalog.video[self.plan.tracks.video].quality)
    }

    pub fn can_listen(&self) -> bool {
        !self.interactive && self.plan.independent_audio(&self.catalog)
    }

    pub fn audio_only(&self) -> bool {
        self.plan.audio_only
    }

    pub fn audio_choice(&self) -> Option<usize> {
        self.plan.tracks.audio
    }

    pub fn current_label(&self) -> String {
        let track = &self.catalog.video[self.plan.tracks.video];
        format!("{} {}", track.label, track.codec.map_or("", |c| c.label()))
    }

    pub fn manifest(&self, candidate: usize) -> app_core::streams::VideoManifest {
        self.routes.manifest(candidate)
    }

    pub fn confirm(&self, candidate: usize) {
        if let Some(info) = self.routes.confirmed(candidate) {
            self.app.remember_vod_routes(&info);
        }
    }

    pub fn stall_grace(&mut self, now: Instant) -> Option<Duration> {
        self.plan.grace(&self.catalog, now)
    }

    pub fn download_quality(&self) -> Option<(u32, Option<u32>)> {
        if self.clip.scene().is_some() || self.catalog.access.is_limited() {
            return None;
        }
        let video = self.catalog.video.get(self.plan.tracks.video)?;
        let audio = self
            .catalog
            .selected_audio(self.plan.tracks)
            .map(|track| track.quality);
        Some((video.quality, audio))
    }

    pub fn source(&mut self, position: Duration) -> Result<Source, RequestError> {
        let mut source = self.apply(self.plan, position)?;
        if cfg!(target_os = "android")
            && !self.interactive
            && (!source.audio.is_empty() || self.catalog.audio.is_empty())
            && source.access == PlaybackAccess::Full
        {
            source.startup = source.video.first().and_then(|url| {
                let tracks = self.plan.tracks;
                let mut startup = StartupVideo::select(
                    &self.app,
                    &self.catalog,
                    tracks,
                    url,
                    self.video_host.as_deref(),
                    self.audio_host.as_deref(),
                    self.plan.filter,
                )?;
                let mirrors = self.catalog.video[tracks.video].mirrors(url);
                let video = source.video.iter().position(|candidate| {
                    self.video_host.is_none()
                        && mirrors.contains(candidate)
                        && mirror(url, candidate)
                });
                let audio = source.audio.first().and_then(|primary| {
                    source.audio.iter().position(|candidate| {
                        self.audio_host.is_none() && mirror(primary, candidate)
                    })
                });
                let intro = startup.intro.as_ref().and_then(|_| {
                    let first = self
                        .catalog
                        .dash_startup_selection_filtered(tracks, &self.plan.filter)?;
                    self.catalog.video[first.video]
                        .mirrors(&startup.url)
                        .iter()
                        .filter(|candidate| {
                            self.video_host.is_none() && mirror(&startup.url, candidate)
                        })
                        .min_by_key(|candidate| {
                            url::Url::parse(candidate)
                                .ok()
                                .and_then(|u| u.host_str().map(app_core::streams::is_pcdn_host))
                        })
                        .cloned()
                });
                startup.routes = Some(StartupRoutes {
                    delay_ms: media_core::playback::stream::STARTUP_ROUTE_DELAY.as_millis() as u64,
                    video,
                    audio,
                    intro,
                });
                Some(startup)
            });
        }
        Ok(source)
    }

    fn apply(&mut self, plan: Plan, position: Duration) -> Result<Source, RequestError> {
        catalog::validate_selection(&self.catalog, plan.tracks)?;
        // Desktop can discard the picture from a muxed track. Android's
        // listening mode promises not to fetch it, so require a separate
        // track before asking the shared route planner for audio.
        if plan.audio_only && (self.interactive || !plan.independent_audio(&self.catalog)) {
            return Err(RequestError::Unavailable("本集不支持独立音轨。".into()));
        }
        let media = self.app.vod_media_with_hosts(
            &self.catalog,
            plan.tracks,
            self.video_host.as_deref(),
            self.audio_host.as_deref(),
            plan.audio_only,
        );
        let unavailable = || RequestError::Unavailable("没有可用的播放地址。".into());
        let first = media
            .candidates
            .iter()
            .find(|c| routes::acceptable(&c.url))
            .ok_or_else(unavailable)?;
        let primary = candidates(
            media
                .candidates
                .iter()
                .filter(|candidate| candidate.audio.is_some() == first.audio.is_some())
                .map(|candidate| candidate.url.as_str()),
        );
        let (video, audio, quality) = if plan.audio_only {
            let track = self
                .catalog
                .selected_audio(plan.tracks)
                .ok_or_else(unavailable)?;
            (vec![], primary, track.label.clone())
        } else {
            let audio = if let Some(track) = &first.audio {
                let audio = candidates(
                    std::iter::once(&track.primary)
                        .chain(&track.backups)
                        .map(String::as_str),
                );
                if audio.is_empty() {
                    return Err(unavailable());
                }
                audio
            } else {
                vec![]
            };
            let track = &self.catalog.video[plan.tracks.video];
            (
                primary,
                audio,
                video_label(track.quality, &track.label).to_owned(),
            )
        };
        let track = &self.catalog.video[plan.tracks.video];
        let video_quality = app_core::streams::VideoQuality::from_code(track.quality);
        let hdr = !plan.audio_only
            && matches!(
                video_quality,
                Some(
                    app_core::streams::VideoQuality::Hdr
                        | app_core::streams::VideoQuality::DolbyVision
                        | app_core::streams::VideoQuality::HdrVivid
                )
            );
        let source_height = (!plan.audio_only)
            .then_some(video_quality)
            .flatten()
            .and_then(|quality| match quality {
                app_core::streams::VideoQuality::P8k => Some(4320),
                app_core::streams::VideoQuality::P4k => Some(2160),
                app_core::streams::VideoQuality::P1080p60
                | app_core::streams::VideoQuality::P1080High
                | app_core::streams::VideoQuality::P1080
                | app_core::streams::VideoQuality::SuperResolution => Some(1080),
                app_core::streams::VideoQuality::P720p60
                | app_core::streams::VideoQuality::P720 => Some(720),
                app_core::streams::VideoQuality::P480 => Some(480),
                app_core::streams::VideoQuality::P360 => Some(360),
                app_core::streams::VideoQuality::P240 => Some(240),
                app_core::streams::VideoQuality::Hdr
                | app_core::streams::VideoQuality::DolbyVision
                | app_core::streams::VideoQuality::HdrVivid => None,
            });
        let source_fps = (!plan.audio_only)
            .then(|| {
                track.manifest_for(&first.url).frame_rate.or_else(|| {
                    matches!(
                        video_quality,
                        Some(
                            app_core::streams::VideoQuality::P1080p60
                                | app_core::streams::VideoQuality::P720p60
                        )
                    )
                    .then_some(60.)
                })
            })
            .flatten();
        let source = Source {
            segments: vec![],
            video,
            audio,
            quality,
            referer: media.referer,
            user_agent: media.user_agent,
            volume: media.volume,
            access: self.catalog.access,
            position: self
                .catalog
                .access
                .start_position(Some(position))
                .unwrap_or_default(),
            hdr,
            source_height,
            source_fps,
            startup: None,
        };
        self.routes = Routes::from_source(&source, &self.catalog.video[plan.tracks.video]);
        self.plan = plan;
        Ok(source)
    }

    pub fn choose(
        &mut self,
        choice: Choice,
        position: Duration,
    ) -> Result<Option<Source>, RequestError> {
        let plan = self
            .plan
            .choose(&self.catalog, &self.codecs, choice)
            .ok_or_else(|| RequestError::Unavailable("播放轨道已经失效。".into()))?;
        if plan.tracks == self.plan.tracks && plan.audio_only == self.plan.audio_only {
            // Pinning the current track or re-enabling adaptation need not
            // recreate a decoder or lose the existing forward buffer.
            self.plan = plan;
            return Ok(None);
        }
        self.apply(plan, position).map(Some)
    }

    pub fn recover(&mut self, reason: Recovery, position: Duration) -> Option<Source> {
        let plan = self.plan.recover(&self.catalog, &self.codecs, reason)?;
        self.apply(plan, position).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(tracks: LocalTracks, position: Duration) -> Result<Source, RequestError> {
        Source::local(
            LocalMedia {
                tracks,
                volume: None,
            },
            position,
        )
    }

    #[test]
    fn portrait_dash_preload_without_audio_keeps_the_resume_point_and_both_resolutions() {
        use app_core::streams::{DashIndex, VideoManifest};
        let manifest = |width, height, bitrate| VideoManifest {
            dash: Some(DashIndex {
                width,
                height,
                start: 896,
                length: 512,
                duration_ms: 1_503_633,
            }),
            bitrate_bps: std::num::NonZeroU64::new(bitrate),
            ..Default::default()
        };
        let startup = StartupVideo::pair(
            "https://example.invalid/720".into(),
            Codec::Avc,
            manifest(720, 1280, 1_000_000),
            manifest(2160, 3840, 9_000_000),
        )
        .unwrap();
        let plan = |has_audio_tracks, audio| {
            Preload::from_candidate(
                media_core::source::MediaCandidate {
                    url: "https://example.invalid/4k".into(),
                    audio,
                },
                String::new(),
                None,
                Some(startup.clone()),
                Some(Duration::from_millis(101_784)),
                has_audio_tracks,
            )
        };
        assert!(plan(true, None).is_none());
        let sound = |url: &str| {
            Some(std::sync::Arc::new(media_core::source::AudioCandidates {
                primary: url.into(),
                backups: vec![],
            }))
        };
        assert!(plan(true, sound("file:///audio")).is_none());
        let audio = "https://example.invalid/audio";
        assert_eq!(
            plan(true, sound(audio)).unwrap().audio.as_deref(),
            Some(audio)
        );
        let plan = plan(false, None).unwrap();
        let wire = serde_json::to_value(&plan).unwrap();
        assert!(wire.get("audio").is_none());
        assert!(wire.get("userAgent").is_none());
        assert_eq!(wire["positionMs"], 101_784);
        assert_eq!(wire["readAheadSeconds"], 3);
        assert_eq!(wire["startup"]["initial"]["width"], 720);
        assert_eq!(wire["startup"]["target"]["width"], 2160);
    }

    #[test]
    fn startup_requires_matching_dash_timing_and_aspect_ratio() {
        use app_core::streams::{DashIndex, VideoManifest};
        let index = DashIndex {
            width: 1280,
            height: 720,
            start: 896,
            length: 512,
            duration_ms: 210_000,
        };
        let initial = VideoManifest {
            dash: Some(index),
            bitrate_bps: std::num::NonZeroU64::new(1_000_000),
            ..Default::default()
        };
        let target = VideoManifest {
            dash: Some(DashIndex {
                width: 3840,
                height: 2160,
                start: 942,
                ..index
            }),
            bitrate_bps: std::num::NonZeroU64::new(9_000_000),
            ..Default::default()
        };
        let direct =
            StartupVideo::direct("https://example.invalid/video".into(), Codec::Avc, initial)
                .unwrap();
        let wire = serde_json::to_value(&direct).unwrap();
        assert_eq!(wire["target"]["width"], 1280);
        assert_eq!(wire["targetBps"], 1_000_000);
        assert!(wire.get("initial").is_none() && wire.get("initialBps").is_none());
        assert!(
            StartupVideo::direct(String::new(), Codec::Avc, VideoManifest::default()).is_none()
        );
        let pair = |dash| {
            StartupVideo::pair(
                String::new(),
                Codec::Av1,
                VideoManifest { dash, ..initial },
                target,
            )
        };
        assert!(pair(Some(index)).is_some());
        assert!(pair(None).is_none());
        assert!(
            pair(Some(DashIndex {
                height: 640,
                ..index
            }))
            .is_none()
        );
        assert!(
            pair(Some(DashIndex {
                duration_ms: 180_000,
                ..index
            }))
            .is_none()
        );
        assert!(
            pair(Some(DashIndex {
                length: 500,
                ..index
            }))
            .is_none()
        );
    }

    #[test]
    fn volume_balance_uses_track_peak_limits_and_can_be_disabled() {
        let tracks = LocalTracks::Audio("/private/a".into());
        let volume = TrackVolume {
            measured_i: -20.,
            measured_tp: -3.,
            target_i: -14.,
            target_tp: -1.,
        };
        let media = LocalMedia {
            tracks,
            volume: Some(volume),
        };
        let source = Source::local(media, Duration::ZERO).unwrap();
        assert_eq!(source.volume_gain(true), 2.);
        assert_eq!(source.volume_gain(false), 0.);
        let unmeasured = local(LocalTracks::Audio("/private/a".into()), Duration::ZERO).unwrap();
        assert_eq!(unmeasured.volume_gain(true), 0.);
    }

    #[test]
    fn local_audio_preserves_the_track_kind_position_and_private_uri() {
        let tracks = LocalTracks::Audio("/private/独立 #音轨".into());
        let source = local(tracks, Duration::from_millis(7300)).unwrap();
        assert!(source.video.is_empty() && source.segments.is_empty());
        assert!(source.mode().audio_only());
        assert_eq!(
            source.audio,
            ["file:///private/%E7%8B%AC%E7%AB%8B%20%23%E9%9F%B3%E8%BD%A8"]
        );
        assert_eq!(source.position.as_millis(), 7300);
        assert!(local(LocalTracks::Audio("file".into()), Duration::ZERO).is_err());
        let empty = LocalTracks::Video {
            parts: vec![],
            audio: Some("/private/a".into()),
        };
        assert!(local(empty, Duration::ZERO).is_err());
    }

    #[test]
    fn split_local_streams_keep_audio_and_encode_private_paths() {
        let tracks = LocalTracks::Video {
            parts: vec![("/private/视频 #2".into(), 0)],
            audio: Some("/private/a&b".into()),
        };
        let source = local(tracks, Duration::from_secs(16)).unwrap();
        assert_eq!(source.audio, ["file:///private/a&b"]);
        assert_eq!(source.video, ["file:///private/%E8%A7%86%E9%A2%91%20%232"]);
        assert!(source.segments.is_empty());
        assert_eq!(source.position.as_secs(), 16);
    }

    #[test]
    fn consecutive_segments_are_never_fallback_sources() {
        let parts = vec![("/private/a".into(), 4000), ("/private/b".into(), 5000)];
        let tracks = LocalTracks::Video {
            parts: parts.clone(),
            audio: None,
        };
        let source = local(tracks, Duration::ZERO).unwrap();
        assert!(source.video.is_empty());
        assert_eq!(source.segments.len(), 2);
        assert_eq!(source.segments[1].duration_ms, 5000);
        let mixed = LocalTracks::Video {
            parts,
            audio: Some("/private/audio".into()),
        };
        assert!(local(mixed, Duration::ZERO).is_err());
    }
}
