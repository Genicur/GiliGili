use std::{collections::HashSet, num::NonZeroU64};

use app_core::{
    RequestError,
    links::Bvid,
    streams::{
        AudioQuality, AudioTranslation, Codec, PlaybackAccess, StreamCatalog, VideoManifest,
        VideoQuality, VideoSource, audio_rank,
    },
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderValue, header};
use prost::Message;
use uuid::Uuid;

use super::{
    Api, api_error,
    download::{audio_label, video_label},
    grpc::{check_status, decode_frame, frame_bytes, sensitive_header},
    http_error,
    network::ResponseRead,
};

const PLAYVIEW_ENDPOINT: &str = "https://app.bilibili.com/bilibili.app.playurl.v1.PlayURL/PlayView";
const UNITE_ENDPOINT: &str =
    "https://grpc.biliapi.net/bilibili.app.playerunite.v1.Player/PlayViewUnite";
const PLAYVIEW_USER_AGENT: &str = "Mozilla/5.0 BiliDroid/9.13.0 (bbcallen@gmail.com) os/android model/android mobi_app/android build/9130500 channel/master innerVer/9130500 osVer/15 network/2";
const PLAYVIEW_BUILD: i32 = 9_130_500;
const PLAYVIEW_VERSION: &str = "9.13.0";
const PLAYVIEW_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Message)]
struct PlayViewReq {
    #[prost(int64, tag = "1")]
    aid: i64,
    #[prost(int64, tag = "2")]
    cid: i64,
    #[prost(int64, tag = "3")]
    qn: i64,
    #[prost(int32, tag = "4")]
    fnver: i32,
    #[prost(int32, tag = "5")]
    fnval: i32,
    #[prost(int32, tag = "6")]
    download: i32,
    #[prost(int32, tag = "7")]
    force_host: i32,
    #[prost(bool, tag = "8")]
    fourk: bool,
    #[prost(string, tag = "9")]
    spmid: String,
    #[prost(string, tag = "10")]
    from_spmid: String,
    #[prost(int32, tag = "12")]
    prefer_codec_type: i32,
}

#[derive(Clone, PartialEq, Message)]
struct PlayViewReply {
    #[prost(message, optional, tag = "1")]
    video_info: Option<VideoInfo>,
    #[prost(message, optional, tag = "8")]
    play_limit: Option<PlayLimit>,
    #[prost(message, optional, tag = "10")]
    play_arc: Option<PlayArc>,
}

#[derive(Clone, PartialEq, Message)]
struct VideoInfo {
    #[prost(int32, tag = "1")]
    quality: i32,
    #[prost(string, tag = "2")]
    format: String,
    #[prost(int64, tag = "3")]
    timelength: i64,
    #[prost(int32, tag = "4")]
    video_codecid: i32,
    #[prost(message, repeated, tag = "5")]
    stream_list: Vec<Stream>,
    #[prost(message, repeated, tag = "6")]
    dash_audio: Vec<DashItem>,
    #[prost(message, optional, tag = "7")]
    dolby: Option<DolbyItem>,
    #[prost(message, optional, tag = "9")]
    loss_less_item: Option<LossLessItem>,
    #[prost(int64, tag = "10")]
    main_timelength: i64,
}

#[derive(Clone, PartialEq, Message)]
struct PlayViewUniteReq {
    #[prost(message, optional, tag = "1")]
    vod: Option<VideoVod>,
    #[prost(string, tag = "2")]
    spmid: String,
    #[prost(string, tag = "3")]
    from_spmid: String,
}

#[derive(Clone, PartialEq, Message)]
struct VideoVod {
    #[prost(int64, tag = "1")]
    aid: i64,
    #[prost(int64, tag = "2")]
    cid: i64,
    #[prost(uint64, tag = "3")]
    qn: u64,
    #[prost(int32, tag = "4")]
    fnver: i32,
    #[prost(int32, tag = "5")]
    fnval: i32,
    #[prost(uint32, tag = "6")]
    download: u32,
    #[prost(int32, tag = "7")]
    force_host: i32,
    #[prost(bool, tag = "8")]
    fourk: bool,
    #[prost(int32, tag = "9")]
    prefer_codec_type: i32,
    #[prost(bool, tag = "11")]
    is_need_trial: bool,
}

#[derive(Clone, PartialEq, Message)]
struct PlayViewUniteReply {
    #[prost(message, optional, tag = "1")]
    vod_info: Option<VodInfo>,
    #[prost(message, optional, tag = "6")]
    play_arc: Option<UnitePlayArc>,
    #[prost(message, optional, tag = "7")]
    qn_trial_info: Option<QnTrialInfo>,
}

#[derive(Clone, PartialEq, Message)]
struct VodInfo {
    #[prost(int32, tag = "1")]
    quality: i32,
    #[prost(string, tag = "2")]
    format: String,
    #[prost(int64, tag = "3")]
    timelength: i64,
    #[prost(int32, tag = "4")]
    video_codecid: i32,
    #[prost(message, repeated, tag = "5")]
    stream_list: Vec<Stream>,
    #[prost(message, repeated, tag = "6")]
    dash_audio: Vec<DashItem>,
    #[prost(message, optional, tag = "7")]
    dolby: Option<DolbyItem>,
    #[prost(message, optional, tag = "9")]
    loss_less_item: Option<LossLessItem>,
    #[prost(bool, tag = "10")]
    support_project: bool,
}

#[derive(Clone, PartialEq, Message)]
struct UnitePlayArc {
    #[prost(bool, tag = "9")]
    is_preview: bool,
}

#[derive(Clone, PartialEq, Message)]
struct QnTrialInfo {
    #[prost(bool, tag = "1")]
    trial_able: bool,
    #[prost(int32, tag = "2")]
    remaining_times: i32,
    #[prost(int32, tag = "3")]
    start: i32,
    #[prost(int32, tag = "4")]
    time_length: i32,
}

#[derive(Clone, PartialEq, Message)]
struct Stream {
    #[prost(message, optional, tag = "1")]
    stream_info: Option<StreamInfo>,
    #[prost(message, optional, tag = "2")]
    dash_video: Option<DashVideo>,
}

#[derive(Clone, PartialEq, Message)]
struct StreamInfo {
    #[prost(int32, tag = "1")]
    quality: i32,
    #[prost(string, tag = "2")]
    format: String,
    #[prost(string, tag = "3")]
    description: String,
    #[prost(bool, tag = "6")]
    need_vip: bool,
    #[prost(bool, tag = "7")]
    need_login: bool,
    #[prost(bool, tag = "8")]
    intact: bool,
    #[prost(string, tag = "11")]
    new_description: String,
    #[prost(bool, tag = "14")]
    vip_free: bool,
    #[prost(bool, tag = "17")]
    support_drm: bool,
    #[prost(bool, tag = "18")]
    has_preview: bool,
}

#[derive(Clone, PartialEq, Message)]
struct DashVideo {
    #[prost(string, tag = "1")]
    base_url: String,
    #[prost(string, repeated, tag = "2")]
    backup_url: Vec<String>,
    #[prost(int32, tag = "3")]
    bandwidth: i32,
    #[prost(int32, tag = "4")]
    codecid: i32,
    #[prost(string, tag = "5")]
    md5: String,
    #[prost(int64, tag = "6")]
    size: i64,
    #[prost(int32, tag = "7")]
    audio_id: i32,
    #[prost(string, tag = "9")]
    frame_rate: String,
    #[prost(int32, tag = "10")]
    width: i32,
    #[prost(int32, tag = "11")]
    height: i32,
    #[prost(string, tag = "12")]
    widevine_pssh: String,
    #[prost(string, tag = "13")]
    bilidrm_uri: String,
}

#[derive(Clone, PartialEq, Message)]
struct DashItem {
    #[prost(int32, tag = "1")]
    id: i32,
    #[prost(string, tag = "2")]
    base_url: String,
    #[prost(string, repeated, tag = "3")]
    backup_url: Vec<String>,
    #[prost(int32, tag = "4")]
    bandwidth: i32,
    #[prost(int32, tag = "5")]
    codecid: i32,
    #[prost(string, tag = "6")]
    md5: String,
    #[prost(int64, tag = "7")]
    size: i64,
    #[prost(string, tag = "8")]
    frame_rate: String,
    #[prost(string, tag = "9")]
    widevine_pssh: String,
    #[prost(string, tag = "10")]
    bilidrm_uri: String,
}

#[derive(Clone, PartialEq, Message)]
struct DolbyItem {
    #[prost(int32, tag = "1")]
    r#type: i32,
    #[prost(message, repeated, tag = "2")]
    audio: Vec<DashItem>,
}

#[derive(Clone, PartialEq, Message)]
struct LossLessItem {
    #[prost(bool, tag = "1")]
    is_lossless_audio: bool,
    #[prost(message, optional, tag = "2")]
    audio: Option<DashItem>,
    #[prost(bool, tag = "3")]
    need_vip: bool,
}

#[derive(Clone, PartialEq, Message)]
struct PlayLimit {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(string, tag = "3")]
    sub_message: String,
}

#[derive(Clone, PartialEq, Message)]
struct PlayArc {
    #[prost(bool, tag = "1")]
    is_preview: bool,
}

#[derive(Clone, PartialEq, Message)]
struct Metadata {
    #[prost(string, tag = "1")]
    access_key: String,
    #[prost(string, tag = "2")]
    mobi_app: String,
    #[prost(string, tag = "3")]
    device: String,
    #[prost(int32, tag = "4")]
    build: i32,
    #[prost(string, tag = "5")]
    channel: String,
    #[prost(string, tag = "6")]
    buvid: String,
    #[prost(string, tag = "7")]
    platform: String,
}

#[derive(Clone, PartialEq, Message)]
struct Device {
    #[prost(int32, tag = "1")]
    app_id: i32,
    #[prost(int32, tag = "2")]
    build: i32,
    #[prost(string, tag = "3")]
    buvid: String,
    #[prost(string, tag = "4")]
    mobi_app: String,
    #[prost(string, tag = "5")]
    platform: String,
    #[prost(string, tag = "7")]
    channel: String,
    #[prost(string, tag = "8")]
    brand: String,
    #[prost(string, tag = "9")]
    model: String,
    #[prost(string, tag = "10")]
    osver: String,
    #[prost(string, tag = "13")]
    version_name: String,
}

#[derive(Clone, PartialEq, Message)]
struct FawkesReq {
    #[prost(string, tag = "1")]
    appkey: String,
    #[prost(string, tag = "2")]
    env: String,
    #[prost(string, tag = "3")]
    session_id: String,
}

#[derive(Clone, PartialEq, Message)]
struct Network {
    #[prost(int32, tag = "1")]
    r#type: i32,
}

#[derive(Clone, PartialEq, Message)]
struct Locale {
    #[prost(message, optional, tag = "1")]
    c_locale: Option<LocaleIds>,
    #[prost(message, optional, tag = "2")]
    s_locale: Option<LocaleIds>,
    #[prost(string, tag = "4")]
    timezone: String,
}

#[derive(Clone, PartialEq, Message)]
struct LocaleIds {
    #[prost(string, tag = "1")]
    language: String,
    #[prost(string, tag = "2")]
    script: String,
    #[prost(string, tag = "3")]
    region: String,
}

fn invalid_response() -> RequestError {
    RequestError::InvalidResponse("PlayView 返回了无效的播放数据。".into())
}

fn encoded_header(value: &impl Message) -> Result<HeaderValue, RequestError> {
    HeaderValue::from_str(&STANDARD.encode(value.encode_to_vec())).map_err(|_| invalid_response())
}

fn positive_u64(value: i64) -> Option<u64> {
    u64::try_from(value).ok().filter(|value| *value > 0)
}

fn positive_u32(value: i32) -> Option<u32> {
    u32::try_from(value).ok().filter(|value| *value > 0)
}

fn bitrate_bps(bandwidth: i32, size: i64, duration_ms: u64) -> Option<NonZeroU64> {
    let bandwidth = u64::try_from(bandwidth).ok().filter(|value| *value > 0);
    let estimated = positive_u64(size)
        .filter(|_| duration_ms > 0)
        .and_then(|size| u64::try_from(u128::from(size) * 8 * 1000 / u128::from(duration_ms)).ok())
        .filter(|value| *value > 0);
    bandwidth.or(estimated).and_then(NonZeroU64::new)
}

fn frame_rate(text: &str) -> Option<f64> {
    let text = text.trim();
    let rate = if let Some((numerator, denominator)) = text.split_once('/') {
        let numerator = numerator.trim().parse::<u32>().ok()?;
        let denominator = denominator.trim().parse::<u32>().ok()?;
        if denominator == 0 {
            return None;
        }
        f64::from(numerator) / f64::from(denominator)
    } else {
        text.parse::<f64>().ok()?
    };
    (rate.is_finite() && rate > 0. && rate <= 1000.).then_some(rate)
}

fn urls(base_url: String, backup_url: Vec<String>) -> Vec<String> {
    let mut valid = Vec::new();
    for url in std::iter::once(base_url).chain(backup_url) {
        if let Some(url) = app_core::https_url(&url).map(String::from)
            && !valid.contains(&url)
        {
            valid.push(url);
        }
    }
    valid
}

fn playview_request(aid: i64, cid: i64) -> PlayViewReq {
    PlayViewReq {
        aid,
        cid,
        qn: 127,
        fnver: 0,
        fnval: 4048 | 16384,
        download: 0,
        force_host: 2,
        fourk: true,
        spmid: "main.ugc-video-detail.0.0".into(),
        from_spmid: "main.my-history.0.0".into(),
        prefer_codec_type: 2,
    }
}

fn unite_request(aid: i64, cid: i64) -> PlayViewUniteReq {
    PlayViewUniteReq {
        vod: Some(VideoVod {
            aid,
            cid,
            qn: 127,
            fnver: 0,
            fnval: 4048 | 16384,
            download: 0,
            force_host: 2,
            fourk: true,
            prefer_codec_type: 2,
            is_need_trial: true,
        }),
        spmid: "main.ugc-video-detail.0.0".into(),
        from_spmid: "main.my-history.0.0".into(),
    }
}

impl Api {
    fn playback_rpc<R: Message + Default>(
        &self,
        endpoint: &str,
        payload: &impl Message,
        access_key: &str,
        buvid: Option<&str>,
    ) -> Result<R, RequestError> {
        let frame = frame_bytes(payload.encode_to_vec(), true)?;
        let buvid = buvid.unwrap_or_default().to_owned();
        let session = Uuid::new_v4().simple().to_string();
        let trace = Uuid::new_v4().simple().to_string();
        let locale = LocaleIds {
            language: "zh".into(),
            script: "Hans".into(),
            region: "CN".into(),
        };
        let request = self
            .transport
            .grpc_post(endpoint)
            .header("grpc-encoding", "gzip")
            .header("gzip-accept-encoding", "gzip,identity")
            .header("te", "trailers")
            .header("env", "prod")
            .header("app-key", "android64")
            .header(header::USER_AGENT, PLAYVIEW_USER_AGENT)
            .header("x-bili-gaia-vtoken", "")
            .header("x-bili-aurora-zone", "")
            .header("x-bili-trace-id", trace)
            .header("bili-http-engine", "cronet")
            .header("x-bili-exps-bin", "")
            .header("buvid", buvid.clone())
            .header("x-bili-network-bin", encoded_header(&Network { r#type: 1 })?)
            .header(
                "x-bili-locale-bin",
                encoded_header(&Locale {
                    c_locale: Some(locale.clone()),
                    s_locale: Some(locale),
                    timezone: "Asia/Shanghai".into(),
                })?,
            )
            .header(
                "x-bili-fawkes-req-bin",
                encoded_header(&FawkesReq {
                    appkey: "android64".into(),
                    env: "prod".into(),
                    session_id: session[..8].into(),
                })?,
            )
            .header(
                "x-bili-device-bin",
                encoded_header(&Device {
                    app_id: 5,
                    build: PLAYVIEW_BUILD,
                    buvid: buvid.clone(),
                    mobi_app: "android".into(),
                    platform: "android".into(),
                    channel: "master".into(),
                    brand: "android".into(),
                    model: "android".into(),
                    osver: "15".into(),
                    version_name: PLAYVIEW_VERSION.into(),
                })?,
            )
            .header(
                "x-bili-metadata-bin",
                encoded_header(&Metadata {
                    access_key: access_key.to_owned(),
                    mobi_app: "android".into(),
                    device: "android".into(),
                    build: PLAYVIEW_BUILD,
                    channel: "master".into(),
                    buvid,
                    platform: "android".into(),
                })?,
            )
            .header(header::AUTHORIZATION, sensitive_header(&format!("identify_v1 {access_key}"))?);
        let mut response = request.send(frame).map_err(http_error)?;
        if let Err((code, message)) = check_status(response.headers()) {
            return Err(code.map_or_else(invalid_response, |code| api_error(code, message)));
        }
        let body = response.read_bytes(PLAYVIEW_LIMIT).map_err(http_error)?;
        decode_frame(&body, PLAYVIEW_LIMIT).ok_or_else(invalid_response)
    }

    pub(super) fn app_playback_catalog(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        access_key: &str,
        buvid: Option<&str>,
    ) -> Result<Option<StreamCatalog>, RequestError> {
        let aid = bvid
            .aid()
            .and_then(|aid| i64::try_from(aid.get()).ok())
            .ok_or_else(invalid_response)?;
        let cid = i64::try_from(cid.get()).map_err(|_| invalid_response())?;
        let playview = self.playback_rpc::<PlayViewReply>(
            PLAYVIEW_ENDPOINT,
            &playview_request(aid, cid),
            access_key,
            buvid,
        );
        if let Ok(reply) = playview
            && let Some(catalog) = playback_catalog(reply)
        {
            return Ok(Some(catalog));
        }
        let unite = self.playback_rpc::<PlayViewUniteReply>(
            UNITE_ENDPOINT,
            &unite_request(aid, cid),
            access_key,
            buvid,
        )?;
        Ok(unite_catalog(unite))
    }
}

struct CatalogParts {
    duration_ms: u64,
    stream_list: Vec<Stream>,
    dash_audio: Vec<DashItem>,
    dolby: Option<DolbyItem>,
    loss_less_item: Option<LossLessItem>,
}

fn build_catalog(parts: CatalogParts) -> Option<StreamCatalog> {
    let CatalogParts {
        duration_ms,
        stream_list,
        dash_audio,
        dolby,
        loss_less_item,
    } = parts;
    let mut catalog = StreamCatalog {
        volume: None,
        video: Vec::new(),
        audio: Vec::new(),
        translations: Vec::new(),
        translation: AudioTranslation::Off,
        access: PlaybackAccess::Full,
        advertised_formats: Vec::new(),
        account_uid: None,
        pgc_segments: Vec::new(),
        resume_position: None,
        referer: String::new(),
    };
    for stream in stream_list {
        let Some(stream_info) = stream.stream_info else {
            continue;
        };
        let Some(quality) = positive_u32(stream_info.quality) else {
            continue;
        };
        let Some(video) = stream.dash_video else {
            continue;
        };
        if !video.widevine_pssh.is_empty() || !video.bilidrm_uri.is_empty() {
            continue;
        }
        let urls = urls(video.base_url, video.backup_url);
        if urls.is_empty() {
            continue;
        }
        let codec = positive_u32(video.codecid).and_then(Codec::from_code);
        let label = if stream_info.new_description.is_empty() {
            video_label(&Default::default(), quality)
        } else {
            stream_info.new_description
        };
        catalog.add_video(
            quality,
            label,
            codec,
            VideoSource {
                manifest: VideoManifest {
                    dash: None,
                    frame_rate: frame_rate(&video.frame_rate),
                    bitrate_bps: bitrate_bps(video.bandwidth, video.size, duration_ms),
                },
                segments: vec![urls],
                separate_audio: true,
            },
        );
    }
    if !catalog
        .video
        .iter()
        .any(|track| track.quality > VideoQuality::P1080.code())
    {
        return None;
    }
    let mut audio_items = dash_audio;
    if let Some(dolby) = dolby {
        audio_items.extend(dolby.audio);
    }
    if let Some(lossless) = loss_less_item
        && let Some(audio) = lossless.audio
    {
        audio_items.push(audio);
    }
    let mut seen = HashSet::new();
    for item in audio_items {
        let Some(quality) = positive_u32(item.id) else {
            continue;
        };
        if !seen.insert(quality)
            || AudioQuality::from_code(quality).is_none()
            || !item.widevine_pssh.is_empty()
            || !item.bilidrm_uri.is_empty()
        {
            continue;
        }
        let urls = urls(item.base_url, item.backup_url);
        if urls.is_empty() {
            continue;
        }
        catalog.audio.push(app_core::streams::AudioTrack {
            dash_index: None,
            key: None,
            quality,
            label: audio_label(quality),
            bitrate_bps: bitrate_bps(item.bandwidth, item.size, duration_ms),
            urls,
        });
    }
    if catalog.audio.is_empty() {
        return None;
    }
    catalog.video.sort_by_key(|track| {
        (
            std::cmp::Reverse(track.quality),
            std::cmp::Reverse(track.codec.map(Codec::code)),
        )
    });
    catalog
        .audio
        .sort_by_key(|track| std::cmp::Reverse(audio_rank(track.quality)));
    Some(catalog)
}

fn playback_catalog(reply: PlayViewReply) -> Option<StreamCatalog> {
    if reply.play_arc.is_some_and(|arc| arc.is_preview)
        || reply.play_limit.is_some_and(|limit| limit.code != 0)
    {
        return None;
    }
    let info = reply.video_info?;
    let duration_ms = positive_u64(info.timelength)
        .or_else(|| positive_u64(info.main_timelength))
        .unwrap_or(0);
    build_catalog(CatalogParts {
        duration_ms,
        stream_list: info.stream_list,
        dash_audio: info.dash_audio,
        dolby: info.dolby,
        loss_less_item: info.loss_less_item,
    })
}

fn unite_catalog(reply: PlayViewUniteReply) -> Option<StreamCatalog> {
    if reply.play_arc.is_some_and(|arc| arc.is_preview) {
        return None;
    }
    let info = reply.vod_info?;
    let duration_ms = positive_u64(info.timelength).unwrap_or(0);
    build_catalog(CatalogParts {
        duration_ms,
        stream_list: info.stream_list,
        dash_audio: info.dash_audio,
        dolby: info.dolby,
        loss_less_item: info.loss_less_item,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply() -> PlayViewReply {
        PlayViewReply {
            video_info: Some(VideoInfo {
                quality: 120,
                format: "flv".into(),
                timelength: 60_000,
                video_codecid: 12,
                stream_list: vec![
                    Stream {
                        stream_info: Some(StreamInfo {
                            quality: 120,
                            new_description: "4K 超清".into(),
                            need_vip: true,
                            intact: true,
                            ..Default::default()
                        }),
                        dash_video: Some(DashVideo {
                            base_url: "https://upos.example/video.m4s?sign=app".into(),
                            backup_url: vec!["https://mirror.example/video.m4s?sign=app".into()],
                            bandwidth: 0,
                            codecid: 12,
                            size: 60_000_000,
                            frame_rate: "60/1".into(),
                            width: 3840,
                            height: 2160,
                            ..Default::default()
                        }),
                    },
                    Stream {
                        stream_info: Some(StreamInfo {
                            quality: 125,
                            new_description: "HDR 真彩".into(),
                            ..Default::default()
                        }),
                        dash_video: Some(DashVideo {
                            base_url: "https://upos.example/hdr.m4s".into(),
                            codecid: 12,
                            ..Default::default()
                        }),
                    },
                    Stream {
                        stream_info: Some(StreamInfo {
                            quality: 112,
                            new_description: "1080P 高码率".into(),
                            ..Default::default()
                        }),
                        dash_video: Some(DashVideo {
                            base_url: "https://upos.example/drm.m4s".into(),
                            codecid: 12,
                            widevine_pssh: "protected".into(),
                            ..Default::default()
                        }),
                    },
                    Stream {
                        stream_info: Some(StreamInfo {
                            quality: 80,
                            new_description: "1080P 高清".into(),
                            ..Default::default()
                        }),
                        dash_video: Some(DashVideo::default()),
                    },
                ],
                dash_audio: vec![
                    DashItem {
                        id: 30280,
                        base_url: "https://upos.example/audio.m4s".into(),
                        bandwidth: 192_000,
                        ..Default::default()
                    },
                    DashItem {
                        id: 30280,
                        base_url: "https://upos.example/duplicate.m4s".into(),
                        ..Default::default()
                    },
                ],
                dolby: Some(DolbyItem {
                    r#type: 1,
                    audio: vec![DashItem {
                        id: 30250,
                        base_url: "https://upos.example/dolby.m4s".into(),
                        ..Default::default()
                    }],
                }),
                loss_less_item: Some(LossLessItem {
                    is_lossless_audio: true,
                    audio: Some(DashItem {
                        id: 30251,
                        base_url: "https://upos.example/hires.m4s".into(),
                        ..Default::default()
                    }),
                    need_vip: true,
                }),
                main_timelength: 60_000,
            }),
            play_limit: None,
            play_arc: None,
        }
    }

    #[test]
    fn app_reply_keeps_measured_high_quality_and_app_audio_only() {
        let catalog = playback_catalog(reply()).unwrap();
        assert_eq!(
            catalog.video.iter().map(|track| track.quality).collect::<Vec<_>>(),
            [125, 120]
        );
        let hdr = &catalog.video[0];
        assert_eq!(hdr.codec, Some(Codec::Hevc));
        assert_eq!(hdr.label, "HDR 真彩");
        assert_eq!(hdr.mirrors("https://upos.example/hdr.m4s"), ["https://upos.example/hdr.m4s"]);
        let track = &catalog.video[1];
        assert_eq!(track.codec, Some(Codec::Hevc));
        assert_eq!(track.label, "4K 超清");
        let manifest = track.manifest_for("https://upos.example/video.m4s?sign=app");
        assert_eq!(manifest.bitrate_bps, NonZeroU64::new(8_000_000));
        assert_eq!(manifest.frame_rate, Some(60.0));
        assert_eq!(
            track.mirrors("https://upos.example/video.m4s?sign=app"),
            [
                "https://upos.example/video.m4s?sign=app",
                "https://mirror.example/video.m4s?sign=app"
            ]
        );
        assert_eq!(
            catalog.audio.iter().map(|track| track.quality).collect::<Vec<_>>(),
            [30251, 30250, 30280]
        );
        assert_eq!(
            catalog
                .audio
                .iter()
                .find(|track| track.quality == 30280)
                .unwrap()
                .urls
                .len(),
            1
        );
        assert!(catalog.referer.is_empty());
    }

    #[test]
    fn preview_restriction_or_missing_audio_falls_back_to_web() {
        let mut preview = reply();
        preview.play_arc = Some(PlayArc { is_preview: true });
        assert!(playback_catalog(preview).is_none());

        let mut limited = reply();
        limited.play_limit = Some(PlayLimit {
            code: 1,
            message: "limited".into(),
            sub_message: String::new(),
        });
        assert!(playback_catalog(limited).is_none());

        let mut silent = reply();
        silent.video_info.as_mut().unwrap().dash_audio.clear();
        silent.video_info.as_mut().unwrap().dolby = None;
        silent.video_info.as_mut().unwrap().loss_less_item = None;
        assert!(playback_catalog(silent).is_none());
    }

    #[test]
    fn request_fingerprint_matches_playview_protocol() {
        let request = PlayViewReq {
            aid: 2,
            cid: 3,
            qn: 127,
            fnver: 0,
            fnval: 4048 | 16384,
            download: 0,
            force_host: 2,
            fourk: true,
            spmid: "main.ugc-video-detail.0.0".into(),
            from_spmid: "main.my-history.0.0".into(),
            prefer_codec_type: 2,
        };
        let decoded = PlayViewReq::decode(request.encode_to_vec().as_slice()).unwrap();
        assert_eq!(decoded, request);
        let metadata = Metadata {
            access_key: "token".into(),
            mobi_app: "android".into(),
            device: "android".into(),
            build: PLAYVIEW_BUILD,
            channel: "master".into(),
            buvid: "buvid".into(),
            platform: "android".into(),
        };
        let decoded = Metadata::decode(metadata.encode_to_vec().as_slice()).unwrap();
        assert_eq!(decoded, metadata);
    }

    fn unite_reply() -> PlayViewUniteReply {
        let mut old = reply();
        let info = old.video_info.take().unwrap();
        PlayViewUniteReply {
            vod_info: Some(VodInfo {
                quality: info.quality,
                format: info.format,
                timelength: info.timelength,
                video_codecid: info.video_codecid,
                stream_list: info.stream_list,
                dash_audio: info.dash_audio,
                dolby: info.dolby,
                loss_less_item: info.loss_less_item,
                support_project: false,
            }),
            play_arc: Some(UnitePlayArc { is_preview: false }),
            qn_trial_info: None,
        }
    }

    #[test]
    fn unite_reply_keeps_member_quality_tracks_playable() {
        let mut trial = unite_reply();
        let info = trial.vod_info.as_mut().unwrap();
        for stream in &mut info.stream_list {
            if let Some(stream_info) = stream.stream_info.as_mut() {
                stream_info.need_vip = true;
                stream_info.vip_free = false;
            }
        }
        trial.qn_trial_info = Some(QnTrialInfo {
            trial_able: true,
            remaining_times: 5,
            start: 0,
            time_length: 28,
        });
        let decoded = PlayViewUniteReply::decode(trial.encode_to_vec().as_slice()).unwrap();
        let arc = decoded.play_arc.as_ref().unwrap();
        assert!(!arc.is_preview);
        let trial_info = decoded.qn_trial_info.as_ref().unwrap();
        assert!(trial_info.trial_able);
        assert_eq!(trial_info.remaining_times, 5);
        assert_eq!(trial_info.start, 0);
        assert_eq!(trial_info.time_length, 28);
        let catalog = unite_catalog(decoded).unwrap();
        assert_eq!(
            catalog.video.iter().map(|track| track.quality).collect::<Vec<_>>(),
            [125, 120]
        );
        assert_eq!(
            catalog.audio.iter().map(|track| track.quality).collect::<Vec<_>>(),
            [30251, 30250, 30280]
        );
    }

    #[test]
    fn unite_preview_reply_falls_back_to_web() {
        let mut preview = unite_reply();
        preview.play_arc = Some(UnitePlayArc { is_preview: true });
        assert!(unite_catalog(preview).is_none());
    }

    #[test]
    fn unite_play_arc_does_not_treat_video_type_as_preview() {
        let play_arc = PlayArc { is_preview: true }.encode_to_vec();
        let mut reply = vec![(6 << 3) | 2, play_arc.len() as u8];
        reply.extend_from_slice(&play_arc);
        let decoded = PlayViewUniteReply::decode(reply.as_slice()).unwrap();
        assert!(!decoded.play_arc.unwrap().is_preview);
    }

    #[test]
    fn unite_request_encodes_trial_flag_and_verified_field_tags() {
        let request = unite_request(2, 3);
        let encoded = request.encode_to_vec();
        let top = wire_fields(&encoded);
        assert_eq!(
            top.iter().map(|(tag, _)| *tag).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(top[1].1.as_slice(), "main.ugc-video-detail.0.0".as_bytes());
        assert_eq!(top[2].1.as_slice(), "main.my-history.0.0".as_bytes());
        let vod = wire_fields(&top[0].1);
        assert_eq!(
            vod.iter().map(|(tag, _)| *tag).collect::<Vec<_>>(),
            [1, 2, 3, 5, 7, 8, 9, 11]
        );
        let value = |tag: u64| {
            vod.iter()
                .find(|(field, _)| *field == tag)
                .map(|(_, bytes)| varint_value(bytes))
        };
        assert_eq!(value(1), Some(2));
        assert_eq!(value(2), Some(3));
        assert_eq!(value(3), Some(127));
        assert_eq!(value(5), Some(4048 | 16384));
        assert_eq!(value(7), Some(2));
        assert_eq!(value(8), Some(1));
        assert_eq!(value(9), Some(2));
        assert_eq!(value(11), Some(1));
        assert_eq!(PlayViewUniteReq::decode(encoded.as_slice()).unwrap(), request);
        assert_eq!(top[0].1, request.vod.as_ref().unwrap().encode_to_vec());
    }

    fn varint_value(bytes: &[u8]) -> u64 {
        let mut index = 0;
        read_varint(bytes, &mut index)
    }

    fn read_varint(bytes: &[u8], index: &mut usize) -> u64 {
        let mut value = 0u64;
        let mut shift = 0;
        loop {
            let byte = bytes[*index];
            *index += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return value;
            }
            shift += 7;
        }
    }

    fn wire_fields(bytes: &[u8]) -> Vec<(u64, Vec<u8>)> {
        let mut index = 0;
        let mut fields = Vec::new();
        while index < bytes.len() {
            let key = read_varint(bytes, &mut index);
            let tag = key >> 3;
            let wire = key & 7;
            if wire == 0 {
                let start = index;
                read_varint(bytes, &mut index);
                fields.push((tag, bytes[start..index].to_vec()));
            } else {
                assert_eq!(wire, 2);
                let length = read_varint(bytes, &mut index) as usize;
                fields.push((tag, bytes[index..index + length].to_vec()));
                index += length;
            }
        }
        fields
    }
}
