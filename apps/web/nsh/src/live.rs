use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::File,
    io::{Read, Write},
    num::{NonZeroU8, NonZeroU16, NonZeroU32, NonZeroU64},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};

use app_core::{
    Application, Assets, Catalog, CoverSize, NetworkPrefs, Remote, Repositories, RequestError,
    VideoDetail, VideoPart,
    accounts::{
        Account, AccountReader, Accounts, Buvid, Cookies, Identity, LoginAssignment, LoginMethod,
        LoginOutcome, LoginRequest, Purpose, Session, account_cookie,
        auth::{AuthError, Authentication, QrChallenge, QrPoll},
    },
    article::{Article, ArticleBlock, ArticleImage, ArticleSource, ArticleSpan, Articles, TextKind, Toggle},
    backup::{BackupTransfer, WebDavPrefs},
    cache::CacheStats,
    cast::{Casting, Device, Protocol},
    comments::{
        Action as CommentAction, Author as CommentAuthor, Comment, CommentAccount, Comments,
        Content as CommentContent, Emote, EmoteChoice, EmotePackage, EmoteSize, NewComment,
        Page as CommentPage, Picture, Pin as CommentPin, Replies, ReplyPreview, Sort as CommentSort,
        Source as CommentSource, Subject, SubjectKind, Vote as CommentVote,
    },
    danmaku::{
        AccountRule, Action as DanmakuAction, ActionResult, Advanced as DanmakuAdvanced,
        BlockRule, BlockRules, Coordinate as DanmakuCoordinate, Danmaku, DanmakuService,
        Draft as DanmakuDraft, Expression as DanmakuExpression, Index as DanmakuIndex,
        Layer as DanmakuLayer, Mode as DanmakuMode, Picture as DanmakuPicture,
        Polyline as DanmakuPolyline, RuleChange, Segment as DanmakuSegment, SendColor, SendMode,
        SendSize, SentDanmaku, Trajectory as DanmakuTrajectory, UserHash, mask,
    },
    download::{
        Catalog as DownloadCatalog, Downloads, Episode as DownloadEpisode, Group, Marker,
        OfflineDownloads, PlayInfo, Source as DownloadSource, Streams as DownloadStreams,
    },
    dynamics::{
        AttachmentKind, DetailTarget, Draft as DynamicDraft, DynamicAction, DynamicAttachments,
        DynamicId, DynamicReactions, DynamicRead, DynamicWrite, FeedItem, FeedPage, FollowedAuthor,
        Media as DynamicMedia, MediaKind as DynamicMediaKind, Page as DynamicPage, Person, Post,
        Reaction, Reservation, ReservationControl, ReservationDraft, ReservationToggle,
        ReservationUpdate, Segment as DynamicSegment, Source as DynamicSource,
        Stats as DynamicStats, Topic, TopicAction, TopicDetail, TopicSort, Vote as DynamicVote,
        VoteChoice, VoteDraft,
    },
    favorites::{
        FavoriteCategories, FavoriteCategory, FavoriteEntry, FavoriteEntryPage,
        FavoriteEntryTarget, FavoriteOrder, FavoritePage, FavoriteResource, FavoriteScope,
        Favorites, Folder, FolderDraft, NoteKind, ResourceId, ResourceKind, Subscription,
        SubscriptionId, SubscriptionPage, Transfer,
    },
    feed::{
        AppFeedback, Card, CardTarget, FeedActions, FeedbackReason, Feeds, Page as FeedCardsPage,
        PageRequest, RankCategory, Source as FeedSource, WeeklyIssue, WeeklyIssueDates,
    },
    history::{
        AccountResume, BlockedAuthor, CommentHistory, History, HistoryResult, LocalWatch,
        MessageHistory, PlaybackActivity, PlaybackHistory, PlaybackSettings, PlayerPreferences,
        RemotePlaybackActivity, ResumePoint, SearchHint, SearchRecords, SeasonEntry, SentComment,
        WatchPoint, WatchProgress, WatchedCoverage, WatchedHistory, WatchedKey, WatchedRevision,
        WatchedSave,
    },
    interactive::{Graph, InteractiveVideo, Node},
    links::{Bvid, CommentAnchor, LinkResolver, LinkTarget, VideoId, VideoLink, WebPreview},
    list::{
        Cursor as ListCursor, EpisodeHistory, HistoryBusiness, HistoryCategory, HistoryKey,
        HistoryPosition, Library, List, ListItem, ListKey, ListPage, Progress, WatchLaterCleanup,
        WatchLaterTransfer,
    },
    live_browse::{LiveArea, LiveDirectory, LiveRoomCard, LiveRoomPage, LiveSort, LiveSubarea},
    live_events::{Events, LiveEvents},
    messages::ConversationId,
    offline::{
        DownloadBandwidth, Entry, FetchContext, MediaAvailability, MediaResponse,
        MediaTransport, Metadata, OfflineFiles, Progress as OfflineProgress, QueueStore,
        RefreshChange, UpdateKind,
    },
    pgc::{
        EpisodeSection, FollowStatus, PlaybackEpisode, Rating, RelatedSeason, Season,
        SeasonCatalog, SeasonChoice, SeasonEpisode, SeasonKind, SeasonLink, SeasonStats,
        SeasonViewing, Seasons,
    },
    pgc_browse::{
        BrowseKind, CardPage, FilmCategory, FollowPage, FollowedSeason, IndexCategory, IndexField,
        IndexFilters, IndexGroup, IndexOption, PgcCard, PgcWatch, PgcWatchPage, SeasonDirectory,
    },
    pgc_reviews::{
        OwnShortReview, Review, ReviewCursor, ReviewKind, ReviewPage, ReviewScore, ReviewSort,
        Reviews, ShortReviewAction,
    },
    search::{
        ArticleRegion, Category as SearchCategory, ContentSort, Filters as SearchFilters,
        PublishedRange, Search, SearchDefault, SearchDefaultAction, SearchItem, SearchKind,
        SearchLive, SearchPage, SearchSeason, SearchUser, SearchVideo, UserKind, UserSort,
        VideoDuration, VideoRegion,
    },
    segments::{
        CommunitySegment, ConnectionError, Interval, PgcKind, PgcSegment, SegmentSpec, Segments,
        Vote as SegmentVote,
    },
    sessions::Sessions,
    snapshots::{
        SnapshotLookup, SnapshotPolicy, SnapshotScope, SnapshotStats, SnapshotStore, SnapshotWrite,
    },
    space::UserLevel,
    streams::{
        AudioQuality, AudioTrack, AudioTranslation, CdnEndpoint, CdnMeasurement, Codec,
        LiveArea as StreamLiveArea, LiveContainer, LiveQuality, LiveRoom, LiveRoomInfo,
        LiveSourceMetadata, LiveStream, PlaybackAccess, PlaybackRestriction, QualityAvailability,
        StreamCatalog, StreamOptions, StreamsPort, TranslationCode, TranslationLanguage,
        VideoFormat, VideoManifest, VideoQuality, VideoSource, audio_rank, quality_distance,
    },
    subtitles::{OnlineTrack, SubtitleFormat, Subtitles},
    timeline::{Chapter, Heatmap, SpriteGrid, Storyboard, Timeline, WatchedIntervals},
    updates::{
        DownloadOutcome, DownloadProgress, Package, PackageKind, Release, UpdateChannel,
        UpdatePlatform, Updates,
    },
    video::{
        CoinAmount, NotePage, Relation, Staff, Tag, TripleOutcome, VideoAccount, VideoActions,
        VideoInsights, VideoStats, VideoTarget, Vote as VideoVote, VoteAction,
    },
    watch_sync::{
        RecentWatchPage, RecentWatches, SeasonHeartbeat, SeasonWatch, WatchRemote, WatchReport,
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use http::HeaderValue;
use media_core::{
    playback::PlayerOptions,
    source::{AudioResourceKey, LocalMedia, Media, MediaCandidate, TrackVolume},
    subtitles::{Cue, TextFormat},
    time::Instant,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::{
    live_sessions::{
        LiveInteractionSession, LiveMessagesSession, LiveOwnSpaceSession, LiveSpaceSession,
    },
    live_ws::start_live_events,
    store::BrowserLocalStore,
};

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "giligili_host")]
unsafe extern "C" {
    fn giligili_bili_request(ptr: *const u8, len: usize) -> usize;
    fn giligili_bili_read(out_ptr: *mut u8, out_len: usize);
}

#[derive(Deserialize)]
pub(crate) struct BridgeReply {
    ok: bool,
    status: u16,
    body: String,
    #[serde(default)]
    set_cookie: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

fn decode_bridge_reply(buf: &[u8]) -> Result<BridgeReply, RequestError> {
    let parsed: BridgeReply = serde_json::from_slice(buf)
        .map_err(|_| RequestError::InvalidResponse(String::from("代理响应解析失败。")))?;
    if !parsed.ok {
        return Err(RequestError::Retryable(
            parsed
                .error
                .unwrap_or_else(|| format!("代理请求失败（HTTP {}）", parsed.status)),
        ));
    }
    Ok(parsed)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn call_bili_proxy_opts(
    api_base: &str,
    target: &str,
    method: &str,
    path_and_query: &str,
    cookie: Option<&HeaderValue>,
    body: Option<&str>,
    wbi: bool,
    json_body: bool,
    binary: bool,
    referer: Option<&str>,
) -> Result<BridgeReply, RequestError> {
    let cookie_str = cookie.and_then(|h| h.to_str().ok()).unwrap_or("");
    let req = json!({
        "apiBase": api_base,
        "target": target,
        "method": method,
        "path": path_and_query,
        "cookie": cookie_str,
        "body": body,
        "wbi": wbi,
        "contentType": if json_body { "json" } else { "form" },
        "binary": binary,
        "referer": referer,
    });
    let payload = req.to_string();
    #[cfg(target_arch = "wasm32")]
    {
        let resp_len = unsafe { giligili_bili_request(payload.as_ptr(), payload.len()) };
        if resp_len == 0 || resp_len > 20 * 1024 * 1024 {
            return Err(RequestError::Retryable(String::from(
                "未能连接 B 站网页代理服务，请确认 companion server 已启动。",
            )));
        }
        let mut buf = vec![0_u8; resp_len];
        unsafe { giligili_bili_read(buf.as_mut_ptr(), resp_len) };
        decode_bridge_reply(&buf)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if payload.is_empty() {
            return decode_bridge_reply(b"");
        }
        Err(RequestError::Unavailable(String::from(
            "浏览器实时代理仅在 Wasm 环境启用。",
        )))
    }
}

pub(crate) fn call_bili_proxy(
    api_base: &str,
    target: &str,
    method: &str,
    path_and_query: &str,
    cookie: Option<&HeaderValue>,
    form_body: Option<&str>,
    wbi: bool,
) -> Result<BridgeReply, RequestError> {
    call_bili_proxy_opts(
        api_base,
        target,
        method,
        path_and_query,
        cookie,
        form_body,
        wbi,
        false,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn call_bili_json_raw_opts(
    api_base: &str,
    target: &str,
    method: &str,
    path_and_query: &str,
    cookie: Option<&HeaderValue>,
    body: Option<&str>,
    wbi: bool,
    json_body: bool,
    referer: Option<&str>,
) -> Result<(Value, Option<String>), RequestError> {
    let reply = call_bili_proxy_opts(
        api_base,
        target,
        method,
        path_and_query,
        cookie,
        body,
        wbi,
        json_body,
        false,
        referer,
    )?;
    let root: Value = serde_json::from_str(&reply.body)
        .map_err(|_| RequestError::InvalidResponse(String::from("B 站接口返回非 JSON 数据。")))?;
    Ok((root, reply.set_cookie))
}

fn map_bili_code_error(code: i64, msg: &str) -> RequestError {
    match code {
        -101 => RequestError::SignIn(String::from("请先登录 B 站账号。")),
        -352 | -412 => RequestError::RiskControl,
        -403 => RequestError::PermissionDenied,
        _ => RequestError::Unavailable(format!("{msg}（{code}）")),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn call_bili_json_opts(
    api_base: &str,
    target: &str,
    method: &str,
    path_and_query: &str,
    cookie: Option<&HeaderValue>,
    body: Option<&str>,
    wbi: bool,
    json_body: bool,
    referer: Option<&str>,
) -> Result<(Value, Option<String>), RequestError> {
    let (root, set_cookie) = call_bili_json_raw_opts(
        api_base,
        target,
        method,
        path_and_query,
        cookie,
        body,
        wbi,
        json_body,
        referer,
    )?;
    let code = root.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = root
            .get("message")
            .or_else(|| root.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("请求被拒绝");
        return Err(map_bili_code_error(code, msg));
    }
    let payload = root
        .get("data")
        .or_else(|| root.get("result"))
        .cloned()
        .unwrap_or(Value::Null);
    Ok((payload, set_cookie))
}

fn call_bili_json(
    api_base: &str,
    target: &str,
    method: &str,
    path_and_query: &str,
    cookie: Option<&HeaderValue>,
    form_body: Option<&str>,
    wbi: bool,
) -> Result<(Value, Option<String>), RequestError> {
    call_bili_json_opts(
        api_base,
        target,
        method,
        path_and_query,
        cookie,
        form_body,
        wbi,
        false,
        None,
    )
}

fn encode_form_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        ser.append_pair(k, v);
    }
    ser.finish()
}

fn now_unix_secs() -> i64 {
    media_core::time::system_now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or_else(|| (media_core::time::unix_ms() / 1000.0) as i64)
}

fn normalize_https_url(raw_url: &str) -> Option<Url> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_owned()
    };
    Url::parse(&normalized).ok()
}

fn is_already_proxied(base: &str, trimmed: &str) -> bool {
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        if base.is_empty() {
            return true;
        }
        return trimmed == base || trimmed.starts_with(&format!("{base}/")) || trimmed.starts_with("/demo-media/");
    }
    !base.is_empty() && (trimmed == base || trimmed.starts_with(&format!("{base}/")))
}

fn proxy_media_url(media_base: &str, raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let base = media_base.trim_end_matches('/');
    if is_already_proxied(base, trimmed) {
        return Some(trimmed.to_owned());
    }
    let parsed = normalize_https_url(trimmed)?;
    let host = parsed.host_str()?;
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let mut out = format!("{base}/{authority}{}", parsed.path());
    if let Some(q) = parsed.query()
        && !q.is_empty()
    {
        out.push('?');
        out.push_str(q);
    }
    Some(out)
}

fn proxy_live_media_url(media_base: &str, raw_url: &str) -> Option<String> {
    let mut proxied = proxy_media_url(media_base, raw_url)?;
    let has_ref = proxied
        .split_once('?')
        .is_some_and(|(_, q)| q.split('&').any(|part| part.split_once('=').map_or(part, |(k, _)| k) == "__ref"));
    if !has_ref {
        if proxied.contains('?') {
            proxied.push_str("&__ref=live");
        } else {
            proxied.push_str("?__ref=live");
        }
    }
    Some(proxied)
}

pub(crate) fn proxy_image_url(media_base: &str, raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let base = media_base.trim_end_matches('/');
    if is_already_proxied(base, trimmed) {
        return Some(trimmed.to_owned());
    }
    let parsed = normalize_https_url(trimmed)?;
    let host = parsed.host_str()?;
    let clean_path = parsed.path().split('@').next().unwrap_or(parsed.path());
    if clean_path.contains("..") || clean_path.contains('\\') {
        return None;
    }
    Some(format!("{base}/{host}{clean_path}"))
}

pub(crate) fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

pub(crate) fn parse_duration_text(text: &str) -> Option<u64> {
    let mut parts = text.trim().split(':');
    let first: u64 = parts.next()?.parse().ok()?;
    let second: u64 = parts.next()?.parse().ok()?;
    if let Some(third) = parts.next() {
        let t: u64 = third.parse().ok()?;
        Some(first * 3600 + second * 60 + t)
    } else {
        Some(first * 60 + second)
    }
}

pub(crate) fn parse_u64_field(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
}

const fn nz64(v: u64) -> NonZeroU64 {
    match NonZeroU64::new(v) {
        Some(x) => x,
        None => NonZeroU64::MIN,
    }
}

const fn nz32(v: u32) -> NonZeroU32 {
    match NonZeroU32::new(v) {
        Some(x) => x,
        None => NonZeroU32::MIN,
    }
}

fn unsupported(feature: &str) -> RequestError {
    RequestError::Unavailable(format!("浏览器实时模式暂不支持{feature}。"))
}

fn danmaku_segment_index(position: Duration) -> u64 {
    position.as_secs() / 360 + 1
}

fn parse_advanced_danmaku(content: &str, layer: DanmakuLayer) -> Option<DanmakuAdvanced> {
    let values: Vec<Value> = serde_json::from_str(content)
        .or_else(|_| serde_json::from_str(&content.replace('\n', "\\n").replace('\r', "\\r")))
        .ok()?;
    let number = |index: usize| {
        let value: &Value = values.get(index)?;
        value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse().ok())
            .filter(|v: &f64| v.is_finite())
    };
    let absolute = |value: f64| {
        let value = value as f32;
        value.is_finite().then_some(value)
    };
    let coordinate = |index: usize| {
        let value = number(index)?;
        if value > 0. && value < 1. {
            Some(DanmakuCoordinate::Relative(value as f32))
        } else {
            absolute(value).map(DanmakuCoordinate::Absolute)
        }
    };
    let endpoints = |start: Option<DanmakuCoordinate>, end: Option<DanmakuCoordinate>| {
        let start = start.or(end).unwrap_or(DanmakuCoordinate::Absolute(0.));
        (start, end.unwrap_or(start))
    };
    let parse_path = |raw: &str| {
        let coord = |s: &str| absolute(s.trim().parse().ok()?);
        let points = raw
            .strip_prefix('M')?
            .split('L')
            .map(|pair| {
                let (x, y) = pair.split_once(',')?;
                Some([coord(x)?, coord(y)?])
            })
            .collect::<Option<Vec<_>>>()?;
        DanmakuPolyline::new(points)
    };
    let trajectory = match values.get(14).and_then(Value::as_str).map(str::trim) {
        Some(path) if !path.is_empty() => DanmakuTrajectory::Path(parse_path(path)?),
        _ => {
            let (x, end_x) = endpoints(coordinate(0), coordinate(7));
            let (y, end_y) = endpoints(coordinate(1), coordinate(8));
            DanmakuTrajectory::Line {
                from: [x, y],
                to: [end_x, end_y],
            }
        }
    };
    let alpha_at = |value: &str| {
        value
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|a| a.is_finite())
            .map(|a| a.clamp(0., 1.))
    };
    let alpha = if let Some(raw) = values.get(2)?.as_str() {
        if let Some((start, end)) = raw.split_once('-') {
            (alpha_at(start)?, alpha_at(end)?)
        } else {
            let a = alpha_at(raw)?;
            (a, a)
        }
    } else {
        let a = number(2)?.clamp(0., 1.) as f32;
        (a, a)
    };
    let duration = number(3).filter(|d| *d > 0.)?;
    let text = values.get(4)?.as_str()?.trim_end();
    if text.trim().is_empty() {
        return None;
    }
    let flag = |index: usize, default: bool| match values.get(index) {
        Some(Value::Bool(f)) => *f,
        Some(Value::String(raw)) if raw.trim().eq_ignore_ascii_case("true") => true,
        Some(_) => number(index) == Some(1.),
        None => default,
    };
    let family = values
        .get(12)
        .and_then(Value::as_str)
        .map(|name| name.trim().trim_matches(['\'', '"']).trim())
        .filter(|name| !name.is_empty() && !name.contains(char::is_control))
        .map(str::to_owned);
    let degrees = |index: usize| (number(index).unwrap_or(0.) % 360.) as f32;
    Some(DanmakuAdvanced {
        layer,
        text: text.replace("\r\n", "\n").replace('\r', "\n"),
        family,
        trajectory,
        alpha,
        duration,
        travel: number(9).map_or(0.5, |ms| ms / 1000.).max(0.),
        delay: number(10).map_or(0., |ms| ms / 1000.).max(0.),
        ease_in: flag(13, false),
        outline: flag(11, true),
        rotation: degrees(5),
        horizontal_scale: degrees(6).to_radians().cos(),
    })
}

fn parse_danmaku_rows(body: &str) -> Vec<Danmaku> {
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let rows = parsed
        .as_array()
        .or_else(|| parsed.get("data").and_then(Value::as_array));
    let Some(arr) = rows else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let pos_secs = row.get("time")?.as_f64()?;
            let position = Duration::from_secs_f64(pos_secs.max(0.0));
            let mode_num = row.get("mode").and_then(Value::as_i64).unwrap_or(1);
            let mode = match mode_num {
                4 => DanmakuMode::Bottom,
                5 => DanmakuMode::Top,
                6 => DanmakuMode::Reverse,
                7 => DanmakuMode::Advanced,
                _ => DanmakuMode::Scroll,
            };
            let color = u32::try_from(
                row.get("color")
                    .and_then(parse_u64_field)
                    .unwrap_or(0xFFFFFF),
            )
            .unwrap_or(0xFFFFFF);
            let id = row
                .get("id")
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new)
                .unwrap_or_else(|| nz64(u64::try_from(i + 1).unwrap_or(1)));
            let font_size = row
                .get("size")
                .and_then(parse_u64_field)
                .and_then(|n| u32::try_from(n).ok())
                .and_then(NonZeroU32::new)
                .or(Some(nz32(25)));
            let user_hash = row
                .get("senderHash")
                .and_then(Value::as_str)
                .and_then(|s| u32::from_str_radix(s.trim(), 16).ok().map(UserHash::new));
            let text = row.get("text")?.as_str()?.to_owned();
            let advanced = (mode == DanmakuMode::Advanced)
                .then(|| {
                    parse_advanced_danmaku(
                        &text,
                        DanmakuLayer {
                            segment: danmaku_segment_index(position),
                            order: i,
                        },
                    )
                    .map(Arc::new)
                })
                .flatten();
            Some(Danmaku {
                id,
                position,
                mode,
                font_size,
                color,
                colorful: false,
                likes: 0,
                user_hash,
                text,
                advanced,
                picture: None,
                weight: 8,
            })
        })
        .collect()
}

const DYNAMIC_FEATURES: &str = "itemOpusStyle,listOnlyfans,opusBigCover,onlyfansVote,decorationCard,onlyfansAssetsV2,forwardListHidden,ugcDelete,onlyfansQaCard,commentsNewVersion,avatarAutoTheme,sunflowerStyle,cardsEnhance,eva3CardOpus,eva3CardVideo,eva3CardComment,eva3CardVote,eva3CardUser";
const DYNAMIC_DETAIL_FEATURES: &str = "itemOpusStyle,opusBigCover,onlyfansVote,endFooterHidden,decorationCard,onlyfansAssetsV2,ugcDelete,onlyfansQaCard,editable,opusPrivateVisible,avatarAutoTheme,sunflowerStyle,cardsEnhance,eva3CardOpus,eva3CardVideo,eva3CardComment,eva3CardVote,eva3CardUser";
const DYNAMIC_OPUS_FEATURES: &str = "onlyfansVote,onlyfansAssetsV2,onlyfansOpusCard,decorationCard,htmlNewStyle,ugcDelete,editable,opusPrivateVisible,opusTribeeApprovedThread,opusTribeeRejectThread,opusTribeeFeatured,opusTribeeModifyCategory,opusTribeeRemoveThread,opusTribeeCoin,tribeeEdit,avatarAutoTheme,avatarTypeOpus,sunflowerStyle,articleEnhance,cardsEnhance,eva3CardOpus,eva3CardVideo,eva3CardComment,eva3CardVote,eva3CardUser";
const DYNAMIC_GOODS_NODE: &str = "RICH_TEXT_NODE_TYPE_GOODS";

fn dyn_array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn dyn_text(value: &Value) -> Option<&str> {
    value.as_str().filter(|t| !t.trim().is_empty())
}

fn dyn_first_text<'a>(values: &[&'a Value]) -> Option<&'a str> {
    values.iter().find_map(|v| dyn_text(v))
}

fn dyn_number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.trim().parse().ok())
}

fn dyn_ident(value: &Value) -> Option<NonZeroU64> {
    NonZeroU64::new(dyn_number(value)?)
}

fn dyn_flag(value: &Value) -> bool {
    value.as_bool() == Some(true) || dyn_number(value) == Some(1)
}

fn dyn_web_url(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let url = if trimmed.starts_with("//") {
        Url::parse(&format!("https:{trimmed}")).ok()?
    } else if trimmed.starts_with('/') {
        Url::parse("https://www.bilibili.com/").ok()?.join(trimmed).ok()?
    } else {
        Url::parse(trimmed).ok()?
    };
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn dyn_content_url(raw: &str) -> Option<Url> {
    if let Some(url) = dyn_web_url(raw) {
        return Some(url);
    }
    if let Some(LinkTarget::Short(url)) = LinkTarget::from_web(raw) {
        return Some(url);
    }
    LinkTarget::parse_app_url(raw)?;
    Url::parse(raw.trim()).ok()
}

fn dyn_video_url(bvid: &Value, aid: &Value) -> Option<Url> {
    if let Some(bvid) = dyn_text(bvid).and_then(Bvid::parse) {
        return dyn_web_url(&format!("https://www.bilibili.com/video/{bvid}"));
    }
    dyn_web_url(&format!("https://www.bilibili.com/video/av{}", dyn_ident(aid)?))
}

fn dyn_live_url(id: &Value) -> Option<Url> {
    dyn_web_url(&format!("https://live.bilibili.com/{}", dyn_ident(id)?))
}

fn dyn_asset(media_base: &str, value: &Value) -> Option<String> {
    proxy_image_url(media_base, dyn_text(value)?)
}

fn dyn_picture(media_base: &str, item: &Value) -> Option<Picture> {
    let url = dyn_asset(media_base, &item["url"])
        .or_else(|| dyn_asset(media_base, &item["src"]))?;
    let motion = dyn_first_text(&[&item["live_url"], &item["live_video_url"]]).and_then(|u| {
        proxy_media_url(media_base, u)
            .and_then(|p| Url::parse(&p).ok())
            .or_else(|| dyn_web_url(u))
    });
    Some(Picture {
        url,
        width: dyn_number(&item["width"])
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        height: dyn_number(&item["height"])
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        motion,
    })
}

fn dyn_topic(item: &Value) -> Option<Topic> {
    let name = dyn_text(&item["name"])?
        .trim()
        .trim_matches(['#', '＃'])
        .trim();
    if name.is_empty() {
        return None;
    }
    Some(Topic {
        id: dyn_ident(&item["id"])?,
        name: name.to_owned(),
    })
}

fn dyn_person(media_base: &str, item: &Value) -> Option<Person> {
    let id = dyn_ident(&item["mid"]).or_else(|| dyn_ident(&item["uid"]))?;
    Some(Person {
        id,
        name: dyn_first_text(&[&item["name"], &item["uname"]])
            .map(str::to_owned)
            .unwrap_or_else(|| id.to_string()),
        avatar: dyn_asset(media_base, &item["face"]),
    })
}

fn dyn_segment(media_base: &str, node: &Value) -> Option<DynamicSegment> {
    let kind = node["type"].as_str().unwrap_or_default();
    if kind == "RICH_TEXT_NODE_TYPE_TEXT" {
        return node["text"]
            .as_str()
            .or_else(|| node["orig_text"].as_str())
            .filter(|t| !t.is_empty())
            .map(|t| DynamicSegment::Text(t.to_owned()));
    }
    let label = dyn_first_text(&[&node["text"], &node["orig_text"]])?;
    let id = dyn_ident(&node["rid"]);
    let url = dyn_text(&node["jump_url"]).and_then(dyn_content_url);
    let make_link = |label: &str, url: Option<Url>| match url {
        Some(url) => DynamicSegment::Link {
            label: label.to_owned(),
            url,
        },
        None => DynamicSegment::Text(label.to_owned()),
    };
    match kind {
        "RICH_TEXT_NODE_TYPE_VOTE" => None,
        "RICH_TEXT_NODE_TYPE_LOTTERY" => Some(DynamicSegment::Lottery {
            label: label.to_owned(),
            url,
        }),
        "RICH_TEXT_NODE_TYPE_EMOJI" => {
            let emoji = &node["emoji"];
            let emoji_url = dyn_first_text(&[
                &emoji["icon_url"],
                &emoji["gif_url"],
                &emoji["webp_url"],
            ])
            .and_then(|u| proxy_image_url(media_base, u));
            let size = if dyn_number(&emoji["size"]).unwrap_or(1) >= 2 {
                EmoteSize::Large
            } else {
                EmoteSize::Small
            };
            Some(DynamicSegment::Emoji {
                token: dyn_text(&node["orig_text"]).unwrap_or(label).to_owned(),
                url: emoji_url,
                size,
            })
        }
        "RICH_TEXT_NODE_TYPE_AT" if id.is_some() => Some(DynamicSegment::Mention(Person {
            id: id?,
            name: label.trim().trim_start_matches('@').to_owned(),
            avatar: None,
        })),
        "RICH_TEXT_NODE_TYPE_TOPIC" => {
            let topic_id = id.or_else(|| {
                url.as_ref()?
                    .query_pairs()
                    .find_map(|(k, v)| (k == "topic_id").then(|| v.parse().ok()).flatten())
            });
            topic_id
                .map(|id| {
                    DynamicSegment::Topic(Topic {
                        id,
                        name: label.trim().trim_matches('#').to_owned(),
                    })
                })
                .or_else(|| {
                    Some(DynamicSegment::Text(
                        dyn_text(&node["orig_text"]).unwrap_or(label).to_owned(),
                    ))
                })
        }
        "RICH_TEXT_NODE_TYPE_BV" | "RICH_TEXT_NODE_TYPE_AV" => {
            Some(make_link(label, url.or_else(|| dyn_video_url(&node["rid"], &node["rid"]))))
        }
        _ => Some(make_link(label, url.or_else(|| dyn_content_url(label)))),
    }
}

fn dyn_video_kind(card: &Value) -> DynamicMediaKind {
    let count = |value: &Value| {
        dyn_text(value)
            .map(str::to_owned)
            .or_else(|| dyn_number(value).map(|n| n.to_string()))
    };
    let duration = dyn_number(&card["duration"])
        .or_else(|| parse_duration_text(dyn_text(&card["duration_text"])?))
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs);
    DynamicMediaKind::Video {
        duration,
        views: count(&card["stat"]["play"]),
        danmaku: count(&card["stat"]["danmaku"]),
    }
}

fn dyn_media_card(media_base: &str, card: &Value, fallback: Option<Url>) -> Option<DynamicMedia> {
    let label = dyn_first_text(&[
        &card["title"],
        &card["name"],
        &card["tips"],
        &card["hint_message"],
        &card["desc"],
    ])?;
    let target = dyn_first_text(&[&card["jump_url"], &card["button"]["jump_url"]])
        .and_then(dyn_content_url)
        .or(fallback);
    let game = card["desc1"].as_str() == Some("游戏")
        || target
            .as_ref()
            .and_then(Url::host_str)
            .is_some_and(|h| h == "biligame.com" || h.ends_with(".biligame.com"));
    let cover = dyn_asset(media_base, &card["cover"])
        .or_else(|| dyn_array(&card["covers"]).iter().find_map(|c| dyn_asset(media_base, c)));
    Some(DynamicMedia {
        owner: None,
        label: label.to_owned(),
        target,
        cover,
        kind: if game {
            DynamicMediaKind::GameShare
        } else {
            DynamicMediaKind::Other
        },
    })
}

fn dyn_additional_media(media_base: &str, extra: &Value) -> Option<DynamicMedia> {
    if let Some(mut m) = dyn_media_card(media_base, &extra["ugc"], None) {
        m.kind = dyn_video_kind(&extra["ugc"]);
        return Some(m);
    }
    if let Some(mut m) = dyn_media_card(media_base, &extra["common"], None) {
        m.kind = DynamicMediaKind::Attachment(match m.kind {
            DynamicMediaKind::GameShare => AttachmentKind::Game,
            _ => AttachmentKind::Common,
        });
        return Some(m);
    }
    if let Some(m) = dyn_media_card(media_base, &extra["match"]["match_info"], None) {
        return Some(m);
    }
    if let Some(mut m) = dyn_media_card(media_base, &extra["upower_lottery"], None) {
        m.kind = DynamicMediaKind::Attachment(AttachmentKind::SupporterLottery);
        return Some(m);
    }
    if let Some(m) = dyn_media_card(media_base, &extra["vote"], None) {
        return Some(m);
    }
    if let Some(mut m) = dyn_array(&extra["goods"]["items"])
        .iter()
        .find_map(|card| dyn_media_card(media_base, card, None))
    {
        m.kind = DynamicMediaKind::Attachment(AttachmentKind::Product);
        return Some(m);
    }
    None
}

fn dyn_media(
    media_base: &str,
    major: &Value,
    extra: &Value,
    author: Option<&Person>,
) -> Option<DynamicMedia> {
    for kind in [
        "archive",
        "ugc_season",
        "pgc",
        "courses",
        "live",
        "article",
        "music",
        "common",
        "upower_common",
        "medialist",
        "blocked",
        "none",
    ] {
        let card = &major[kind];
        if !card.is_object() {
            continue;
        }
        let fallback = match kind {
            "archive" | "ugc_season" => dyn_video_url(&card["bvid"], &card["aid"]),
            "pgc" => dyn_ident(&card["epid"])
                .and_then(|id| dyn_web_url(&format!("https://www.bilibili.com/bangumi/play/ep{id}"))),
            "live" => dyn_live_url(&card["id"]),
            "article" => dyn_ident(&card["id"])
                .and_then(|id| dyn_web_url(&format!("https://www.bilibili.com/read/cv{id}"))),
            "music" => dyn_ident(&card["id"])
                .and_then(|id| dyn_web_url(&format!("https://www.bilibili.com/audio/au{id}"))),
            _ => None,
        };
        if let Some(mut m) = dyn_media_card(media_base, card, fallback) {
            if kind == "archive" {
                m.owner = author.cloned();
            }
            if matches!(kind, "archive" | "ugc_season" | "pgc") {
                m.kind = dyn_video_kind(card);
            }
            return Some(m);
        }
    }
    if let Some(live) = dyn_first_text(&[
        &major["live_rcmd"]["content"],
        &major["subscription_new"]["live_rcmd"]["content"],
    ])
    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
    .and_then(|parsed| {
        dyn_media_card(
            media_base,
            &parsed["live_play_info"],
            dyn_live_url(&parsed["live_play_info"]["room_id"]),
        )
    }) {
        return Some(live);
    }
    dyn_additional_media(media_base, extra)
}

fn dyn_original_media(item: &Value, id: DynamicId) -> Option<DynamicMedia> {
    let url = dyn_text(&item["basic"]["jump_url"]).and_then(dyn_content_url)?;
    if matches!(
        item["type"].as_str(),
        Some("DYNAMIC_TYPE_DRAW" | "DYNAMIC_TYPE_WORD" | "DYNAMIC_TYPE_FORWARD")
    ) && url.port().is_none()
        && CommentSource::from_url(&url) == Some(CommentSource::Dynamic(id.0))
        && CommentAnchor::parse(&url).is_none()
    {
        return None;
    }
    Some(DynamicMedia {
        owner: None,
        label: String::from("查看内容"),
        target: Some(url),
        cover: None,
        kind: DynamicMediaKind::Other,
    })
}

fn dyn_reservation(card: &Value) -> Option<Reservation> {
    let id = dyn_ident(&card["rid"])?;
    let button = &card["button"];
    let btn_u32 = |key: &str| dyn_number(&button[key]).and_then(|v| u32::try_from(v).ok());
    let control = if let Some(url) =
        dyn_first_text(&[&button["jump_url"], &card["jump_url"]]).and_then(dyn_content_url)
    {
        ReservationControl::Link {
            url,
            label: dyn_text(&button["jump_style"]["text"])
                .unwrap_or("查看直播")
                .to_owned(),
        }
    } else if card["state"] == -1 || card["state"].as_str() == Some("-1") {
        ReservationControl::Unavailable(String::from("预约已结束"))
    } else if dyn_flag(&button["uncheck"]["disable"]) {
        ReservationControl::Unavailable(
            dyn_text(&button["uncheck"]["text"])
                .unwrap_or("暂不可预约")
                .to_owned(),
        )
    } else if let (Some(status), Some(checked_status)) = (btn_u32("status"), btn_u32("type")) {
        ReservationControl::Toggle(ReservationToggle {
            status,
            checked_status,
            check_label: dyn_text(&button["check"]["text"])
                .unwrap_or("已预约")
                .to_owned(),
            uncheck_label: dyn_text(&button["uncheck"]["text"])
                .unwrap_or("预约")
                .to_owned(),
        })
    } else {
        ReservationControl::Unavailable(String::from("暂不可预约"))
    };
    Some(Reservation {
        id,
        title: dyn_text(&card["title"]).unwrap_or("直播预约").to_owned(),
        time: dyn_text(&card["desc1"]["text"]).map(str::to_owned),
        participation: dyn_text(&card["desc2"]["text"]).map(str::to_owned),
        total: dyn_number(&card["reserve_total"]),
        control,
    })
}

fn dyn_append_paragraph(
    body: &mut Vec<DynamicSegment>,
    paragraph: impl IntoIterator<Item = DynamicSegment>,
) {
    let mut iter = paragraph.into_iter();
    if let Some(first) = iter.next() {
        if !body.is_empty() {
            body.push(DynamicSegment::Text(String::from("\n\n")));
        }
        body.push(first);
        body.extend(iter);
    }
}

fn dyn_opus_paragraph(
    media_base: &str,
    paragraph: &Value,
    body: &mut Vec<DynamicSegment>,
    pictures: &mut Vec<Picture>,
) {
    for section in [&paragraph["text"], &paragraph["heading"]]
        .into_iter()
        .chain(dyn_array(&paragraph["list"]["items"]))
    {
        let nodes = dyn_array(&section["nodes"]).iter().filter_map(|node| {
            dyn_first_text(&[&node["word"]["words"], &node["formula"]["latex_content"]])
                .map(|t| DynamicSegment::Text(t.to_owned()))
                .or_else(|| dyn_segment(media_base, &node["rich"]))
        });
        dyn_append_paragraph(body, nodes);
    }
    dyn_append_paragraph(
        body,
        dyn_text(&paragraph["code"]["content"]).map(|c| DynamicSegment::Text(c.to_owned())),
    );
    pictures.extend(
        dyn_array(&paragraph["pic"]["pics"])
            .iter()
            .filter_map(|p| dyn_picture(media_base, p)),
    );
    for child in dyn_array(&paragraph["blockquote"]["children"]).iter().chain(
        dyn_array(&paragraph["list"]["children"])
            .iter()
            .flat_map(|section| dyn_array(&section["children"])),
    ) {
        dyn_opus_paragraph(media_base, child, body, pictures);
    }
}

fn apply_dynamic_opus(media_base: &str, post: &mut Post, item: &Value) {
    let mut body = Vec::new();
    let mut pictures = Vec::new();
    for module in dyn_array(&item["modules"]) {
        if let Some(title) = dyn_text(&module["module_title"]["text"]) {
            post.title = title.to_owned();
        }
        if post.topic.is_none()
            && let Some(t) = dyn_topic(&module["module_topic"])
        {
            post.topic = Some(t);
        }
        for paragraph in dyn_array(&module["module_content"]["paragraphs"]) {
            for node in dyn_array(&paragraph["text"]["nodes"]) {
                let rich = &node["rich"];
                post.commercial |= rich["type"].as_str() == Some(DYNAMIC_GOODS_NODE);
                if post.vote.is_none() && rich["type"].as_str() == Some("RICH_TEXT_NODE_TYPE_VOTE")
                {
                    post.vote = dyn_ident(&rich["rid"]);
                    post.vote_title =
                        dyn_first_text(&[&rich["orig_text"], &rich["text"]]).map(str::to_owned);
                }
            }
            dyn_opus_paragraph(media_base, paragraph, &mut body, &mut pictures);
        }
        pictures.extend(
            dyn_array(&module["module_top"]["display"]["album"]["pics"])
                .iter()
                .filter_map(|p| dyn_picture(media_base, p)),
        );
    }
    if !body.is_empty() {
        post.body = body;
    }
    for pic in pictures {
        if !post.pictures.iter().any(|old| old.url == pic.url) {
            post.pictures.push(pic);
        }
    }
    post.full_text_in_opus = false;
}

fn parse_dynamic_post(media_base: &str, item: &Value) -> Option<Post> {
    let id = DynamicId(dyn_ident(&item["id_str"])?);
    let modules = &item["modules"];
    let m_author = &modules["module_author"];
    let m_dyn = &modules["module_dynamic"];
    let major = &m_dyn["major"];
    let opus = &major["opus"];
    let extra = &m_dyn["additional"];
    let desc = &m_dyn["desc"];

    let (description, caption) = if opus["summary"].is_object() {
        (&opus["summary"], dyn_text(&desc["text"]))
    } else {
        (desc, None)
    };
    let nodes = dyn_array(&description["rich_text_nodes"]);
    let vote_node = nodes
        .iter()
        .find(|n| n["type"].as_str() == Some("RICH_TEXT_NODE_TYPE_VOTE"));
    let mut body: Vec<DynamicSegment> = nodes
        .iter()
        .filter_map(|n| dyn_segment(media_base, n))
        .collect();
    if nodes.is_empty()
        && let Some(summary) = dyn_text(&description["text"])
    {
        body.push(DynamicSegment::Text(summary.to_owned()));
    }
    let pictures: Vec<Picture> = dyn_array(&opus["pics"])
        .iter()
        .chain(dyn_array(&major["draw"]["items"]))
        .chain(nodes.iter().flat_map(|n| dyn_array(&n["pics"])))
        .filter_map(|p| dyn_picture(media_base, p))
        .collect();

    let stat = &modules["module_stat"];
    let fold = &modules["module_fold"];
    let folded_ids: Vec<DynamicId> = dyn_array(&fold["ids"])
        .iter()
        .filter_map(dyn_ident)
        .map(DynamicId)
        .filter(|child| *child != id)
        .collect();
    let folded = dyn_text(&fold["statement"])
        .map(str::to_owned)
        .or_else(|| (!folded_ids.is_empty()).then(|| format!("展开 {} 条动态", folded_ids.len())));

    let basic = &item["basic"];
    let published = dyn_text(&m_author["pub_time"])
        .map(str::to_owned)
        .or_else(|| {
            let ts = i64::try_from(dyn_number(&m_author["pub_ts"])?).ok()?;
            let tz = FixedOffset::east_opt(8 * 3600)?;
            Some(
                DateTime::from_timestamp(ts, 0)?
                    .with_timezone(&tz)
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
            )
        })
        .unwrap_or_default();
    let author = dyn_person(media_base, m_author);
    let media = dyn_media(media_base, major, extra, author.as_ref())
        .or_else(|| dyn_original_media(item, id));

    let comment_subject = dyn_ident(&basic["comment_id_str"])
        .or_else(|| dyn_ident(&basic["comment_id"]))
        .zip(
            dyn_number(&basic["comment_type"])
                .and_then(|kind| u32::try_from(kind).ok())
                .filter(|kind| *kind != 0),
        )
        .map(|(oid, kind_num)| {
            let kind = match kind_num {
                1 => SubjectKind::Video,
                11 => SubjectKind::Album,
                12 => SubjectKind::Article,
                other => SubjectKind::Other(other),
            };
            Subject { kind, oid }
        });

    Some(Post {
        id,
        author,
        published,
        published_action: dyn_text(&m_author["pub_action"]).map(str::to_owned),
        title: dyn_text(&opus["title"]).unwrap_or_default().to_owned(),
        body,
        caption: caption.map(str::to_owned),
        commercial: extra["type"].as_str() == Some("ADDITIONAL_TYPE_GOODS")
            || nodes
                .iter()
                .chain(dyn_array(&desc["rich_text_nodes"]))
                .any(|n| n["type"].as_str() == Some(DYNAMIC_GOODS_NODE)),
        pictures,
        topic: dyn_topic(&m_dyn["topic"]),
        original: parse_dynamic_post(media_base, &item["orig"]).map(Box::new),
        media,
        stats: DynamicStats {
            likes: dyn_number(&stat["like"]["count"]).unwrap_or(0),
            liked: dyn_flag(&stat["like"]["status"])
                || stat["like"]["status"].as_str() == Some("STATE_LIKE"),
            comments: dyn_number(&stat["comment"]["count"]).unwrap_or(0),
            forwards: dyn_number(&stat["forward"]["count"]).unwrap_or(0),
        },
        pinned: dyn_flag(&m_author["is_top"])
            || modules["module_tag"]["text"].as_str() == Some("置顶"),
        private: m_author["icon_badge"]["text"].as_str() == Some("仅自己可见")
            || dyn_flag(&basic["private_pub"]),
        vote: dyn_ident(&extra["vote"]["vote_id"])
            .or_else(|| dyn_ident(&vote_node?["rid"])),
        vote_title: vote_node
            .and_then(|n| dyn_first_text(&[&n["orig_text"], &n["text"]]))
            .or_else(|| dyn_first_text(&[&extra["vote"]["title"], &extra["vote"]["desc"]]))
            .map(str::to_owned),
        reservation: dyn_reservation(&extra["reserve"]),
        comment_subject,
        folded,
        folded_ids,
        full_text_in_opus: dyn_array(&opus["fold_action"])
            .iter()
            .any(|action| action.as_str() == Some("全文")),
        comments_closed: dyn_flag(&stat["comment"]["forbidden"])
            || dyn_flag(&basic["close_comment"]),
        comments_selected: dyn_flag(&basic["up_choose_comment"]),
    })
}

fn dyn_matches_source(source: DynamicSource, entry: &Value) -> bool {
    let kind = entry["type"].as_str();
    match source {
        DynamicSource::TextAndImage => {
            matches!(kind, Some("DYNAMIC_TYPE_WORD" | "DYNAMIC_TYPE_DRAW"))
        }
        DynamicSource::Forward => kind == Some("DYNAMIC_TYPE_FORWARD"),
        DynamicSource::Video => {
            matches!(kind, Some("DYNAMIC_TYPE_AV" | "DYNAMIC_TYPE_UGC_SEASON"))
        }
        DynamicSource::Pgc => kind == Some("DYNAMIC_TYPE_PGC"),
        _ => true,
    }
}

pub(crate) fn parse_dynamic_feed_for_source(
    media_base: &str,
    data: &Value,
    offset: Option<&str>,
    source: DynamicSource,
) -> FeedPage {
    let topic_feed = matches!(
        source,
        DynamicSource::Topic { .. } | DynamicSource::FoldedTopic { .. }
    );
    let root = if topic_feed {
        &data["topic_card_list"]
    } else {
        data
    };
    let items: Vec<FeedItem> = dyn_array(&root["items"])
        .iter()
        .filter_map(|entry| {
            if topic_feed {
                if let Some(desc) = dyn_text(&entry["fold_card_item"]["fold_desc"]) {
                    return Some(FeedItem::Folded(desc.to_owned()));
                }
                return parse_dynamic_post(media_base, &entry["dynamic_card_item"])
                    .map(Box::new)
                    .map(FeedItem::Post);
            }
            if entry["visible"].as_bool() == Some(false) || !dyn_matches_source(source, entry) {
                return None;
            }
            parse_dynamic_post(media_base, entry)
                .map(Box::new)
                .map(FeedItem::Post)
        })
        .collect();
    let next = match source {
        DynamicSource::FoldedTopic { .. } => None,
        _ => dyn_text(&root["offset"])
            .filter(|next_off| dyn_flag(&root["has_more"]) && Some(*next_off) != offset)
            .map(str::to_owned),
    };
    let sort = &root["topic_sort_by_conf"];
    let sorts = dyn_array(&sort["all_sort_by"])
        .iter()
        .filter_map(|s| {
            Some(TopicSort {
                id: i32::try_from(s["sort_by"].as_i64()?).ok()?,
                label: dyn_text(&s["sort_name"])?.to_owned(),
            })
        })
        .collect();
    let default_sort = sort["show_sort_by"]
        .as_i64()
        .or_else(|| sort["default_sort_by"].as_i64())
        .and_then(|id| i32::try_from(id).ok());
    FeedPage {
        items,
        next,
        update_baseline: dyn_text(&root["update_baseline"]).map(str::to_owned),
        sorts,
        default_sort,
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedAccountEntry {
    mid: u64,
    name: String,
    method: LoginMethod,
    cookie: String,
    access_key: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedBlockedAuthor {
    uid: u64,
    name: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedResumeEntry {
    scope: String,
    bvid: String,
    cid: u64,
    part: u32,
    position_ms: i64,
    updated_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedSyncedResumeEntry {
    uid: u64,
    bvid: String,
    cid: u64,
    position_ms: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StoredResume {
    watch: LocalWatch,
    updated_at: i64,
}

fn resume_scope(identity: Identity) -> Option<NonZeroU64> {
    match identity {
        Identity::Guest => None,
        Identity::Saved(uid) => Some(uid),
    }
}

fn encode_scope(scope: Option<NonZeroU64>) -> String {
    match scope {
        None => String::from("guest"),
        Some(uid) => uid.to_string(),
    }
}

fn decode_scope(scope: &str) -> Option<Option<NonZeroU64>> {
    if scope == "guest" {
        Some(None)
    } else {
        scope.parse::<u64>().ok().and_then(NonZeroU64::new).map(Some)
    }
}

fn encode_progress_ms(progress: WatchProgress) -> i64 {
    match progress {
        WatchProgress::Completed => -1,
        WatchProgress::At(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
    }
}

fn decode_progress_ms(ms: i64) -> Option<WatchProgress> {
    if ms == -1 {
        Some(WatchProgress::Completed)
    } else if ms >= 0 {
        u64::try_from(ms).ok().map(|v| WatchProgress::At(Duration::from_millis(v)))
    } else {
        None
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct PersistedLiveState {
    accounts: Vec<PersistedAccountEntry>,
    selected_mid: Option<u64>,
    buvid: Option<String>,
    search_history: Vec<String>,
    search_recording: Option<bool>,
    #[serde(default)]
    resumes: Vec<(String, u64, u32, u64)>,
    #[serde(default)]
    scoped_resumes: Vec<PersistedResumeEntry>,
    #[serde(default)]
    synced_resumes: Vec<PersistedSyncedResumeEntry>,
    #[serde(default)]
    blocked_authors: Vec<PersistedBlockedAuthor>,
    #[serde(default)]
    sent_comments: HashMap<u64, Vec<String>>,
}

pub fn build_live_application(
    api_base_url: String,
    media_base_url: String,
    store: Arc<BrowserLocalStore>,
) -> Application {
    build_live_application_with_guest_ready(
        api_base_url,
        media_base_url,
        store,
        Arc::new(AtomicBool::new(false)),
    )
}

pub fn build_live_application_with_guest_ready(
    api_base_url: String,
    media_base_url: String,
    store: Arc<BrowserLocalStore>,
    guest_ready: Arc<AtomicBool>,
) -> Application {
    let persisted: PersistedLiveState = store.get_json("live_state").unwrap_or_default();
    let client_state = LiveClientState::from_persisted(persisted, store, guest_ready.clone());
    if !client_state.saved_accounts.is_empty()
        || client_state
            .buvid
            .as_ref()
            .is_some_and(|b| b.stored().contains(':'))
    {
        guest_ready.store(true, Ordering::Release);
    }
    let state = Arc::new(Mutex::new(client_state));
    let repos = LiveRepositories {
        state: state.clone(),
    };
    let remote = LiveRemote {
        api_base: api_base_url.trim_end_matches('/').to_owned(),
        media_base: media_base_url.trim_end_matches('/').to_owned(),
        image_cache: Arc::new(Mutex::new(ImageCache::default())),
        cache_generation: Arc::new(AtomicU64::new(1)),
        guest_repos: None,
        guest_ready,
        guest_gate: Arc::new(Mutex::new(GuestBootstrapState::default())),
    };
    Application::new(remote, repos, LiveBackup, LiveOfflineFiles)
        .with_snapshots(LiveSnapshots::default())
}

struct ImageCache {
    entries: HashMap<String, Arc<[u8]>>,
    total_bytes: u64,
    max_bytes: u64,
}

impl Default for ImageCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            max_bytes: 24 * 1024 * 1024,
        }
    }
}

impl ImageCache {
    fn get(&self, key: &str) -> Option<Arc<[u8]>> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: String, bytes: Arc<[u8]>) {
        let len = u64::try_from(bytes.len()).unwrap_or(0);
        if len == 0 || len > self.max_bytes {
            return;
        }
        if self.total_bytes.saturating_add(len) > self.max_bytes {
            self.entries.clear();
            self.total_bytes = 0;
        }
        if let Some(old) = self.entries.insert(key, bytes) {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(u64::try_from(old.len()).unwrap_or(0));
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

struct LiveClientState {
    store: Arc<BrowserLocalStore>,
    guest_ready: Arc<AtomicBool>,
    saved_accounts: Vec<Session>,
    selected: HashMap<Purpose, Identity>,
    buvid: Option<Buvid>,
    search_history: Vec<String>,
    search_recording: bool,
    resumes: HashMap<(Option<NonZeroU64>, Bvid), StoredResume>,
    synced_resumes: HashMap<(NonZeroU64, Bvid), WatchPoint>,
    blocked_authors: Vec<BlockedAuthor>,
    sent_comments: HashMap<NonZeroU64, Vec<String>>,
    player_options: PlayerOptions,
    playback_settings: PlaybackSettings,
}

impl LiveClientState {
    fn from_persisted(
        p: PersistedLiveState,
        store: Arc<BrowserLocalStore>,
        guest_ready: Arc<AtomicBool>,
    ) -> Self {
        let mut saved_accounts = Vec::new();
        for entry in p.accounts {
            if let Some(mid) = NonZeroU64::new(entry.mid)
                && let Some(cookies) = Cookies::parse(&entry.cookie)
            {
                saved_accounts.push(Session::new(
                    Account {
                        mid,
                        name: entry.name,
                        method: entry.method,
                    },
                    cookies,
                    entry.access_key,
                ));
            }
        }
        let default_identity = p
            .selected_mid
            .and_then(NonZeroU64::new)
            .filter(|mid| saved_accounts.iter().any(|s| s.account().mid == *mid))
            .map_or(Identity::Guest, Identity::Saved);
        let mut selected = HashMap::new();
        for purpose in Purpose::ALL {
            selected.insert(purpose, default_identity);
        }
        let buvid = p.buvid.as_deref().and_then(Buvid::from_stored);
        let mut resumes = HashMap::new();
        if !p.scoped_resumes.is_empty() {
            for entry in p.scoped_resumes {
                if let Some(scope) = decode_scope(&entry.scope)
                    && let Some(bvid) = Bvid::parse(&entry.bvid)
                    && let Some(cid) = NonZeroU64::new(entry.cid)
                    && let Some(part) = NonZeroU32::new(entry.part)
                    && let Some(progress) = decode_progress_ms(entry.position_ms)
                {
                    resumes.insert(
                        (scope, bvid),
                        StoredResume {
                            watch: LocalWatch {
                                point: WatchPoint { cid, progress },
                                part,
                            },
                            updated_at: entry.updated_at,
                        },
                    );
                }
            }
        } else {
            let migrated_at = now_unix_secs();
            for (bvid_str, cid_num, part_num, secs) in p.resumes {
                if let Some(bvid) = Bvid::parse(&bvid_str)
                    && let Some(cid) = NonZeroU64::new(cid_num)
                    && let Some(part) = NonZeroU32::new(part_num)
                {
                    resumes.insert(
                        (None, bvid),
                        StoredResume {
                            watch: LocalWatch {
                                point: WatchPoint {
                                    cid,
                                    progress: WatchProgress::At(Duration::from_secs(secs)),
                                },
                                part,
                            },
                            updated_at: migrated_at,
                        },
                    );
                }
            }
        }
        let mut synced_resumes = HashMap::new();
        for entry in p.synced_resumes {
            if let Some(uid) = NonZeroU64::new(entry.uid)
                && let Some(bvid) = Bvid::parse(&entry.bvid)
                && let Some(cid) = NonZeroU64::new(entry.cid)
                && let Some(progress) = decode_progress_ms(entry.position_ms)
            {
                synced_resumes.insert((uid, bvid), WatchPoint { cid, progress });
            }
        }
        let blocked_authors = p
            .blocked_authors
            .into_iter()
            .filter_map(|b| Some(BlockedAuthor::new(NonZeroU64::new(b.uid)?, b.name)))
            .collect();
        let sent_comments = p
            .sent_comments
            .into_iter()
            .filter_map(|(uid, links)| Some((NonZeroU64::new(uid)?, links)))
            .collect();
        Self {
            store,
            guest_ready,
            saved_accounts,
            selected,
            buvid,
            search_history: p.search_history,
            search_recording: p.search_recording.unwrap_or(true),
            resumes,
            synced_resumes,
            blocked_authors,
            sent_comments,
            player_options: PlayerOptions::default(),
            playback_settings: PlaybackSettings::default(),
        }
    }

    fn persist(&self) {
        let accounts = self
            .saved_accounts
            .iter()
            .map(|s| PersistedAccountEntry {
                mid: s.account().mid.get(),
                name: s.account().name.clone(),
                method: s.account().method,
                cookie: s.cookies().encoded(None),
                access_key: s.access_key().map(str::to_owned),
            })
            .collect();
        let selected_mid = match self.selected.get(&Purpose::Main).copied() {
            Some(Identity::Saved(uid)) => Some(uid.get()),
            _ => None,
        };
        let scoped_resumes = self
            .resumes
            .iter()
            .map(|((scope, bvid), stored)| PersistedResumeEntry {
                scope: encode_scope(*scope),
                bvid: bvid.as_str().to_owned(),
                cid: stored.watch.point.cid.get(),
                part: stored.watch.part.get(),
                position_ms: encode_progress_ms(stored.watch.point.progress),
                updated_at: stored.updated_at,
            })
            .collect();
        let synced_resumes = self
            .synced_resumes
            .iter()
            .map(|((uid, bvid), point)| PersistedSyncedResumeEntry {
                uid: uid.get(),
                bvid: bvid.as_str().to_owned(),
                cid: point.cid.get(),
                position_ms: encode_progress_ms(point.progress),
            })
            .collect();
        let blocked_authors = self
            .blocked_authors
            .iter()
            .map(|b| PersistedBlockedAuthor {
                uid: b.uid.get(),
                name: b.name().to_owned(),
            })
            .collect();
        let sent_comments = self
            .sent_comments
            .iter()
            .map(|(uid, links)| (uid.get(), links.clone()))
            .collect();
        let snapshot = PersistedLiveState {
            accounts,
            selected_mid,
            buvid: self.buvid.as_ref().map(Buvid::stored),
            search_history: self.search_history.clone(),
            search_recording: Some(self.search_recording),
            resumes: Vec::new(),
            scoped_resumes,
            synced_resumes,
            blocked_authors,
            sent_comments,
        };
        self.store.set_json("live_state", &snapshot);
    }
}

#[derive(Clone)]
struct LiveRepositories {
    state: Arc<Mutex<LiveClientState>>,
}

impl Repositories for LiveRepositories {
    fn accounts(&self) -> Result<Box<dyn Accounts>, String> {
        Ok(Box::new(LiveAccounts {
            state: self.state.clone(),
        }))
    }

    fn history(&self) -> Result<Box<dyn History>, String> {
        Ok(Box::new(LiveHistory {
            state: self.state.clone(),
        }))
    }
}

struct LiveAccounts {
    state: Arc<Mutex<LiveClientState>>,
}

impl AccountReader for LiveAccounts {
    fn selected(&self, purpose: Purpose) -> Result<Identity, String> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard
            .selected
            .get(&purpose)
            .copied()
            .unwrap_or(Identity::Guest))
    }

    fn session(&self, mid: NonZeroU64) -> Result<Option<Session>, String> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard
            .saved_accounts
            .iter()
            .find(|s| s.account().mid == mid)
            .cloned())
    }

    fn buvid(&self, _identity: Identity) -> Result<Option<Buvid>, String> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard.buvid.clone())
    }
}

impl Accounts for LiveAccounts {
    fn accounts(&self) -> Result<Vec<Account>, String> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard
            .saved_accounts
            .iter()
            .map(|s| s.account().clone())
            .collect())
    }

    fn assign(&self, purposes: &[Purpose], identity: Identity) -> Result<(), String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for &p in purposes {
            guard.selected.insert(p, identity);
        }
        guard.persist();
        Ok(())
    }

    fn preview_login(&self, request: LoginRequest) -> Result<LoginAssignment, String> {
        let first = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .saved_accounts
            .is_empty();
        request.assignment(self, || Ok(first))
    }

    fn login(&self, request: LoginRequest, session: &Session) -> Result<LoginOutcome, String> {
        request.validate_session(self, session)?;
        let assignment = self.preview_login(request)?;
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mid = session.account().mid;
        if let Some(slot) = guard
            .saved_accounts
            .iter_mut()
            .find(|s| s.account().mid == mid)
        {
            *slot = session.clone();
        } else {
            guard.saved_accounts.push(session.clone());
        }
        let saved_id = Identity::Saved(mid);
        match assignment {
            LoginAssignment::Preserve => {}
            LoginAssignment::All => {
                for p in Purpose::ALL {
                    guard.selected.insert(p, saved_id);
                }
            }
            LoginAssignment::GuestPurpose(p) => {
                guard.selected.insert(p, saved_id);
            }
        }
        guard.guest_ready.store(true, Ordering::Release);
        guard.persist();
        Ok(LoginOutcome {
            bound_guest_history: assignment.binds_guest_history(),
        })
    }

    fn forget(&self, mid: NonZeroU64) -> Result<bool, String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.saved_accounts.len();
        guard.saved_accounts.retain(|s| s.account().mid != mid);
        let removed = guard.saved_accounts.len() < before;
        if removed {
            let next = guard
                .saved_accounts
                .first()
                .map(|s| Identity::Saved(s.account().mid))
                .unwrap_or(Identity::Guest);
            for val in guard.selected.values_mut() {
                if *val == Identity::Saved(mid) {
                    *val = next;
                }
            }
            guard.persist();
        }
        Ok(removed)
    }

    fn forget_session(&self, session: &Session) -> Result<bool, String> {
        self.forget(session.account().mid)
    }

    fn initialize_guest(&self, _previous: Option<&Buvid>, next: &Buvid) -> Result<bool, String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.buvid = Some(next.clone());
        if next.stored().contains(':') {
            guard.guest_ready.store(true, Ordering::Release);
        }
        guard.persist();
        Ok(true)
    }

    fn set_buvid(&self, _identity: Identity, value: Option<&Buvid>) -> Result<(), String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.buvid = value.cloned();
        if value.is_some_and(|b| b.stored().contains(':')) {
            guard.guest_ready.store(true, Ordering::Release);
        }
        guard.persist();
        Ok(())
    }
}

struct LiveHistory {
    state: Arc<Mutex<LiveClientState>>,
}

impl CommentHistory for LiveHistory {
    fn record_sent_comment(&self, account: NonZeroU64, entry: &SentComment) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let links = guard.sent_comments.entry(account).or_default();
        if !links.contains(&entry.link) {
            links.insert(0, entry.link.clone());
            links.truncate(100);
            guard.persist();
        }
        Ok(())
    }
    fn sent_comment_links(&self, account: NonZeroU64) -> HistoryResult<Vec<String>> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard
            .sent_comments
            .get(&account)
            .cloned()
            .unwrap_or_default())
    }
    fn blocked_authors(&self) -> HistoryResult<Vec<BlockedAuthor>> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard
            .blocked_authors
            .iter()
            .map(|b| BlockedAuthor::new(b.uid, b.name().to_owned()))
            .collect())
    }
    fn block_author(&self, uid: NonZeroU64, name: &str) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.blocked_authors.iter().any(|b| b.uid == uid) {
            guard
                .blocked_authors
                .push(BlockedAuthor::new(uid, name.to_owned()));
            guard.persist();
        }
        Ok(())
    }
    fn import_blocked_authors(&self, uids: &BTreeSet<NonZeroU64>) -> HistoryResult<usize> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut added = 0;
        for &uid in uids {
            if !guard.blocked_authors.iter().any(|b| b.uid == uid) {
                guard
                    .blocked_authors
                    .push(BlockedAuthor::new(uid, format!("UID {uid}")));
                added += 1;
            }
        }
        if added > 0 {
            guard.persist();
        }
        Ok(added)
    }
    fn unblock_author(&self, uid: NonZeroU64) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.blocked_authors.len();
        guard.blocked_authors.retain(|b| b.uid != uid);
        if guard.blocked_authors.len() != before {
            guard.persist();
        }
        Ok(())
    }
    fn unblock_authors(&self, uids: &BTreeSet<NonZeroU64>) -> HistoryResult<usize> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.blocked_authors.len();
        guard.blocked_authors.retain(|b| !uids.contains(&b.uid));
        let removed = before.saturating_sub(guard.blocked_authors.len());
        if removed > 0 {
            guard.persist();
        }
        Ok(removed)
    }
}

impl PlayerPreferences for LiveHistory {
    fn player_options(&self) -> HistoryResult<PlayerOptions> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard.player_options.clone())
    }
    fn set_player_options(&self, options: &PlayerOptions) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.player_options = options.clone();
        Ok(())
    }
}

impl PlaybackHistory for LiveHistory {
    fn save_review(&self, identity: Identity, bvid: &Bvid, watch: LocalWatch) -> HistoryResult<()> {
        let updated_at = now_unix_secs();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.resumes.insert(
            (resume_scope(identity), bvid.clone()),
            StoredResume { watch, updated_at },
        );
        guard.persist();
        Ok(())
    }
    fn save_season_entry(
        &self,
        _bvid: &Bvid,
        _cid: NonZeroU64,
        _entry: SeasonEntry,
    ) -> HistoryResult<()> {
        Ok(())
    }
    fn season_activity(
        &self,
        _identity: Identity,
        _seasons: &[NonZeroU64],
    ) -> HistoryResult<Vec<(PgcWatch, NonZeroU32)>> {
        Ok(Vec::new())
    }
    fn save_metadata(&self, _detail: &VideoDetail, _part: NonZeroU32) -> HistoryResult<()> {
        Ok(())
    }
    fn guest_history(&self, _keyword: &str, _before: Option<NonZeroU64>) -> HistoryResult<ListPage> {
        Ok(ListPage {
            items: Vec::new(),
            next: None,
            categories: None,
        })
    }
    fn delete_guest_history(&self, _keys: Option<&[HistoryKey]>) -> HistoryResult<()> {
        Ok(())
    }
    fn local_history(
        &self,
        _identity: Identity,
        _keyword: &str,
        _before: Option<NonZeroU64>,
    ) -> HistoryResult<ListPage> {
        Ok(ListPage {
            items: Vec::new(),
            next: None,
            categories: None,
        })
    }
    fn delete_local_history(
        &self,
        _identity: Identity,
        _keys: Option<&[HistoryKey]>,
    ) -> HistoryResult<()> {
        Ok(())
    }
    fn playback_settings(&self) -> HistoryResult<PlaybackSettings> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard.playback_settings)
    }
    fn set_playback_settings(&self, settings: PlaybackSettings) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.playback_settings = settings;
        Ok(())
    }
    fn resume(&self, identity: Identity, bvid: &Bvid) -> HistoryResult<Option<(i64, ResumePoint)>> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard
            .resumes
            .get(&(resume_scope(identity), bvid.clone()))
            .and_then(|stored| {
                stored
                    .watch
                    .resume_point()
                    .map(|pt| (stored.updated_at, pt))
            }))
    }
    fn playback_activity(
        &self,
        _identity: Identity,
        _bvids: &[Bvid],
    ) -> HistoryResult<HashMap<Bvid, Vec<PlaybackActivity>>> {
        Ok(HashMap::new())
    }
    fn save_resume(&self, bvid: &Bvid, point: ResumePoint) -> HistoryResult<()> {
        let updated_at = now_unix_secs();
        let watch = LocalWatch {
            point: WatchPoint {
                cid: point.cid,
                progress: WatchProgress::At(point.position),
            },
            part: point.part,
        };
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .resumes
            .insert((None, bvid.clone()), StoredResume { watch, updated_at });
        guard.persist();
        Ok(())
    }
    fn save_guest_completion(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        part: NonZeroU32,
    ) -> HistoryResult<()> {
        let updated_at = now_unix_secs();
        let watch = LocalWatch {
            point: WatchPoint {
                cid,
                progress: WatchProgress::Completed,
            },
            part,
        };
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .resumes
            .insert((None, bvid.clone()), StoredResume { watch, updated_at });
        guard.persist();
        Ok(())
    }
    fn clear_resume(&self, bvid: &Bvid, cid: NonZeroU64) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = (None, bvid.clone());
        if guard
            .resumes
            .get(&key)
            .is_some_and(|stored| stored.watch.point.cid == cid)
        {
            guard.resumes.remove(&key);
            guard.persist();
        }
        Ok(())
    }
    fn account_resume(&self, uid: NonZeroU64, bvid: &Bvid) -> HistoryResult<AccountResume> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let local = guard
            .resumes
            .get(&(Some(uid), bvid.clone()))
            .map(|stored| stored.watch);
        let last_synced = guard.synced_resumes.get(&(uid, bvid.clone())).copied();
        Ok(AccountResume { local, last_synced })
    }
    fn save_account_resume(
        &self,
        uid: NonZeroU64,
        bvid: &Bvid,
        watch: LocalWatch,
    ) -> HistoryResult<()> {
        let updated_at = now_unix_secs();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .resumes
            .insert((Some(uid), bvid.clone()), StoredResume { watch, updated_at });
        guard.persist();
        Ok(())
    }
    fn save_synced_resume(
        &self,
        uid: NonZeroU64,
        bvid: &Bvid,
        point: WatchPoint,
    ) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.synced_resumes.insert((uid, bvid.clone()), point);
        guard.persist();
        Ok(())
    }
}

impl WatchedHistory for LiveHistory {
    fn watched_coverage(&self, _key: &WatchedKey) -> HistoryResult<WatchedCoverage> {
        Ok(WatchedCoverage {
            revision: WatchedRevision(0),
            intervals: WatchedIntervals::default(),
        })
    }
    fn merge_watched_coverage(
        &self,
        _key: &WatchedKey,
        _revision: WatchedRevision,
        _intervals: &WatchedIntervals,
    ) -> HistoryResult<WatchedSave> {
        Ok(WatchedSave::Saved)
    }
    fn clear_watched_coverage(&self) -> HistoryResult<()> {
        Ok(())
    }
}

impl SearchRecords for LiveHistory {
    fn search_history(&self, limit: u32) -> HistoryResult<Vec<String>> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard
            .search_history
            .iter()
            .take(usize::try_from(limit).unwrap_or(20))
            .cloned()
            .collect())
    }
    fn record_search(&self, term: &str) -> HistoryResult<()> {
        let t = term.trim();
        if t.is_empty() {
            return Ok(());
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.search_recording {
            guard.search_history.retain(|x| x != t);
            guard.search_history.insert(0, t.to_owned());
            guard.search_history.truncate(40);
            guard.persist();
        }
        Ok(())
    }
    fn remove_search(&self, term: &str) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.search_history.retain(|x| x != term);
        guard.persist();
        Ok(())
    }
    fn clear_search_history(&self) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.search_history.clear();
        guard.persist();
        Ok(())
    }
    fn search_recording_enabled(&self) -> HistoryResult<bool> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard.search_recording)
    }
    fn set_search_recording_enabled(&self, enabled: bool) -> HistoryResult<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.search_recording = enabled;
        guard.persist();
        Ok(())
    }
    fn search_hint_visible(&self, _hint: SearchHint) -> HistoryResult<bool> {
        Ok(true)
    }
    fn set_search_hint_visible(&self, _hint: SearchHint, _visible: bool) -> HistoryResult<()> {
        Ok(())
    }
    fn search_blocked_users(&self) -> HistoryResult<Vec<NonZeroU64>> {
        Ok(Vec::new())
    }
    fn set_search_user_blocked(&self, _uid: NonZeroU64, _blocked: bool) -> HistoryResult<()> {
        Ok(())
    }
}

impl MessageHistory for LiveHistory {
    fn deleted_messages(
        &self,
        _account: NonZeroU64,
        _conversation: ConversationId,
    ) -> HistoryResult<HashSet<NonZeroU64>> {
        Ok(HashSet::new())
    }
    fn delete_message(
        &self,
        _account: NonZeroU64,
        _conversation: ConversationId,
        _key: NonZeroU64,
    ) -> HistoryResult<()> {
        Ok(())
    }
}

impl History for LiveHistory {}

struct LiveBackup;
impl BackupTransfer for LiveBackup {
    fn check(&self, prefs: &WebDavPrefs) -> Result<(), String> {
        prefs.directory_url().map(|_| ())
    }
    fn upload(&self, _prefs: &WebDavPrefs, _bytes: &[u8]) -> Result<(), String> {
        Err(String::from("浏览器实时模式请使用本地设置导出。"))
    }
    fn download(&self, _prefs: &WebDavPrefs) -> Result<Vec<u8>, String> {
        Err(String::from("浏览器实时模式请使用本地设置导入。"))
    }
}

#[derive(Default)]
struct EmptyQueue(Vec<Entry>);
impl QueueStore for EmptyQueue {
    fn entries(&self) -> &[Entry] {
        &self.0
    }
    fn enqueue(
        &mut self,
        _episodes: Vec<DownloadEpisode>,
        _options: app_core::offline::Options,
        _account: Identity,
        _root: &Path,
    ) -> Result<usize, String> {
        Ok(0)
    }
    fn replace(&mut self, _entry: Entry) -> Result<(), String> {
        Ok(())
    }
    fn update_entries(&mut self, _change: fn(&Entry) -> Option<Entry>) -> Result<(), String> {
        Ok(())
    }
    fn progress(&mut self, _key: &app_core::offline::Key, _progress: OfflineProgress) {}
    fn refresh_progress(&mut self, _key: &app_core::offline::Key) {}
    fn finish_removal(&mut self, _key: &app_core::offline::Key) -> Result<(), String> {
        Ok(())
    }
}

struct LiveOfflineFiles;
impl OfflineFiles for LiveOfflineFiles {
    fn open_queue(&self) -> Result<Box<dyn QueueStore>, String> {
        Ok(Box::new(EmptyQueue::default()))
    }
    fn default_path(&self) -> Result<std::path::PathBuf, String> {
        Ok(std::path::PathBuf::from("/web-offline"))
    }
    fn prepare_directory(&self, path: &Path) -> std::io::Result<std::path::PathBuf> {
        Ok(path.to_path_buf())
    }
    fn cover(&self, _entry: &Entry) -> Option<std::path::PathBuf> {
        None
    }
    fn metadata(&self, _entry: &Entry) -> std::io::Result<Metadata> {
        Ok(Metadata::default())
    }
    fn media(&self, _entry: &Entry) -> std::io::Result<LocalMedia> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "浏览器端不支持离线文件缓存",
        ))
    }
    fn danmaku(&self, _entry: &Entry) -> std::io::Result<Vec<u8>> {
        Ok(Vec::new())
    }
    fn media_availability(&self, _entry: &Entry) -> MediaAvailability {
        MediaAvailability::Incomplete
    }
    fn download(
        &self,
        _remote: &dyn OfflineDownloads,
        _entry: &Entry,
        _fetch: FetchContext<'_>,
        _bandwidth: &DownloadBandwidth,
        _cancelled: &std::sync::atomic::AtomicBool,
        _report: &mut dyn FnMut(OfflineProgress),
    ) -> Result<u64, String> {
        Err(String::from("浏览器端不支持离线下载"))
    }
    fn refresh(
        &self,
        _remote: &dyn OfflineDownloads,
        _entry: &Entry,
        _kind: UpdateKind,
        _fetch: FetchContext<'_>,
    ) -> Result<RefreshChange, String> {
        Ok(RefreshChange::Metadata)
    }
}

#[derive(Default)]
struct LiveSnapshots {
    rev: AtomicU64,
}
impl SnapshotStore for LiveSnapshots {
    fn read(
        &self,
        _scope: SnapshotScope,
        _key: &str,
        _schema_version: u32,
        _policy: SnapshotPolicy,
    ) -> SnapshotLookup<Vec<u8>> {
        SnapshotLookup::Miss
    }
    fn write(
        &self,
        _scope: SnapshotScope,
        _key: &str,
        _schema_version: u32,
        _bytes: &[u8],
        _max_stale: Duration,
    ) -> SnapshotWrite {
        SnapshotWrite::Skipped
    }
    fn remove_entry(&self, _scope: SnapshotScope, _key: &str) {}
    fn remove_account(&self, _uid: NonZeroU64) {}
    fn clear(&self) {
        self.rev.fetch_add(1, Ordering::Relaxed);
    }
    fn stats(&self) -> SnapshotStats {
        SnapshotStats::default()
    }
    fn set_persist_enabled(&self, _enabled: bool) {}
    fn revision(&self) -> u64 {
        self.rev.load(Ordering::Relaxed)
    }
}

#[derive(Default)]
struct GuestBootstrapState {
    in_flight: bool,
    failed_at: Option<Instant>,
}

struct LiveRemote {
    api_base: String,
    media_base: String,
    image_cache: Arc<Mutex<ImageCache>>,
    cache_generation: Arc<AtomicU64>,
    guest_repos: Option<Arc<dyn Repositories>>,
    guest_ready: Arc<AtomicBool>,
    guest_gate: Arc<Mutex<GuestBootstrapState>>,
}

fn extract_cookie_pair<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    for part in raw.split(';') {
        if let Some((name, val)) = part.trim().split_once('=')
            && name.trim() == key
        {
            let cleaned = val.trim();
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

impl LiveRemote {
    fn bootstrap_guest(&self, existing: Option<Buvid>) -> Result<Buvid, AuthError> {
        let home_cookie = call_bili_proxy_opts(
            &self.api_base,
            "www",
            "GET",
            "/",
            None,
            None,
            false,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .ok()
        .and_then(|reply| reply.set_cookie);

        let third = existing.or_else(|| {
            home_cookie
                .as_deref()
                .and_then(|raw| extract_cookie_pair(raw, "buvid3"))
                .and_then(Buvid::parse)
        });
        let nut = home_cookie
            .as_deref()
            .and_then(|raw| extract_cookie_pair(raw, "b_nut"))
            .and_then(|v| v.parse::<u64>().ok());

        let mut pairs = Vec::new();
        if let Some(id) = &third {
            pairs.push(format!("buvid3={}", id.as_str()));
        }
        if let Some(n) = nut {
            pairs.push(format!("b_nut={n}"));
        }
        let spi_cookie = (!pairs.is_empty())
            .then(|| HeaderValue::from_str(&pairs.join("; ")).ok())
            .flatten();

        let (data, _) = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/frontend/finger/spi",
            spi_cookie.as_ref(),
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .map_err(|_| AuthError::InvalidResponse)?;

        let b3 = data.get("b_3").and_then(Value::as_str);
        let b4 = data
            .get("b_4")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidResponse)?;
        let now = u64::try_from(now_unix_secs().max(0)).unwrap_or(1_767_000_000);
        third
            .or_else(|| b3.and_then(Buvid::parse))
            .and_then(|id| id.with_guest(b4, nut, now))
            .ok_or(AuthError::InvalidResponse)
    }

    fn ensure_guest_cookie(&self) -> Option<HeaderValue> {
        let repos = self.guest_repos.as_ref()?;
        let store = repos.accounts().ok()?;
        let current = store.buvid(Identity::Guest).ok().flatten();
        if current.as_ref().is_some_and(|id| id.stored().contains(':')) {
            self.guest_ready.store(true, Ordering::Release);
            return account_cookie(None, current.as_ref());
        }
        let should_fetch = {
            let mut gate = self.guest_gate.lock().unwrap_or_else(|e| e.into_inner());
            let cooling_down = gate
                .failed_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(300));
            if gate.in_flight || cooling_down {
                false
            } else {
                gate.in_flight = true;
                true
            }
        };
        if !should_fetch {
            return account_cookie(None, current.as_ref());
        }
        let fetched = self.bootstrap_guest(current.clone());
        match fetched {
            Ok(next) => {
                let saved = store.initialize_guest(current.as_ref(), &next).unwrap_or(false);
                {
                    let mut gate = self.guest_gate.lock().unwrap_or_else(|e| e.into_inner());
                    gate.in_flight = false;
                    gate.failed_at = None;
                }
                self.guest_ready.store(true, Ordering::Release);
                if saved {
                    account_cookie(None, Some(&next))
                } else {
                    let latest = store.buvid(Identity::Guest).ok().flatten();
                    account_cookie(None, latest.as_ref())
                }
            }
            Err(_) => {
                {
                    let mut gate = self.guest_gate.lock().unwrap_or_else(|e| e.into_inner());
                    gate.in_flight = false;
                    gate.failed_at = Some(Instant::now());
                }
                self.guest_ready.store(true, Ordering::Release);
                account_cookie(None, current.as_ref())
            }
        }
    }

    fn effective_cookie(
        &self,
        target: &str,
        path: &str,
        cookie: Option<&HeaderValue>,
    ) -> Option<HeaderValue> {
        let needs_guest = cookie.is_none_or(|v| {
            let bytes = v.as_bytes();
            bytes.starts_with(b"buvid3=") && !bytes.contains(&b';')
        });
        if !needs_guest {
            return cookie.cloned();
        }
        if matches!(target, "api" | "live" | "search") && !path.starts_with("/x/frontend/finger/spi")
        {
            return self.ensure_guest_cookie().or_else(|| cookie.cloned());
        }
        cookie.cloned()
    }

    #[allow(clippy::too_many_arguments)]
    fn bili_proxy_opts(
        &self,
        target: &str,
        method: &str,
        path_and_query: &str,
        cookie: Option<&HeaderValue>,
        body: Option<&str>,
        wbi: bool,
        json_body: bool,
        binary: bool,
        referer: Option<&str>,
    ) -> Result<BridgeReply, RequestError> {
        let eff = self.effective_cookie(target, path_and_query, cookie);
        call_bili_proxy_opts(
            &self.api_base,
            target,
            method,
            path_and_query,
            eff.as_ref(),
            body,
            wbi,
            json_body,
            binary,
            referer,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn bili_json_raw_opts(
        &self,
        target: &str,
        method: &str,
        path_and_query: &str,
        cookie: Option<&HeaderValue>,
        body: Option<&str>,
        wbi: bool,
        json_body: bool,
        referer: Option<&str>,
    ) -> Result<(Value, Option<String>), RequestError> {
        let eff = self.effective_cookie(target, path_and_query, cookie);
        call_bili_json_raw_opts(
            &self.api_base,
            target,
            method,
            path_and_query,
            eff.as_ref(),
            body,
            wbi,
            json_body,
            referer,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn bili_json_opts(
        &self,
        target: &str,
        method: &str,
        path_and_query: &str,
        cookie: Option<&HeaderValue>,
        body: Option<&str>,
        wbi: bool,
        json_body: bool,
        referer: Option<&str>,
    ) -> Result<(Value, Option<String>), RequestError> {
        let eff = self.effective_cookie(target, path_and_query, cookie);
        call_bili_json_opts(
            &self.api_base,
            target,
            method,
            path_and_query,
            eff.as_ref(),
            body,
            wbi,
            json_body,
            referer,
        )
    }

    fn fetch_media_bytes(&self, raw_url: &str) -> Result<Arc<[u8]>, RequestError> {
        let key = raw_url.trim().to_owned();
        if key.is_empty() {
            return Err(RequestError::InvalidResponse(String::from("图片地址为空。")));
        }
        {
            let guard = self.image_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = guard.get(&key) {
                return Ok(hit);
            }
        }
        let proxy_path = if let Some(rest) = key.strip_prefix(&self.media_base) {
            rest.to_owned()
        } else if let Some(parsed) = normalize_https_url(&key)
            && let Some(host) = parsed.host_str()
        {
            let mut p = format!("/{host}{}", parsed.path());
            if let Some(q) = parsed.query() {
                p.push('?');
                p.push_str(q);
            }
            p
        } else {
            return Err(RequestError::InvalidResponse(String::from("无效的图片地址。")));
        };
        let reply = call_bili_proxy_opts(
            &self.api_base,
            "media",
            "GET",
            &proxy_path,
            None,
            None,
            false,
            false,
            true,
            None,
        )?;
        let raw = BASE64
            .decode(reply.body.trim())
            .map_err(|_| RequestError::InvalidResponse(String::from("图片数据解码失败。")))?;
        let arc: Arc<[u8]> = Arc::from(raw);
        {
            let mut guard = self.image_cache.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(key, arc.clone());
        }
        Ok(arc)
    }

    fn parse_video_card(&self, item: &Value) -> Option<Card> {
        let bvid_str = item.get("bvid").and_then(Value::as_str).unwrap_or("");
        let aid_num = item
            .get("aid")
            .or_else(|| item.get("id"))
            .and_then(parse_u64_field);
        let bvid = Bvid::parse(bvid_str)
            .or_else(|| aid_num.and_then(NonZeroU64::new).and_then(Bvid::from_aid))?;
        let title = strip_html_tags(item.get("title").and_then(Value::as_str)?);
        let pic = item
            .get("pic")
            .or_else(|| item.get("cover"))
            .and_then(Value::as_str)
            .and_then(|u| proxy_image_url(&self.media_base, u));
        let owner_obj = item.get("owner").or_else(|| item.get("author"));
        let owner = owner_obj
            .and_then(|o| o.get("name").and_then(Value::as_str).or_else(|| o.as_str()))
            .unwrap_or("UP主")
            .to_owned();
        let owner_id = owner_obj
            .and_then(|o| o.get("mid"))
            .or_else(|| item.get("mid"))
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new);
        let duration = item
            .get("duration")
            .and_then(|d| d.as_u64().or_else(|| d.as_str().and_then(parse_duration_text)));
        let stat = item.get("stat");
        let views = stat
            .and_then(|s| s.get("view"))
            .or_else(|| item.get("play"))
            .and_then(parse_u64_field);
        let danmaku = stat
            .and_then(|s| s.get("danmaku"))
            .or_else(|| item.get("video_review"))
            .and_then(parse_u64_field);
        let likes = stat.and_then(|s| s.get("like")).and_then(parse_u64_field);
        let published = item.get("pubdate").and_then(Value::as_i64);
        let reason = item
            .get("rcmd_reason")
            .and_then(|r| {
                r.get("content")
                    .and_then(Value::as_str)
                    .or_else(|| r.as_str())
            })
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Some(Card {
            target: CardTarget::Video(VideoId::Bv(bvid)),
            title,
            cover: pic,
            owner,
            owner_id,
            aid: aid_num.and_then(NonZeroU64::new),
            cid: item
                .get("cid")
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new),
            duration,
            views,
            danmaku,
            likes,
            published,
            categories: Vec::new(),
            reason,
            badge: None,
            followed: false,
            app_feedback: None,
        })
    }

    fn parse_folder(&self, raw: &Value) -> Option<Folder> {
        let id = raw
            .get("id")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)?;
        let attr = raw.get("attr").and_then(Value::as_u64).unwrap_or(0);
        Some(Folder {
            id,
            owner: raw
                .get("mid")
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new),
            title: raw
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("收藏夹")
                .to_owned(),
            intro: raw
                .get("intro")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            cover: raw
                .get("cover")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            media_count: raw.get("media_count").and_then(Value::as_u64).unwrap_or(0),
            contains_video: raw.get("fav_state").and_then(Value::as_u64) == Some(1),
            subscribed: None,
            default_folder: (attr & 2) == 0,
            public: (attr & 1) == 0,
        })
    }

    fn parse_favorite_resource(&self, raw: &Value) -> Option<FavoriteResource> {
        let id_num = raw.get("id").and_then(parse_u64_field).and_then(NonZeroU64::new);
        let type_code = raw.get("type").and_then(Value::as_u64).unwrap_or(2);
        let kind = match type_code {
            2 => ResourceKind::Video,
            12 => ResourceKind::Audio,
            24 => ResourceKind::Episode,
            other => ResourceKind::Other(u32::try_from(other).unwrap_or(2)),
        };
        let bvid = raw
            .get("bvid")
            .or_else(|| raw.get("bv_id"))
            .and_then(Value::as_str)
            .and_then(Bvid::parse);
        let target = bvid.map(|b| {
            LinkTarget::Video(VideoLink {
                id: VideoId::Bv(b),
                part: None,
                start: None,
            })
        });
        Some(FavoriteResource {
            owner_id: raw
                .get("upper")
                .and_then(|u| u.get("mid"))
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new),
            id: id_num.map(|id| ResourceId { id, kind }),
            title: raw
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("已失效视频")
                .to_owned(),
            subtitle: raw
                .get("upper")
                .and_then(|u| u.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            cover: raw
                .get("cover")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            target,
            duration: raw
                .get("duration")
                .and_then(Value::as_u64)
                .map(Duration::from_secs),
            added_at: raw
                .get("fav_time")
                .or_else(|| raw.get("pubtime"))
                .and_then(Value::as_i64)
                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)),
            views: raw
                .get("cnt_info")
                .and_then(|c| c.get("play"))
                .and_then(Value::as_u64),
        })
    }

    fn parse_pgc_card(&self, raw: &Value) -> Option<PgcCard> {
        let sid = raw
            .get("season_id")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)?;
        Some(PgcCard {
            target: SeasonLink::Season(sid),
            season_id: Some(sid),
            title: raw.get("title")?.as_str()?.to_owned(),
            cover: raw
                .get("cover")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            badge: raw
                .get("badge")
                .and_then(Value::as_str)
                .filter(|b| !b.is_empty())
                .map(str::to_owned),
            details: raw
                .get("index_show")
                .or_else(|| raw.get("new_ep").and_then(|n| n.get("index_show")))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .into_iter()
                .map(str::to_owned)
                .collect(),
        })
    }

    fn parse_comment_item(&self, item: &Value) -> Option<Comment> {
        parse_comment_item_with_base(&self.media_base, item)
    }
}

fn parse_comment_emotes(media_base: &str, content: Option<&Value>) -> BTreeMap<String, Emote> {
    let mut emotes = BTreeMap::new();
    if let Some(map) = content
        .and_then(|c| c.get("emote"))
        .and_then(Value::as_object)
    {
        for (token, info) in map {
            if let Some(url) = info
                .get("url")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(media_base, u))
            {
                let size = if info
                    .get("meta")
                    .and_then(|m| m.get("size"))
                    .and_then(Value::as_u64)
                    == Some(2)
                {
                    EmoteSize::Large
                } else {
                    EmoteSize::Small
                };
                emotes.insert(
                    token.clone(),
                    Emote {
                        token: token.clone(),
                        url,
                        label: token.clone(),
                        size,
                    },
                );
            }
        }
    }
    emotes
}

fn parse_comment_item_with_base(media_base: &str, item: &Value) -> Option<Comment> {
    let id = NonZeroU64::new(item.get("rpid")?.as_u64()?)?;
    let root = item
        .get("root")
        .and_then(Value::as_u64)
        .and_then(NonZeroU64::new);
    let parent = item
        .get("parent")
        .and_then(Value::as_u64)
        .and_then(NonZeroU64::new);
    let member = item.get("member");
    let author = CommentAuthor {
        id: member
            .and_then(|m| m.get("mid"))
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new),
        name: member
            .and_then(|m| m.get("uname"))
            .and_then(Value::as_str)
            .unwrap_or("用户")
            .to_owned(),
        avatar: member
            .and_then(|m| m.get("avatar"))
            .and_then(Value::as_str)
            .and_then(|u| proxy_image_url(media_base, u)),
        level: member
            .and_then(|m| m.get("level_info"))
            .and_then(|l| l.get("current_level"))
            .and_then(Value::as_u64)
            .map(|lvl| UserLevel::new(u8::try_from(lvl).unwrap_or(1), false)),
        vip: member
            .and_then(|m| m.get("vip"))
            .and_then(|v| v.get("vipStatus"))
            .and_then(Value::as_u64)
            == Some(1),
        verified: false,
        medal: None,
    };
    let content = item.get("content");
    let message = content
        .and_then(|c| c.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let emotes = parse_comment_emotes(media_base, content);
    let pictures = content
        .and_then(|c| c.get("pictures"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let url = p
                        .get("img_src")
                        .and_then(Value::as_str)
                        .and_then(|u| proxy_image_url(media_base, u))?;
                    let w = p
                        .get("img_width")
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok());
                    let h = p
                        .get("img_height")
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok());
                    Some(Picture {
                        url,
                        width: w.unwrap_or(0),
                        height: h.unwrap_or(0),
                        motion: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let folded = item
        .pointer("/folder/is_folded")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || item
            .pointer("/reply_control/is_folded_reply")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let reply_count = item.get("rcount").and_then(Value::as_u64).unwrap_or(0);
    let previews = if folded || reply_count == 0 {
        Vec::new()
    } else {
        item.get("replies")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        let rid = NonZeroU64::new(r.get("rpid")?.as_u64()?)?;
                        if rid == id
                            || r.pointer("/folder/is_folded").and_then(Value::as_bool) == Some(true)
                            || r.pointer("/reply_control/is_folded_reply")
                                .and_then(Value::as_bool)
                                == Some(true)
                            || r.get("invisible").and_then(Value::as_bool) == Some(true)
                        {
                            return None;
                        }
                        let rmem = r.get("member");
                        let rcontent = r.get("content");
                        let rmessage = rcontent
                            .and_then(|c| c.get("message"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        if rmessage.is_empty() {
                            return None;
                        }
                        Some(ReplyPreview {
                            id: rid,
                            author_id: rmem
                                .and_then(|m| m.get("mid"))
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new),
                            author: rmem
                                .and_then(|m| m.get("uname"))
                                .and_then(Value::as_str)
                                .unwrap_or("用户")
                                .to_owned(),
                            message: rmessage,
                            likes: r.get("like").and_then(Value::as_u64).unwrap_or(0),
                            emotes: parse_comment_emotes(media_base, rcontent),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(Comment {
        id,
        root,
        parent,
        author,
        message,
        posted_at: item.get("ctime").and_then(Value::as_u64).unwrap_or(0),
        ip_location: item
            .get("reply_control")
            .and_then(|rc| rc.get("location"))
            .and_then(Value::as_str)
            .map(|s| s.trim_start_matches("IP属地：").to_owned()),
        likes: item.get("like").and_then(Value::as_u64).unwrap_or(0),
        vote: if item.get("action").and_then(Value::as_u64) == Some(1) {
            CommentVote::Like
        } else {
            CommentVote::None
        },
        reply_count,
        previews,
        pictures,
        emotes,
        mentions: BTreeMap::new(),
        links: BTreeMap::new(),
        folded,
        pin: None,
        author_liked: item
            .get("up_action")
            .and_then(|u| u.get("like"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        author_replied: item
            .get("up_action")
            .and_then(|u| u.get("reply"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        commercial: false,
    })
}

impl Remote for LiveRemote {
    fn set_network(&self, _prefs: &NetworkPrefs) {}
    fn configure_guest(&mut self, repositories: Arc<dyn Repositories>) {
        self.guest_repos = Some(repositories);
    }
}

impl Assets for LiveRemote {
    fn cover(&self, url: &str) -> Result<Arc<[u8]>, RequestError> {
        self.fetch_media_bytes(url)
    }
    fn sized_cover(&self, url: &str, _size: CoverSize) -> Result<Arc<[u8]>, RequestError> {
        self.fetch_media_bytes(url)
    }
    fn width_cover(&self, url: &str, _width: NonZeroU16) -> Result<Arc<[u8]>, RequestError> {
        self.fetch_media_bytes(url)
    }
    fn original_cover(&self, url: &str) -> Result<Arc<[u8]>, RequestError> {
        self.fetch_media_bytes(url)
    }
    fn write_live_photo(&self, _url: &Url, _output: &mut dyn Write) -> Result<(), RequestError> {
        Err(unsupported("导出实况照片"))
    }
}

impl Catalog for LiveRemote {
    fn detail_for_playback(
        &self,
        id: &VideoId,
        cookie: Option<&HeaderValue>,
        _authenticated: bool,
    ) -> Result<VideoDetail, RequestError> {
        let (query, referer) = match id {
            VideoId::Bv(bvid) => (
                format!("/x/web-interface/view?bvid={bvid}"),
                format!("https://www.bilibili.com/video/{bvid}/"),
            ),
            VideoId::Av(aid) => (
                format!("/x/web-interface/view?aid={aid}"),
                format!("https://www.bilibili.com/video/av{aid}/"),
            ),
        };
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &query,
            cookie,
            None,
            false,
            false,
            Some(&referer),
        )?;
        let bvid = data
            .get("bvid")
            .and_then(Value::as_str)
            .and_then(Bvid::parse)
            .or_else(|| id.bvid().map(|b| b.into_owned()))
            .ok_or_else(|| RequestError::InvalidResponse(String::from("缺少视频 BVID。")))?;
        let aid = data
            .get("aid")
            .and_then(Value::as_u64)
            .and_then(NonZeroU64::new);
        let owner_obj = data.get("owner");
        let owner = owner_obj
            .and_then(|o| o.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("UP主")
            .to_owned();
        let owner_id = owner_obj
            .and_then(|o| o.get("mid"))
            .and_then(Value::as_u64)
            .and_then(NonZeroU64::new);
        let owner_avatar = owner_obj
            .and_then(|o| o.get("face"))
            .and_then(Value::as_str)
            .and_then(|u| proxy_image_url(&self.media_base, u));
        let stat = data.get("stat");
        let stats = stat.map(|s| VideoStats {
            views: s.get("view").and_then(Value::as_u64),
            danmaku: s.get("danmaku").and_then(Value::as_u64),
            replies: s.get("reply").and_then(Value::as_u64),
            favorites: s.get("favorite").and_then(Value::as_u64),
            coins: s.get("coin").and_then(Value::as_u64),
            shares: s.get("share").and_then(Value::as_u64),
            likes: s.get("like").and_then(Value::as_u64),
        });
        let staff = data
            .get("staff")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        Some(Staff {
                            mid: s
                                .get("mid")
                                .and_then(Value::as_u64)
                                .and_then(NonZeroU64::new),
                            name: s.get("name")?.as_str()?.to_owned(),
                            role: s
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("成员")
                                .to_owned(),
                        })
                    })
                    .collect()
            })
            .filter(|v: &Vec<Staff>| !v.is_empty())
            .unwrap_or_else(|| {
                vec![Staff {
                    mid: owner_id,
                    name: owner.clone(),
                    role: String::from("UP主"),
                }]
            });
        let mut parts: Vec<VideoPart> = data
            .get("pages")
            .and_then(Value::as_array)
            .map(|pages| {
                pages
                    .iter()
                    .filter_map(|p| {
                        Some(VideoPart {
                            number: NonZeroU32::new(u32::try_from(p.get("page")?.as_u64()?).ok()?)?,
                            cid: NonZeroU64::new(p.get("cid")?.as_u64()?)?,
                            title: p
                                .get("part")
                                .and_then(Value::as_str)
                                .unwrap_or("正片")
                                .to_owned(),
                            duration: p
                                .get("duration")
                                .and_then(Value::as_u64)
                                .map(Duration::from_secs),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if parts.is_empty()
            && let Some(cid) = data
                .get("cid")
                .and_then(Value::as_u64)
                .and_then(NonZeroU64::new)
        {
            parts.push(VideoPart {
                number: nz32(1),
                cid,
                title: String::from("正片"),
                duration: data
                    .get("duration")
                    .and_then(Value::as_u64)
                    .map(Duration::from_secs),
            });
        }
        Ok(VideoDetail {
            supporter: Default::default(),
            bvid,
            aid,
            title: data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("视频详情")
                .to_owned(),
            owner,
            owner_id,
            owner_avatar,
            published_at: data.get("pubdate").and_then(Value::as_u64),
            stats,
            staff,
            warning: None,
            description: data
                .get("desc")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            cover: data
                .get("pic")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            collection: None,
            interactive: data
                .get("rights")
                .and_then(|r| r.get("is_stein_gate"))
                .and_then(Value::as_u64)
                == Some(1),
            redirected_episode: data
                .get("redirect_url")
                .and_then(Value::as_str)
                .and_then(|u| u.split("/ep").nth(1))
                .and_then(|rest| rest.split(['/', '?', '#']).next())
                .and_then(|num| num.parse::<u64>().ok())
                .and_then(NonZeroU64::new),
            parts,
            playback: Ok(()),
        })
    }

    fn cache_stats(&self) -> CacheStats {
        let guard = self.image_cache.lock().unwrap_or_else(|e| e.into_inner());
        CacheStats {
            image_bytes: guard.total_bytes,
            network_bytes: 0,
            memory_bytes: guard.total_bytes,
            disk_bytes: 0,
            max_bytes: guard.max_bytes,
        }
    }
    fn cache_generation(&self) -> u64 {
        self.cache_generation.load(Ordering::Relaxed)
    }
    fn clear_cache(&self) {
        self.image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.cache_generation.fetch_add(1, Ordering::Relaxed);
    }
    fn release_disk_backed_cache(&self) {}
    fn set_cache_max_bytes(&self, max_bytes: u64) {
        self.image_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .max_bytes = max_bytes.max(1024 * 1024);
    }
    fn set_persist_enabled(&self, _enabled: bool) {}
    fn user_agent(&self) -> &'static str {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/136.0.0.0 Safari/537.36"
    }
}

fn parse_weekly_issue_dates(name: &str) -> Option<WeeklyIssueDates> {
    let year_digits: String = name.chars().take_while(char::is_ascii_digit).collect();
    if year_digits.len() != 4 {
        return None;
    }
    let start_year = year_digits.parse::<i32>().ok()?;
    let range_part = name.split_whitespace().skip(1).collect::<Vec<_>>().join(" ");
    let (left, right) = range_part.split_once('-')?;
    let parse_md = |part: &str| -> Option<(u32, u32)> {
        let (m, d) = part.trim().split_once('.')?;
        Some((m.trim().parse().ok()?, d.trim().parse().ok()?))
    };
    let (sm, sd) = parse_md(left)?;
    let (em, ed) = parse_md(right)?;
    let start = NaiveDate::from_ymd_opt(start_year, sm, sd)?;
    let end_year = if (em, ed) < (sm, sd) && sm == 12 && em == 1 {
        start_year.checked_add(1)?
    } else {
        start_year
    };
    let end = NaiveDate::from_ymd_opt(end_year, em, ed)?;
    (end >= start).then_some(WeeklyIssueDates { start, end })
}

impl LiveRemote {
    fn parse_season_rank_card(&self, item: &Value) -> Option<Card> {
        let sid = item
            .get("season_id")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new);
        let target_url = item
            .get("url")
            .and_then(Value::as_str)
            .and_then(normalize_https_url)
            .or_else(|| sid.and_then(|id| Url::parse(&SeasonLink::Season(id).address()).ok()))?;
        let title = strip_html_tags(item.get("title").and_then(Value::as_str)?);
        let cover = item
            .get("ss_horizontal_cover")
            .or_else(|| item.get("cover"))
            .and_then(Value::as_str)
            .and_then(|u| proxy_image_url(&self.media_base, u));
        let stat = item.get("stat");
        let badge = item
            .get("badge")
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("badge_info")
                    .and_then(|b| b.get("text"))
                    .and_then(Value::as_str)
            })
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| Some(String::from("番剧")));
        let reason = item
            .get("new_ep")
            .and_then(|n| n.get("index_show"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        Some(Card {
            target: CardTarget::Season(target_url),
            title,
            cover,
            owner: String::new(),
            owner_id: None,
            aid: None,
            cid: None,
            duration: None,
            views: stat.and_then(|s| s.get("view")).and_then(parse_u64_field),
            danmaku: stat.and_then(|s| s.get("danmaku")).and_then(parse_u64_field),
            likes: None,
            published: None,
            categories: Vec::new(),
            reason,
            badge,
            followed: false,
            app_feedback: None,
        })
    }
}

impl Feeds for LiveRemote {
    fn recommendations(
        &self,
        source: FeedSource,
        request: PageRequest,
        cookie: Option<&HeaderValue>,
        _access_key: Option<&str>,
        buvid: Option<&Buvid>,
    ) -> Result<FeedCardsPage, RequestError> {
        let (index, fresh_type) = match request {
            PageRequest::Initial => (0_u32, 0_u8),
            PageRequest::Refresh(n) => (n, 3_u8),
            PageRequest::More(n) => (n, 4_u8),
        };
        let path = match source {
            FeedSource::Desktop => format!(
                "/x/web-interface/wbi/index/top/feed/rcmd?fresh_idx={index}&fresh_type={fresh_type}&plat=1&feed_version=V1&ps=30&x_num=3&y_num=4&pc_wx_install=0&pc_wx_gm_install=0"
            ),
            FeedSource::Web | FeedSource::App => format!(
                "/x/web-interface/wbi/index/top/feed/rcmd?fresh_idx={index}&fresh_type={fresh_type}&version=1&feed_version=V8&homepage_ver=1&ps=20&brush={index}"
            ),
        };
        let guest_cookie = cookie.is_none().then(|| account_cookie(None, buvid)).flatten();
        let passed_cookie = cookie.or(guest_cookie.as_ref());
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            passed_cookie,
            None,
            true,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        let cards: Vec<Card> = data
            .get("item")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| self.parse_video_card(v))
                    .collect()
            })
            .unwrap_or_default();
        let next = (!cards.is_empty()).then(|| index.checked_add(1)).flatten();
        Ok(FeedCardsPage { cards, next })
    }

    fn popular_page(
        &self,
        page: u32,
        cookie: Option<&HeaderValue>,
    ) -> Result<FeedCardsPage, RequestError> {
        let pn = page.max(1);
        let path = format!("/x/web-interface/popular?ps=20&pn={pn}");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        let cards: Vec<Card> = data
            .get("list")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| self.parse_video_card(v))
                    .collect()
            })
            .unwrap_or_default();
        let has_more = !cards.is_empty()
            && data
                .get("no_more")
                .and_then(Value::as_bool)
                .map_or(cards.len() >= 20, |v| !v);
        Ok(FeedCardsPage {
            cards,
            next: has_more.then(|| pn.checked_add(1)).flatten(),
        })
    }

    fn classics(
        &self,
        page: u32,
        cookie: Option<&HeaderValue>,
    ) -> Result<FeedCardsPage, RequestError> {
        let pn = page.max(1);
        let path = format!(
            "/x/web-interface/popular/precious?page={pn}&page_size=100&web_location=333.934"
        );
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some("https://www.bilibili.com/v/popular/history"),
        )?;
        let cards: Vec<Card> = data
            .get("list")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| self.parse_video_card(v))
                    .collect()
            })
            .unwrap_or_default();
        Ok(FeedCardsPage { cards, next: None })
    }

    fn ranking_cards(
        &self,
        category: RankCategory,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<Card>, RequestError> {
        enum RankTarget {
            Region(u16),
            Season(u8),
        }
        let target = match category {
            RankCategory::All => RankTarget::Region(0),
            RankCategory::Anime => RankTarget::Season(1),
            RankCategory::Guochuang => RankTarget::Season(4),
            RankCategory::Douga => RankTarget::Region(1005),
            RankCategory::Music => RankTarget::Region(1003),
            RankCategory::Dance => RankTarget::Region(1004),
            RankCategory::Game => RankTarget::Region(1008),
            RankCategory::Knowledge => RankTarget::Region(1010),
            RankCategory::Tech => RankTarget::Region(1012),
            RankCategory::Sports => RankTarget::Region(1018),
            RankCategory::Car => RankTarget::Region(1013),
            RankCategory::Food => RankTarget::Region(1020),
            RankCategory::Animal => RankTarget::Region(1024),
            RankCategory::Kichiku => RankTarget::Region(1007),
            RankCategory::Fashion => RankTarget::Region(1014),
            RankCategory::Ent => RankTarget::Region(1002),
            RankCategory::Cinephile => RankTarget::Region(1001),
            RankCategory::Documentary => RankTarget::Season(3),
            RankCategory::Movie => RankTarget::Season(2),
            RankCategory::Tv => RankTarget::Season(5),
            RankCategory::Variety => RankTarget::Season(7),
        };
        match target {
            RankTarget::Region(rid) => {
                let path = format!("/x/web-interface/ranking/v2?rid={rid}&type=all");
                let (data, _) = self.bili_json_opts(
                    "api",
                    "GET",
                    &path,
                    cookie,
                    None,
                    true,
                    false,
                    Some("https://www.bilibili.com/"),
                )?;
                Ok(data
                    .get("list")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|v| self.parse_video_card(v))
                            .collect()
                    })
                    .unwrap_or_default())
            }
            RankTarget::Season(kind) => {
                let endpoint = if kind == 1 {
                    "/pgc/web/rank/list"
                } else {
                    "/pgc/season/rank/web/list"
                };
                let path = format!("{endpoint}?season_type={kind}&day=3");
                let (data, _) = self.bili_json_opts(
                    "api",
                    "GET",
                    &path,
                    cookie,
                    None,
                    true,
                    false,
                    Some("https://www.bilibili.com/"),
                )?;
                Ok(data
                    .get("list")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|v| self.parse_season_rank_card(v))
                            .collect()
                    })
                    .unwrap_or_default())
            }
        }
    }

    fn weekly_issues(&self, cookie: Option<&HeaderValue>) -> Result<Vec<WeeklyIssue>, RequestError> {
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            "/x/web-interface/popular/series/list?web_location=333.934",
            cookie,
            None,
            true,
            false,
            Some("https://www.bilibili.com/v/popular/weekly"),
        )?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|row| {
                        let number = u32::try_from(row.get("number")?.as_u64()?).ok()?;
                        if number == 0 {
                            return None;
                        }
                        let name = row.get("name")?.as_str()?.trim().to_owned();
                        if name.is_empty() {
                            return None;
                        }
                        let subject = row
                            .get("subject")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("")
                            .to_owned();
                        let dates = parse_weekly_issue_dates(&name);
                        Some(WeeklyIssue {
                            number,
                            name,
                            subject,
                            dates,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn weekly(&self, number: u32, cookie: Option<&HeaderValue>) -> Result<Vec<Card>, RequestError> {
        let path = format!(
            "/x/web-interface/popular/series/one?number={number}&web_location=333.934"
        );
        let referer = format!("https://www.bilibili.com/v/popular/weekly?num={number}");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some(&referer),
        )?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| self.parse_video_card(v))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn related_cards(
        &self,
        bvid: &Bvid,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<Card>, RequestError> {
        let path = format!("/x/web-interface/archive/related?bvid={bvid}");
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            Some(&referer),
        )?;
        let mut seen = HashSet::new();
        Ok(data
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| self.parse_video_card(v))
                    .filter(|card| {
                        card.bvid().as_ref() != Some(bvid) && seen.insert(card.target.clone())
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl FeedActions for LiveRemote {
    fn app_feedback(
        &self,
        _access_key: &str,
        _feedback: &AppFeedback,
        _reason: &FeedbackReason,
        _undo: bool,
    ) -> Result<(), RequestError> {
        Err(unsupported("推荐反馈上报"))
    }
    fn web_dislike(
        &self,
        _access_key: &str,
        _aid: NonZeroU64,
        _undo: bool,
    ) -> Result<(), RequestError> {
        Err(unsupported("点踩推荐反馈"))
    }
    fn watch_later(
        &self,
        cookie: &HeaderValue,
        csrf: &str,
        id: &VideoId,
    ) -> Result<(), RequestError> {
        let body = match id {
            VideoId::Bv(bvid) => format!("bvid={bvid}&csrf={csrf}"),
            VideoId::Av(aid) => format!("aid={aid}&csrf={csrf}"),
        };
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v2/history/toview/add",
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }
    fn block_creator(
        &self,
        cookie: &HeaderValue,
        csrf: &str,
        uid: NonZeroU64,
    ) -> Result<(), RequestError> {
        let body = format!("fid={uid}&act=5&re_src=11&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/relation/modify",
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }
    fn blocked_creators(&self, cookie: &HeaderValue) -> Result<HashSet<NonZeroU64>, RequestError> {
        let (data, _) = call_bili_json(
            &self.api_base,
            "api",
            "GET",
            "/x/relation/blacks?pn=1&ps=50",
            Some(cookie),
            None,
            false,
        )?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| {
                        u.get("mid")
                            .and_then(parse_u64_field)
                            .and_then(NonZeroU64::new)
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl Search for LiveRemote {
    fn search(
        &self,
        keyword: &str,
        category: SearchCategory,
        filters: SearchFilters,
        page: NonZeroU32,
        cookie: Option<&HeaderValue>,
    ) -> Result<SearchPage, RequestError> {
        let encoded_kw: String =
            url::form_urlencoded::byte_serialize(keyword.trim().as_bytes()).collect();
        let search_type = match category {
            SearchCategory::All => "video",
            SearchCategory::Bangumi => "media_bangumi",
            SearchCategory::Film => "media_ft",
            SearchCategory::Live => "live_room",
            SearchCategory::User => "bili_user",
            SearchCategory::Article => "article",
        };
        let mut path = format!(
            "/x/web-interface/wbi/search/type?search_type={search_type}&keyword={encoded_kw}&page={page}&page_size=20&platform=pc&web_location=1430654"
        );
        match category {
            SearchCategory::All => {
                if let Some(order) = filters.order {
                    let ord = match order {
                        ContentSort::Views => "click",
                        ContentSort::Published => "pubdate",
                        ContentSort::Danmaku => "dm",
                        ContentSort::Favorites => "stow",
                        ContentSort::Comments => "scores",
                        ContentSort::Likes => "attention",
                    };
                    path.push_str(&format!("&order={ord}"));
                }
                if let Some(dur) = filters.duration {
                    let code = match dur {
                        VideoDuration::UnderTenMinutes => 1,
                        VideoDuration::TenToThirtyMinutes => 2,
                        VideoDuration::ThirtyToSixtyMinutes => 3,
                        VideoDuration::OverSixtyMinutes => 4,
                    };
                    path.push_str(&format!("&duration={code}"));
                }
                if let Some(region) = filters.video_region {
                    let tid = match region {
                        VideoRegion::Animation => 1,
                        VideoRegion::Bangumi => 13,
                        VideoRegion::ChineseAnimation => 167,
                        VideoRegion::Music => 3,
                        VideoRegion::Dance => 129,
                        VideoRegion::Games => 4,
                        VideoRegion::Knowledge => 36,
                        VideoRegion::Technology => 188,
                        VideoRegion::Sports => 234,
                        VideoRegion::Cars => 223,
                        VideoRegion::Life => 160,
                        VideoRegion::Food => 211,
                        VideoRegion::Animals => 217,
                        VideoRegion::Kichiku => 119,
                        VideoRegion::Fashion => 155,
                        VideoRegion::News => 202,
                        VideoRegion::Entertainment => 5,
                        VideoRegion::Film => 181,
                        VideoRegion::Documentaries => 177,
                        VideoRegion::Movies => 23,
                        VideoRegion::Series => 11,
                    };
                    path.push_str(&format!("&tids={tid}"));
                }
                if let Some(published) = filters.published {
                    path.push_str(&format!(
                        "&pubtime_begin_s={}&pubtime_end_s={}",
                        PublishedRange::begin_unix_seconds(published),
                        PublishedRange::inclusive_end_unix_seconds(published)
                    ));
                }
            }
            SearchCategory::User => {
                if let Some(sort) = filters.user_sort {
                    let (ord, dir) = match sort {
                        UserSort::MostFollowers => ("fans", 0),
                        UserSort::FewestFollowers => ("fans", 1),
                        UserSort::HighestLevel => ("level", 0),
                        UserSort::LowestLevel => ("level", 1),
                    };
                    path.push_str(&format!("&order={ord}&order_sort={dir}"));
                }
                if let Some(kind) = filters.user_kind {
                    let code = match kind {
                        UserKind::Creator => 1,
                        UserKind::Regular => 2,
                        UserKind::Verified => 3,
                    };
                    path.push_str(&format!("&user_type={code}"));
                }
            }
            SearchCategory::Article => {
                if let Some(order) = filters.order {
                    let ord = match order {
                        ContentSort::Views => "click",
                        ContentSort::Published => "pubdate",
                        ContentSort::Danmaku => "dm",
                        ContentSort::Favorites => "stow",
                        ContentSort::Comments => "scores",
                        ContentSort::Likes => "attention",
                    };
                    path.push_str(&format!("&order={ord}"));
                }
                if let Some(region) = filters.article_region {
                    let code = match region {
                        ArticleRegion::Animation => 2,
                        ArticleRegion::Games => 1,
                        ArticleRegion::Film => 28,
                        ArticleRegion::Life => 3,
                        ArticleRegion::Interests => 29,
                        ArticleRegion::LightNovels => 16,
                        ArticleRegion::Technology => 17,
                        ArticleRegion::Notes => 41,
                    };
                    path.push_str(&format!("&category_id={code}"));
                }
            }
            _ => {}
        }
        let referer = format!("https://search.bilibili.com/{search_type}?keyword={encoded_kw}");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some(&referer),
        )?;
        let rows = data.get("result").and_then(Value::as_array);
        let items: Vec<SearchItem> = rows
            .map(|arr| {
                arr.iter()
                    .filter_map(|row| match category {
                        SearchCategory::All => {
                            let card = self.parse_video_card(row)?;
                            let bvid = card.bvid()?;
                            Some(SearchItem {
                                target: LinkTarget::Video(VideoLink {
                                    id: VideoId::Bv(bvid),
                                    part: None,
                                    start: None,
                                }),
                                title: card.title,
                                kind: SearchKind::Video(SearchVideo {
                                    author: Some(card.owner),
                                    duration: card.duration.map(Duration::from_secs),
                                    views: card.views,
                                    published: card
                                        .published
                                        .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)),
                                }),
                                cover: card.cover,
                                uid: card.owner_id,
                            })
                        }
                        SearchCategory::Bangumi | SearchCategory::Film => {
                            let sid = row
                                .get("season_id")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?;
                            let kind_cat = if category == SearchCategory::Bangumi {
                                BrowseKind::Anime
                            } else {
                                BrowseKind::Film
                            };
                            Some(SearchItem {
                                target: LinkTarget::Page(
                                    Url::parse(&SeasonLink::Season(sid).address()).ok()?,
                                ),
                                title: strip_html_tags(row.get("title")?.as_str()?),
                                kind: SearchKind::Season(SearchSeason {
                                    category: kind_cat,
                                    kind: row
                                        .get("season_type_name")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                    episodes: row
                                        .get("index_show")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                    synopsis: row
                                        .get("desc")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                    score: row
                                        .get("media_score")
                                        .and_then(|s| s.get("score"))
                                        .and_then(Value::as_f64),
                                    year: None,
                                }),
                                cover: row
                                    .get("cover")
                                    .and_then(Value::as_str)
                                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                                uid: None,
                            })
                        }
                        SearchCategory::Live => {
                            let room = row
                                .get("roomid")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?;
                            Some(SearchItem {
                                target: LinkTarget::Page(
                                    Url::parse(&format!("https://live.bilibili.com/{room}")).ok()?,
                                ),
                                title: strip_html_tags(row.get("title")?.as_str()?),
                                kind: SearchKind::Live(SearchLive {
                                    room,
                                    is_live: Some(
                                        row.get("live_status").and_then(Value::as_u64) == Some(1),
                                    ),
                                    viewers: row.get("online").and_then(Value::as_u64),
                                    author: row
                                        .get("uname")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                    category: row
                                        .get("cate_name")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                }),
                                cover: row
                                    .get("user_cover")
                                    .or_else(|| row.get("uface"))
                                    .and_then(Value::as_str)
                                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                                uid: row
                                    .get("uid")
                                    .and_then(parse_u64_field)
                                    .and_then(NonZeroU64::new),
                            })
                        }
                        SearchCategory::User => {
                            let uid = row
                                .get("mid")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?;
                            Some(SearchItem {
                                target: LinkTarget::Page(
                                    Url::parse(&format!("https://space.bilibili.com/{uid}")).ok()?,
                                ),
                                title: row.get("uname")?.as_str()?.to_owned(),
                                kind: SearchKind::User(SearchUser {
                                    followers: row.get("fans").and_then(Value::as_u64),
                                    videos: row.get("videos").and_then(Value::as_u64),
                                    bio: row
                                        .get("usign")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                }),
                                cover: row
                                    .get("upic")
                                    .and_then(Value::as_str)
                                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                                uid: Some(uid),
                            })
                        }
                        SearchCategory::Article => {
                            let id = row
                                .get("id")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?;
                            Some(SearchItem {
                                target: LinkTarget::Page(ArticleSource::Read(id).url()),
                                title: strip_html_tags(row.get("title")?.as_str()?),
                                kind: SearchKind::Article {
                                    subtitle: row
                                        .get("desc")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned(),
                                },
                                cover: row
                                    .get("image_urls")
                                    .and_then(Value::as_array)
                                    .and_then(|a| a.first())
                                    .and_then(Value::as_str)
                                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                                uid: row
                                    .get("mid")
                                    .and_then(parse_u64_field)
                                    .and_then(NonZeroU64::new),
                            })
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let num_pages = data.get("numPages").and_then(Value::as_u64).unwrap_or(1);
        Ok(SearchPage {
            items,
            has_next: u64::from(page.get()) < num_pages,
        })
    }

    fn search_suggestions(
        &self,
        keyword: &str,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<String>, RequestError> {
        let encoded_kw: String =
            url::form_urlencoded::byte_serialize(keyword.trim().as_bytes()).collect();
        let path = format!("/main/suggest?term={encoded_kw}");
        let reply = self.bili_proxy_opts(
            "search",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            false,
            Some("https://search.bilibili.com/"),
        )?;
        let Ok(root) = serde_json::from_str::<Value>(&reply.body) else {
            return Ok(Vec::new());
        };
        Ok(root
            .get("result")
            .and_then(|r| r.get("tag"))
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(|t| t.get("value").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn search_hot(&self, cookie: Option<&HeaderValue>) -> Result<Vec<String>, RequestError> {
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            "/x/web-interface/wbi/search/square?limit=10",
            cookie,
            None,
            true,
            false,
            Some("https://search.bilibili.com/"),
        )?;
        Ok(data
            .get("trending")
            .and_then(|t| t.get("list"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.get("keyword")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn search_discovery(&self, cookie: Option<&HeaderValue>) -> Result<Vec<String>, RequestError> {
        self.search_hot(cookie)
    }

    fn search_default(
        &self,
        cookie: Option<&HeaderValue>,
    ) -> Result<Option<SearchDefault>, RequestError> {
        if let Ok((data, _)) = self.bili_json_opts(
            "api",
            "GET",
            "/x/web-interface/wbi/search/default",
            cookie,
            None,
            true,
            false,
            Some("https://www.bilibili.com/"),
        ) && let Some(label) = data
            .get("show_name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let name = data
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(label);
            return Ok(Some(SearchDefault {
                label: label.to_owned(),
                action: SearchDefaultAction::Search(name.to_owned()),
            }));
        }
        Ok(None)
    }
}

fn flag_enabled(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.as_bool() == Some(true) || v.as_u64() == Some(1))
}

fn parse_frame_rate(value: Option<&Value>) -> Option<f64> {
    let v = value?;
    let fps = v.as_f64().or_else(|| {
        let text = v.as_str()?.trim();
        if let Some((n, d)) = text.split_once('/') {
            let num = n.trim().parse::<u32>().ok()?;
            let den = d.trim().parse::<NonZeroU32>().ok()?;
            Some(f64::from(num) / f64::from(den.get()))
        } else {
            text.parse().ok()
        }
    })?;
    (fps.is_finite() && fps > 0.0 && fps <= 1000.0).then_some(fps)
}

fn codec_from_dash(codecid: Option<u64>, codecs: Option<&str>) -> Option<Codec> {
    codecid
        .and_then(|c| u32::try_from(c).ok())
        .and_then(Codec::from_code)
        .or_else(|| match codecs?.split('.').next()? {
            "avc" | "avc1" | "avc3" => Some(Codec::Avc),
            "hevc" | "hvc1" | "hev1" | "dvhe" | "dvh1" => Some(Codec::Hevc),
            "av1" | "av01" => Some(Codec::Av1),
            _ => None,
        })
}

fn collect_proxied_urls(media_base: &str, item: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |raw: &str| {
        if let Some(proxied) = proxy_media_url(media_base, raw)
            && !out.contains(&proxied)
        {
            out.push(proxied);
        }
    };
    for key in ["baseUrl", "base_url", "url"] {
        if let Some(s) = item.get(key).and_then(Value::as_str) {
            push(s);
        }
    }
    for key in ["backupUrl", "backup_url"] {
        if let Some(arr) = item.get(key).and_then(Value::as_array) {
            for entry in arr {
                if let Some(s) = entry.as_str() {
                    push(s);
                }
            }
        }
    }
    out
}

fn parse_support_format_availability(
    fmt: &Value,
    quality: u32,
    ugc: bool,
    authenticated: bool,
) -> QualityAvailability {
    let need_vip = fmt.get("need_vip").and_then(|v| {
        v.as_bool()
            .or_else(|| v.as_u64().map(|n| n != 0))
    });
    let need_login = flag_enabled(fmt.get("need_login"));
    match need_vip {
        Some(true) => QualityAvailability::Membership,
        _ if !authenticated && need_login => QualityAvailability::SignIn,
        None if ugc
            && matches!(
                VideoQuality::from_code(quality),
                Some(
                    VideoQuality::P1080High
                        | VideoQuality::P1080p60
                        | VideoQuality::P4k
                        | VideoQuality::P8k
                        | VideoQuality::Hdr
                        | VideoQuality::DolbyVision
                )
            ) =>
        {
            QualityAvailability::Membership
        }
        _ => QualityAvailability::Unavailable,
    }
}

fn parse_playurl_resume_position(data: &Value, cid: NonZeroU64) -> Option<Duration> {
    let millis = if data.get("last_play_cid").and_then(parse_u64_field) == Some(cid.get()) {
        data.get("last_play_time").and_then(Value::as_i64)
    } else {
        data.get("watch_progress")
            .or_else(|| {
                data.get("play_view_business_info")?
                    .get("user_status")?
                    .get("watch_progress")
            })
            .and_then(|wp| {
                wp.get("current_watch_progress")
                    .or_else(|| wp.get("current_progress"))
                    .and_then(Value::as_i64)
            })
    }?;
    u64::try_from(millis)
        .ok()
        .and_then(NonZeroU64::new)
        .map(|ms| Duration::from_millis(ms.get()))
}

fn parse_playurl_volume(data: &Value) -> Option<TrackVolume> {
    data.get("volume")
        .or_else(|| data.get("dash").and_then(|d| d.get("volume")))
        .and_then(|v| serde_json::from_value::<TrackVolume>(v.clone()).ok())
}

fn parse_playurl_translations(data: &Value) -> Vec<TranslationLanguage> {
    let Some(lang) = data.get("language") else {
        return Vec::new();
    };
    if lang.get("support").and_then(Value::as_bool) == Some(false) {
        return Vec::new();
    }
    let Some(items) = lang.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    items
        .iter()
        .filter_map(|item| {
            let code_val = item.get("lang")?.clone();
            let code: TranslationCode = serde_json::from_value(code_val).ok()?;
            if code.as_str().is_empty() || !seen.insert(code.as_str().to_owned()) {
                return None;
            }
            let label = item
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| code.as_str())
                .to_owned();
            Some(TranslationLanguage {
                code,
                label,
                automatic: item.get("production_type").and_then(Value::as_u64) == Some(2),
            })
        })
        .collect()
}

fn parse_pgc_clip_segments(data: &Value) -> Vec<PgcSegment> {
    data.get("clip_info_list")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|clip| {
                    let kind = match clip.get("clipType").and_then(Value::as_str)? {
                        "CLIP_TYPE_OP" => PgcKind::Opening,
                        "CLIP_TYPE_ED" => PgcKind::Ending,
                        _ => return None,
                    };
                    let start = clip.get("start")?.as_f64()?;
                    let end = clip.get("end")?.as_f64()?;
                    Some(PgcSegment {
                        kind,
                        interval: Interval::new(start, end)?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

struct VodCatalogContext<'a> {
    media_base: &'a str,
    bvid: &'a Bvid,
    cid: NonZeroU64,
    episode: Option<PlaybackEpisode>,
    authenticated: bool,
    max_video_quality: u32,
}

fn merge_vod_playurl_into_catalog(
    ctx: &VodCatalogContext<'_>,
    raw_data: &Value,
    catalog: &mut StreamCatalog,
    advertised: &mut BTreeMap<u32, VideoFormat>,
) -> Result<(), RequestError> {
    let VodCatalogContext {
        media_base,
        bvid,
        cid,
        episode,
        authenticated,
        max_video_quality,
    } = *ctx;
    let data = raw_data.get("video_info").unwrap_or(raw_data);
    if flag_enabled(data.get("is_drm")) {
        return Err(RequestError::Unavailable(String::from("此视频使用 DRM 保护。")));
    }
    let ugc = episode.is_none();
    let is_preview = flag_enabled(data.get("is_preview"))
        || data
            .get("accept_description")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|v| v.as_str().is_some_and(|s| s.contains("试看")))
            });
    let area_limit = !ugc && flag_enabled(data.get("area_limit"));
    let need_pay = !ugc && flag_enabled(data.get("need_pay"));
    if area_limit {
        return Err(RequestError::PlaybackRestricted(PlaybackRestriction::Region));
    }
    if need_pay && !is_preview {
        return Err(RequestError::PlaybackRestricted(
            PlaybackRestriction::Purchase,
        ));
    }
    if is_preview && catalog.video.is_empty() {
        let restriction = if need_pay {
            PlaybackRestriction::Purchase
        } else {
            PlaybackRestriction::Unspecified
        };
        let limit = data
            .get("durl")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().try_fold(0_u64, |sum, seg| {
                    sum.checked_add(seg.get("length")?.as_u64().filter(|&ms| ms > 0)?)
                })
            })
            .filter(|&ms| ms > 0)
            .map(Duration::from_millis);
        catalog.access = PlaybackAccess::Preview { restriction, limit };
    }

    if catalog.volume.is_none() {
        catalog.volume = parse_playurl_volume(data);
    }
    if authenticated && catalog.resume_position.is_none() {
        catalog.resume_position = parse_playurl_resume_position(data, cid);
    }
    if catalog.translations.is_empty() {
        catalog.translations = parse_playurl_translations(data);
    }
    if catalog.translation == AudioTranslation::Off
        && let Some(cur) = data
            .get("cur_language")
            .and_then(|v| serde_json::from_value::<TranslationCode>(v.clone()).ok())
    {
        catalog.translation = AudioTranslation::from_code(Some(cur));
    }
    for segment in parse_pgc_clip_segments(data) {
        if !catalog.pgc_segments.contains(&segment) {
            catalog.pgc_segments.push(segment);
        }
    }

    let mut labels = BTreeMap::new();
    if let Some(formats) = data.get("support_formats").and_then(Value::as_array) {
        for fmt in formats {
            if let Some(q) = fmt
                .get("quality")
                .and_then(parse_u64_field)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&q| q > 0)
            {
                let label = fmt
                    .get("new_description")
                    .or_else(|| fmt.get("display_desc"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        VideoQuality::from_code(q)
                            .map_or_else(|| format!("画质 {q}"), |vq| vq.label().to_owned())
                    });
                labels.insert(q, label.clone());
                let availability =
                    parse_support_format_availability(fmt, q, ugc, authenticated);
                advertised.entry(q).or_insert(VideoFormat {
                    quality: q,
                    label,
                    availability,
                });
            }
        }
    }

    if let Some(dash) = data.get("dash") {
        let mut audio_entries: Vec<&Value> = Vec::new();
        if let Some(audios) = dash.get("audio").and_then(Value::as_array) {
            audio_entries.extend(audios.iter());
        }
        if let Some(dolby_audio) = dash
            .get("dolby")
            .and_then(|d| d.get("audio"))
            .and_then(Value::as_array)
        {
            audio_entries.extend(dolby_audio.iter());
        }
        if let Some(flac_audio) = dash.get("flac").and_then(|f| f.get("audio")) {
            if let Some(arr) = flac_audio.as_array() {
                audio_entries.extend(arr.iter());
            } else if flac_audio.is_object() {
                audio_entries.push(flac_audio);
            }
        }

        let mut seen_audio = HashSet::new();
        for a in audio_entries {
            let urls = collect_proxied_urls(media_base, a);
            if urls.is_empty() {
                continue;
            }
            let q = a
                .get("id")
                .and_then(parse_u64_field)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(AudioQuality::Kbps132.code());
            let codecid = a
                .get("codecid")
                .and_then(parse_u64_field)
                .and_then(|v| u32::try_from(v).ok());
            let key = a
                .get("codecs")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|c| !c.is_empty() && q != 0 && catalog.access == PlaybackAccess::Full)
                .map(|codec| AudioResourceKey {
                    video: bvid.as_str().to_owned(),
                    part: cid,
                    quality: q,
                    codec: codec.to_owned(),
                    codec_id: codecid,
                    language: catalog.translation.query_value().to_owned(),
                });
            let unique = seen_audio.insert(q);
            if let Some(existing) = catalog.audio.iter_mut().find(|t| t.quality == q) {
                if !unique || existing.key != key {
                    existing.key = None;
                }
                for u in urls {
                    if !existing.urls.contains(&u) {
                        existing.urls.push(u);
                    }
                }
            } else {
                catalog.audio.push(AudioTrack {
                    key,
                    quality: q,
                    label: AudioQuality::from_code(q)
                        .map_or_else(|| format!("音质 {q}"), |aq| aq.label().to_owned()),
                    bitrate_bps: a
                        .get("bandwidth")
                        .and_then(parse_u64_field)
                        .and_then(NonZeroU64::new),
                    urls,
                });
            }
        }

        if let Some(videos) = dash.get("video").and_then(Value::as_array) {
            for v in videos {
                let q = v
                    .get("id")
                    .and_then(parse_u64_field)
                    .and_then(|val| u32::try_from(val).ok())
                    .unwrap_or(VideoQuality::P720.code());
                if q > max_video_quality {
                    continue;
                }
                let urls = collect_proxied_urls(media_base, v);
                if urls.is_empty() {
                    continue;
                }
                let codec = codec_from_dash(
                    v.get("codecid").and_then(parse_u64_field),
                    v.get("codecs").and_then(Value::as_str),
                );
                let label = labels.get(&q).cloned().unwrap_or_else(|| {
                    VideoQuality::from_code(q)
                        .map_or_else(|| format!("画质 {q}"), |vq| vq.label().to_owned())
                });
                let frame_rate =
                    parse_frame_rate(v.get("frame_rate")).or_else(|| parse_frame_rate(v.get("frameRate")));
                catalog.add_video(
                    q,
                    label,
                    codec,
                    VideoSource {
                        manifest: VideoManifest {
                            frame_rate,
                            bitrate_bps: v
                                .get("bandwidth")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new),
                        },
                        segments: vec![urls],
                        separate_audio: true,
                    },
                );
            }
        }
    }

    let progressive_codec = data
        .get("video_codecid")
        .and_then(parse_u64_field)
        .and_then(|c| u32::try_from(c).ok())
        .and_then(Codec::from_code)
        .or(Some(Codec::Avc));

    let mut push_durl_group = |q: u32, durl_arr: &[Value]| {
        if q > max_video_quality || durl_arr.is_empty() {
            return;
        }
        let mut sorted: Vec<&Value> = durl_arr.iter().collect();
        sorted.sort_by_key(|seg| seg.get("order").and_then(parse_u64_field).unwrap_or(0));
        let segments: Vec<Vec<String>> = sorted
            .into_iter()
            .map(|seg| collect_proxied_urls(media_base, seg))
            .filter(|urls| !urls.is_empty())
            .collect();
        if segments.is_empty() {
            return;
        }
        let label = labels.get(&q).cloned().unwrap_or_else(|| {
            VideoQuality::from_code(q)
                .map_or_else(|| format!("画质 {q}"), |vq| vq.label().to_owned())
        });
        catalog.add_video(
            q,
            label,
            progressive_codec,
            VideoSource {
                manifest: VideoManifest::default(),
                segments,
                separate_audio: false,
            },
        );
    };

    if let Some(durls) = data.get("durls").and_then(Value::as_array) {
        for group in durls {
            if let Some(q) = group
                .get("quality")
                .and_then(parse_u64_field)
                .and_then(|v| u32::try_from(v).ok())
                && let Some(arr) = group.get("durl").and_then(Value::as_array)
            {
                push_durl_group(q, arr);
            }
        }
    }
    if let Some(durl) = data.get("durl").and_then(Value::as_array) {
        let q = data
            .get("quality")
            .and_then(parse_u64_field)
            .and_then(|val| u32::try_from(val).ok())
            .unwrap_or(VideoQuality::P720.code());
        push_durl_group(q, durl);
    }

    Ok(())
}

fn live_container_rank(container: Option<LiveContainer>) -> u8 {
    match container {
        Some(LiveContainer::Fmp4) => 0,
        Some(LiveContainer::Ts) => 1,
        Some(LiveContainer::Flv) => 2,
        None => 3,
    }
}

fn live_codec_rank(codec: Option<Codec>) -> u8 {
    match codec {
        Some(Codec::Avc) => 0,
        Some(Codec::Hevc) => 1,
        Some(Codec::Av1) => 2,
        None => 3,
    }
}

fn parse_live_stream_from_playinfo(
    media_base: &str,
    room: NonZeroU64,
    requested_quality: Option<u32>,
    pdata: &Value,
) -> Result<LiveStream, RequestError> {
    let unavailable = || RequestError::Unavailable(String::from("哔哩哔哩未提供此直播间的播放地址。"));
    let playurl = pdata
        .get("playurl_info")
        .and_then(|p| p.get("playurl"))
        .ok_or_else(unavailable)?;

    let labels: BTreeMap<u32, String> = playurl
        .get("g_qn_desc")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|row| {
                    let qn = row
                        .get("qn")
                        .and_then(parse_u64_field)
                        .and_then(|n| u32::try_from(n).ok())?;
                    let desc = row.get("desc")?.as_str()?.trim().to_owned();
                    (!desc.is_empty()).then_some((qn, desc))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut accepted_qns = HashSet::new();
    let mut buckets: BTreeMap<u32, Vec<(String, LiveSourceMetadata)>> = BTreeMap::new();

    if let Some(protocols) = playurl.get("stream").and_then(Value::as_array) {
        for proto in protocols {
            let proto_name = proto
                .get("protocol_name")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !proto_name.is_empty() && proto_name != "http_hls" && proto_name != "http_stream" {
                continue;
            }
            let Some(formats) = proto.get("format").and_then(Value::as_array) else {
                continue;
            };
            for fmt in formats {
                let container = match fmt.get("format_name").and_then(Value::as_str) {
                    Some("fmp4") => Some(LiveContainer::Fmp4),
                    Some("ts") => Some(LiveContainer::Ts),
                    Some("flv") => Some(LiveContainer::Flv),
                    _ => None,
                };
                let Some(codecs) = fmt.get("codec").and_then(Value::as_array) else {
                    continue;
                };
                for codec_obj in codecs {
                    let Some(current_qn) = codec_obj
                        .get("current_qn")
                        .and_then(parse_u64_field)
                        .and_then(|n| u32::try_from(n).ok())
                    else {
                        continue;
                    };
                    let Some(base_url) = codec_obj.get("base_url").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(url_infos) = codec_obj.get("url_info").and_then(Value::as_array) else {
                        continue;
                    };
                    let codec = match codec_obj.get("codec_name").and_then(Value::as_str) {
                        Some("avc") => Some(Codec::Avc),
                        Some("hevc") => Some(Codec::Hevc),
                        Some("av1") => Some(Codec::Av1),
                        _ => None,
                    };
                    let meta = LiveSourceMetadata { container, codec };

                    let mut urls = Vec::new();
                    for info in url_infos {
                        let Some(host) = info.get("host").and_then(Value::as_str) else {
                            continue;
                        };
                        let extra = info.get("extra").and_then(Value::as_str).unwrap_or("");
                        let full = format!("{host}{base_url}{extra}");
                        if let Some(proxied) = proxy_live_media_url(media_base, &full)
                            && !urls.contains(&proxied)
                        {
                            urls.push(proxied);
                        }
                    }
                    if urls.is_empty() {
                        continue;
                    }
                    accepted_qns.insert(current_qn);
                    if let Some(acc) = codec_obj.get("accept_qn").and_then(Value::as_array) {
                        for entry in acc {
                            if let Some(qn) = parse_u64_field(entry).and_then(|n| u32::try_from(n).ok()) {
                                accepted_qns.insert(qn);
                            }
                        }
                    }
                    let list = buckets.entry(current_qn).or_default();
                    for url in urls {
                        if let Some((_, existing)) = list.iter_mut().find(|(u, _)| *u == url) {
                            existing.container = existing.container.or(meta.container);
                            existing.codec = existing.codec.or(meta.codec);
                        } else {
                            list.push((url, meta));
                        }
                    }
                }
            }
        }
    }

    let (quality, mut entries) = match requested_quality {
        Some(req) => buckets
            .into_iter()
            .min_by_key(|(qn, _)| quality_distance(*qn, req)),
        None => buckets.pop_last(),
    }
    .ok_or_else(unavailable)?;

    entries.sort_by_key(|(_, meta)| {
        (
            live_container_rank(meta.container),
            live_codec_rank(meta.codec),
        )
    });

    let mut qualities: Vec<(u32, String)> = if labels.is_empty() {
        accepted_qns
            .into_iter()
            .map(|qn| {
                let label = LiveQuality::from_code(qn)
                    .map_or_else(|| format!("画质 {qn}"), |q| q.label().to_owned());
                (qn, label)
            })
            .collect()
    } else {
        let mut out: Vec<(u32, String)> = labels
            .iter()
            .filter(|(qn, _)| accepted_qns.contains(qn))
            .map(|(&qn, desc)| (qn, desc.clone()))
            .collect();
        if !out.iter().any(|(qn, _)| *qn == quality) {
            let label = labels
                .get(&quality)
                .cloned()
                .or_else(|| LiveQuality::from_code(quality).map(|q| q.label().to_owned()))
                .unwrap_or_else(|| format!("画质 {quality}"));
            out.push((quality, label));
        }
        out
    };
    qualities.sort_by_key(|&(qn, _)| std::cmp::Reverse(qn));

    let (urls, metadata): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
    let candidates = urls
        .into_iter()
        .map(|url| MediaCandidate { url, audio: None })
        .collect();
    let media = Media {
        audio_key: None,
        volume: None,
        referer: format!("https://live.bilibili.com/{room}"),
        candidates,
    };
    Ok(LiveStream::new(quality, qualities, media).with_metadata(metadata))
}

fn live_area_from_ids(parent: Option<u64>, id: Option<u64>) -> Option<StreamLiveArea> {
    Some(StreamLiveArea {
        parent_id: NonZeroU64::new(parent?)?,
        id: NonZeroU64::new(id?)?,
    })
}

impl StreamsPort for LiveRemote {
    fn stream_catalog(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        episode: Option<PlaybackEpisode>,
        options: StreamOptions<'_>,
    ) -> Result<StreamCatalog, RequestError> {
        let guest_ugc = !options.authenticated && episode.is_none();
        let try_look = !options.authenticated && options.guest_1080;
        let guest_target = if options.guest_1080 {
            VideoQuality::P1080.code()
        } else {
            VideoQuality::P720.code()
        };
        let max_quality = if guest_ugc { guest_target } else { u32::MAX };
        let initial_qn = if guest_ugc {
            guest_target
        } else {
            VideoQuality::HdrVivid.code()
        };
        let referer = match episode {
            Some(ep) => ep.referer(),
            None => format!("https://www.bilibili.com/video/{bvid}/"),
        };

        let request_playurl = |qn: u32, fnval: u32, progressive_h5: bool| -> Result<Value, RequestError> {
            let mut params = vec![
                ("bvid", bvid.as_str().to_owned()),
                ("cid", cid.to_string()),
                ("qn", qn.to_string()),
                ("fnval", fnval.to_string()),
                ("fnver", String::from("0")),
                ("fourk", String::from("1")),
                ("voice_balance", String::from("1")),
            ];
            if fnval > 0 && try_look {
                params.push(("try_look", String::from("1")));
            }
            if let Some(translation) = options.translation {
                let code = translation.query_value();
                if !code.is_empty() {
                    params.push(("cur_language", code.to_owned()));
                }
            }
            let (endpoint, use_wbi) = match episode {
                Some(PlaybackEpisode::Bangumi(ep_id)) => {
                    params.push(("ep_id", ep_id.to_string()));
                    ("/pgc/player/web/v2/playurl", false)
                }
                Some(PlaybackEpisode::Course { id, aid }) => {
                    params.push(("ep_id", id.to_string()));
                    params.push(("avid", aid.to_string()));
                    ("/pugv/player/web/playurl", false)
                }
                None => {
                    if progressive_h5 {
                        params.push(("platform", String::from("html5")));
                        params.push(("high_quality", String::from("1")));
                    }
                    params.push(("web_location", String::from("1315873")));
                    ("/x/player/wbi/playurl", true)
                }
            };
            let query = encode_form_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
            let path = format!("{endpoint}?{query}");
            let (data, _) = self.bili_json_opts(
                "api",
                "GET",
                &path,
                options.cookie,
                None,
                use_wbi,
                false,
                Some(&referer),
            )?;
            Ok(data)
        };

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
            referer: referer.clone(),
        };
        let mut advertised = BTreeMap::new();
        let vod_ctx = VodCatalogContext {
            media_base: &self.media_base,
            bvid,
            cid,
            episode,
            authenticated: options.authenticated,
            max_video_quality: max_quality,
        };

        let first = request_playurl(initial_qn, 4048, false)?;
        merge_vod_playurl_into_catalog(&vod_ctx, &first, &mut catalog, &mut advertised)?;
        if let Some(expected) = options.translation
            && *expected != catalog.translation
        {
            return Err(RequestError::Unavailable(String::from(
                "哔哩哔哩未返回所选的原声翻译。",
            )));
        }

        if catalog.video.is_empty()
            || (guest_ugc
                && !matches!(catalog.access, PlaybackAccess::Preview { .. })
                && !catalog.video.iter().any(|t| t.quality >= guest_target))
        {
            let fallback_qn = if guest_ugc {
                guest_target
            } else {
                VideoQuality::HdrVivid.code()
            };
            if let Ok(fallback) = request_playurl(fallback_qn, 0, true) {
                let _ = merge_vod_playurl_into_catalog(
                    &vod_ctx,
                    &fallback,
                    &mut catalog,
                    &mut advertised,
                );
            }
        } else if options.authenticated
            && episode.is_none()
            && catalog.access == PlaybackAccess::Full
            && !catalog
                .video
                .iter()
                .any(|t| t.quality <= VideoQuality::P1080.code())
            && let Some((&standard_qn, _)) = advertised.range(..=VideoQuality::P1080.code()).next_back()
            && let Ok(standard) = request_playurl(standard_qn, 4048, false)
        {
            let _ = merge_vod_playurl_into_catalog(
                &vod_ctx,
                &standard,
                &mut catalog,
                &mut advertised,
            );
        }

        if catalog.video.is_empty() {
            return Err(RequestError::Unavailable(String::from(
                "B 站未返回浏览器可直接播放的视频流。",
            )));
        }

        catalog.advertised_formats = advertised.into_values().collect();
        catalog
            .video
            .sort_by_key(|track| std::cmp::Reverse(track.quality));
        catalog
            .audio
            .sort_by_key(|track| std::cmp::Reverse(audio_rank(track.quality)));
        catalog
            .pgc_segments
            .sort_by(|left, right| left.interval.start().total_cmp(&right.interval.start()));
        Ok(catalog)
    }

    fn probe_cdn(&self, _endpoint: &CdnEndpoint) -> Result<CdnMeasurement, RequestError> {
        Err(unsupported("浏览器内 CDN 节点直连测速"))
    }

    fn cdn_latency(&self, _endpoint: &CdnEndpoint) -> Result<Duration, RequestError> {
        Err(unsupported("浏览器内 CDN 延迟探测"))
    }

    fn live_room(
        &self,
        room: NonZeroU64,
        quality: Option<u32>,
        audio_only: bool,
        cookie: Option<&HeaderValue>,
    ) -> Result<LiveRoom, RequestError> {
        let mut played = self.live_room_play(room, quality, audio_only, cookie)?;
        if played.info.title.is_empty()
            && let Ok(info) = self.live_room_info(played.info.id, cookie)
        {
            played.info = LiveRoomInfo {
                id: played.info.id,
                title: info.title,
                anchor: info.anchor.or(played.info.anchor),
                area: info.area.or(played.info.area),
                area_name: info.area_name.or(played.info.area_name),
                popularity: info.popularity.or(played.info.popularity),
                cover: info.cover.or(played.info.cover),
            };
        } else if played.info.title.is_empty() {
            played.info.title = format!("直播间 {}", played.info.id);
        }
        Ok(played)
    }

    fn live_room_play(
        &self,
        room: NonZeroU64,
        quality: Option<u32>,
        audio_only: bool,
        cookie: Option<&HeaderValue>,
    ) -> Result<LiveRoom, RequestError> {
        let qn = quality.unwrap_or(LiveQuality::Dolby.code());
        let referer = format!("https://live.bilibili.com/{room}");
        let mut play_path = format!(
            "/xlive/web-room/v2/index/getRoomPlayInfo?room_id={room}&protocol=0,1&format=0,1,2&codec=0,1&qn={qn}&platform=web&ptype=8&dolby=5&panorama=1&web_location=444.8"
        );
        if audio_only {
            play_path.push_str("&only_audio=1");
        }
        let (pdata, _) = self.bili_json_opts(
            "live",
            "GET",
            &play_path,
            cookie,
            None,
            true,
            false,
            Some(&referer),
        )?;
        if flag_enabled(pdata.get("encrypted")) && !flag_enabled(pdata.get("pwd_verified")) {
            return Err(RequestError::Unavailable(String::from("此直播间需要密码。")));
        }
        if flag_enabled(pdata.get("is_hidden")) || flag_enabled(pdata.get("is_locked")) {
            return Err(RequestError::Unavailable(String::from(
                "此直播间暂时不可访问。",
            )));
        }
        let real_room_id = pdata
            .get("room_id")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .unwrap_or(room);
        let anchor = pdata
            .get("uid")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new);
        let area = live_area_from_ids(
            pdata.get("parent_area_id").and_then(parse_u64_field),
            pdata.get("area_id").and_then(parse_u64_field),
        );
        let is_live = pdata.get("live_status").and_then(parse_u64_field) == Some(1);
        let stream = if is_live {
            Some(parse_live_stream_from_playinfo(
                &self.media_base,
                real_room_id,
                quality,
                &pdata,
            )?)
        } else {
            None
        };
        Ok(LiveRoom {
            info: LiveRoomInfo {
                id: real_room_id,
                title: String::new(),
                anchor,
                area,
                area_name: None,
                popularity: None,
                cover: None,
            },
            stream,
        })
    }

    fn live_room_info(
        &self,
        room: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<LiveRoomInfo, RequestError> {
        let info_path = format!("/room/v1/Room/get_info?room_id={room}");
        let referer = format!("https://live.bilibili.com/{room}");
        let (info_data, _) = self.bili_json_opts(
            "live",
            "GET",
            &info_path,
            cookie,
            None,
            false,
            false,
            Some(&referer),
        )?;
        let real_room_id = info_data
            .get("room_id")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .unwrap_or(room);
        let title = info_data
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("直播间 {real_room_id}"), str::to_owned);
        Ok(LiveRoomInfo {
            id: real_room_id,
            title,
            anchor: info_data
                .get("uid")
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new),
            area: live_area_from_ids(
                info_data.get("parent_area_id").and_then(parse_u64_field),
                info_data.get("area_id").and_then(parse_u64_field),
            ),
            area_name: info_data
                .get("area_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            popularity: info_data.get("online").and_then(parse_u64_field),
            cover: info_data
                .get("user_cover")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
        })
    }
}

impl Comments for LiveRemote {
    fn comment_content(
        &self,
        source: CommentSource,
        cookie: Option<&HeaderValue>,
    ) -> Result<CommentContent, RequestError> {
        match source {
            CommentSource::Episode(ep_id) => {
                let season = self.season(SeasonLink::Episode(ep_id), cookie)?;
                let episodes: Vec<(NonZeroU64, String)> = season
                    .sections
                    .iter()
                    .flat_map(|s| s.episodes.iter())
                    .filter_map(|e| Some((e.aid?, e.title.clone())))
                    .collect();
                let oid = season
                    .sections
                    .iter()
                    .flat_map(|s| s.episodes.iter())
                    .find(|e| e.id == ep_id)
                    .and_then(|e| e.aid)
                    .or_else(|| episodes.first().map(|(aid, _)| *aid))
                    .ok_or_else(|| RequestError::Unavailable(String::from("无法获取剧集评论区。")))?;
                Ok(CommentContent {
                    subject: Subject {
                        kind: SubjectKind::Video,
                        oid,
                    },
                    title: season.title,
                    owner: None,
                    description: season.description,
                    episodes,
                    emotes: BTreeMap::new(),
                })
            }
            CommentSource::Season(sid) => {
                let season = self.season(SeasonLink::Season(sid), cookie)?;
                let episodes: Vec<(NonZeroU64, String)> = season
                    .sections
                    .iter()
                    .flat_map(|s| s.episodes.iter())
                    .filter_map(|e| Some((e.aid?, e.title.clone())))
                    .collect();
                let oid = episodes
                    .first()
                    .map(|(aid, _)| *aid)
                    .ok_or_else(|| RequestError::Unavailable(String::from("无法获取剧集评论区。")))?;
                Ok(CommentContent {
                    subject: Subject {
                        kind: SubjectKind::Video,
                        oid,
                    },
                    title: season.title,
                    owner: None,
                    description: season.description,
                    episodes,
                    emotes: BTreeMap::new(),
                })
            }
            CommentSource::Media(mid) => {
                let season = self.season(SeasonLink::Media(mid), cookie)?;
                let episodes: Vec<(NonZeroU64, String)> = season
                    .sections
                    .iter()
                    .flat_map(|s| s.episodes.iter())
                    .filter_map(|e| Some((e.aid?, e.title.clone())))
                    .collect();
                let oid = episodes
                    .first()
                    .map(|(aid, _)| *aid)
                    .ok_or_else(|| RequestError::Unavailable(String::from("无法获取剧集评论区。")))?;
                Ok(CommentContent {
                    subject: Subject {
                        kind: SubjectKind::Video,
                        oid,
                    },
                    title: season.title,
                    owner: None,
                    description: season.description,
                    episodes,
                    emotes: BTreeMap::new(),
                })
            }
            CommentSource::Article(id) => {
                let article = self.article(ArticleSource::Read(id), cookie)?;
                article
                    .comment_content()
                    .ok_or_else(|| RequestError::Unavailable(String::from("该内容未开放评论区。")))
            }
            CommentSource::Dynamic(id) => {
                let post = self.dynamic_detail(DetailTarget::Dynamic(DynamicId(id)), cookie)?;
                let subject = post.comment_subject.unwrap_or(Subject {
                    kind: SubjectKind::Other(17),
                    oid: id,
                });
                Ok(CommentContent {
                    subject,
                    title: if post.title.is_empty() {
                        String::from("动态评论")
                    } else {
                        post.title
                    },
                    owner: post.author.map(|a| a.id),
                    description: String::new(),
                    episodes: Vec::new(),
                    emotes: BTreeMap::new(),
                })
            }
        }
    }

    fn comments(
        &self,
        subject: Subject,
        sort: CommentSort,
        offset: Option<&str>,
        cookie: Option<&HeaderValue>,
    ) -> Result<CommentPage, RequestError> {
        let type_code = match subject.kind {
            SubjectKind::Video => 1,
            SubjectKind::Album => 11,
            SubjectKind::Article => 12,
            SubjectKind::Other(code) => code,
        };
        let mode = match sort {
            CommentSort::Hot => 3,
            CommentSort::New => 2,
        };
        let pagination_str = json!({ "offset": offset.unwrap_or("") }).to_string();
        let query = encode_form_pairs([
            ("type", type_code.to_string().as_str()),
            ("oid", subject.oid.to_string().as_str()),
            ("mode", mode.to_string().as_str()),
            ("plat", "1"),
            ("seek_rpid", "0"),
            ("pagination_str", pagination_str.as_str()),
            ("web_location", "1315875"),
        ]);
        let path = format!("/x/v2/reply/wbi/main?{query}");
        let (root, _) = self.bili_json_raw_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        let code = root.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            let msg = root
                .get("message")
                .or_else(|| root.get("msg"))
                .and_then(Value::as_str)
                .unwrap_or("评论请求失败");
            return Err(match code {
                12006 | 12089 => RequestError::Unavailable(String::from("该评论已不可用")),
                12061 => RequestError::Unavailable(String::from("UP主已关闭评论区")),
                _ => map_bili_code_error(code, msg),
            });
        }
        let data = root.get("data").unwrap_or(&Value::Null);
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        let mut push_row = |row: &Value, pin: Option<CommentPin>| {
            if let Some(mut comment) = self.parse_comment_item(row)
                && seen.insert(comment.id)
            {
                comment.pin = comment.pin.or(pin);
                items.push(comment);
            }
        };
        if let Some(top) = data.get("top") {
            if let Some(upper) = top.get("upper") {
                push_row(upper, Some(CommentPin::Owner));
            }
            if let Some(admin) = top.get("admin") {
                push_row(admin, Some(CommentPin::Platform));
            }
            if let Some(vote) = top.get("vote") {
                push_row(vote, Some(CommentPin::Platform));
            }
        }
        if let Some(upper_top) = data.get("upper").and_then(|u| u.get("top")) {
            push_row(upper_top, Some(CommentPin::Owner));
        }
        if let Some(top_replies) = data.get("top_replies").and_then(Value::as_array) {
            for r in top_replies {
                push_row(r, Some(CommentPin::Platform));
            }
        }
        if let Some(replies) = data.get("replies").and_then(Value::as_array) {
            for r in replies {
                push_row(r, None);
            }
        }
        let cursor = data.get("cursor");
        let total = cursor
            .and_then(|c| c.get("all_count"))
            .and_then(parse_u64_field)
            .or_else(|| {
                data.get("page")
                    .and_then(|p| p.get("acount").or_else(|| p.get("count")))
                    .and_then(parse_u64_field)
            });
        let is_end = cursor
            .and_then(|c| c.get("is_end"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let next = (!is_end)
            .then(|| {
                cursor
                    .and_then(|c| c.get("pagination_reply"))
                    .and_then(|p| p.get("next_offset"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && Some(*s) != offset)
                    .map(str::to_owned)
            })
            .flatten();
        Ok(CommentPage { items, next, total })
    }

    fn comment_at(
        &self,
        subject: Subject,
        id: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<Comment, RequestError> {
        let type_code = match subject.kind {
            SubjectKind::Video => 1,
            SubjectKind::Album => 11,
            SubjectKind::Article => 12,
            SubjectKind::Other(code) => code,
        };
        let path = format!(
            "/x/v2/reply/detail?type={type_code}&oid={}&root={id}&rpid={id}",
            subject.oid
        );
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        data.get("root")
            .and_then(|r| self.parse_comment_item(r))
            .ok_or_else(|| RequestError::Unavailable(String::from("未找到目标评论。")))
    }

    fn replies(
        &self,
        subject: Subject,
        root: NonZeroU64,
        page: NonZeroU32,
        cookie: Option<&HeaderValue>,
    ) -> Result<Replies, RequestError> {
        let type_code = match subject.kind {
            SubjectKind::Video => 1,
            SubjectKind::Album => 11,
            SubjectKind::Article => 12,
            SubjectKind::Other(code) => code,
        };
        let path = format!(
            "/x/v2/reply/reply?type={type_code}&oid={}&root={root}&pn={page}&ps=20",
            subject.oid
        );
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        let mut root_comment = data
            .get("root")
            .and_then(|r| self.parse_comment_item(r))
            .ok_or_else(|| RequestError::InvalidResponse(String::from("缺少根评论数据。")))?;
        let raw_entries = data.get("replies").and_then(Value::as_array);
        let items: Vec<Comment> = raw_entries
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| self.parse_comment_item(v))
                    .collect()
            })
            .unwrap_or_default();
        let pagination = data.get("page");
        let current = pagination
            .and_then(|p| p.get("num"))
            .and_then(parse_u64_field)
            .unwrap_or(u64::from(page.get()));
        let size = pagination
            .and_then(|p| p.get("size"))
            .and_then(parse_u64_field)
            .unwrap_or(20);
        let count = pagination
            .and_then(|p| p.get("count"))
            .and_then(parse_u64_field)
            .unwrap_or(root_comment.reply_count);
        root_comment.reply_count = count;
        let has_more = raw_entries.is_some_and(|arr| !arr.is_empty())
            && size > 0
            && current.saturating_mul(size) < count;
        let next = has_more.then(|| page.checked_add(1)).flatten();
        Ok(Replies {
            root: root_comment,
            items,
            next,
        })
    }

    fn comment_emote_packages(
        &self,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<EmotePackage>, RequestError> {
        let signed_in = cookie
            .and_then(|c| c.to_str().ok())
            .is_some_and(|s| s.split(';').any(|f| f.trim_start().starts_with("SESSDATA=")));
        let data = if signed_in {
            let (panel, _) = self.bili_json_opts(
                "api",
                "GET",
                "/x/emote/user/panel/web?business=reply&web_location=333.1245",
                cookie,
                None,
                false,
                false,
                Some("https://www.bilibili.com/"),
            )?;
            if panel.get("packages").is_some_and(Value::is_array) {
                panel
            } else {
                self.bili_json_opts(
                    "api",
                    "GET",
                    "/x/emote/package?business=reply&ids=1,53,2,4",
                    cookie,
                    None,
                    false,
                    false,
                    Some("https://www.bilibili.com/"),
                )?
                .0
            }
        } else {
            self.bili_json_opts(
                "api",
                "GET",
                "/x/emote/package?business=reply&ids=1,53,2,4",
                cookie,
                None,
                false,
                false,
                Some("https://www.bilibili.com/"),
            )?
            .0
        };
        Ok(data
            .get("packages")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|pkg| {
                        let name = pkg.get("text")?.as_str()?.to_owned();
                        let cover = pkg
                            .get("url")
                            .and_then(Value::as_str)
                            .and_then(|u| proxy_image_url(&self.media_base, u));
                        let items = pkg
                            .get("emote")
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|e| {
                                        let token = e.get("text")?.as_str()?.to_owned();
                                        let url = e
                                            .get("url")
                                            .and_then(Value::as_str)
                                            .and_then(|u| proxy_image_url(&self.media_base, u))?;
                                        let size = if e
                                            .get("meta")
                                            .and_then(|m| m.get("size"))
                                            .and_then(Value::as_u64)
                                            == Some(2)
                                        {
                                            EmoteSize::Large
                                        } else {
                                            EmoteSize::Small
                                        };
                                        Some(EmoteChoice::Image(Emote {
                                            token: token.clone(),
                                            url,
                                            label: token,
                                            size,
                                        }))
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        (!items.is_empty()).then_some(EmotePackage { name, cover, items })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn post_comment(
        &self,
        subject: Subject,
        draft: NewComment,
        account: &CommentAccount,
    ) -> Result<Option<Comment>, RequestError> {
        if account.csrf.is_empty() {
            return Err(RequestError::SignIn(String::from(
                "当前登录缺少 CSRF 凭据，请重新登录。",
            )));
        }
        let type_code = match subject.kind {
            SubjectKind::Video => 1,
            SubjectKind::Album => 11,
            SubjectKind::Article => 12,
            SubjectKind::Other(code) => code,
        };
        let mut fields = vec![
            ("type", type_code.to_string()),
            ("oid", subject.oid.to_string()),
            ("message", draft.message),
            ("plat", String::from("1")),
            ("csrf", account.csrf.clone()),
        ];
        if let Some((r, p)) = draft.reply_to {
            fields.push(("root", r.to_string()));
            fields.push(("parent", p.to_string()));
        }
        if !draft.pictures.is_empty() {
            let pics: Vec<_> = draft
                .pictures
                .into_iter()
                .map(|p| {
                    json!({
                        "img_src": p.url,
                        "img_width": p.width,
                        "img_height": p.height,
                    })
                })
                .collect();
            fields.push(("pictures", Value::Array(pics).to_string()));
        }
        if !draft.mentions.is_empty() {
            fields.push(("at_name_to_mid", json!(draft.mentions).to_string()));
        }
        let body = encode_form_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())));
        let (data, _) = self.bili_json_opts(
            "api",
            "POST",
            "/x/v2/reply/add",
            Some(&account.cookie),
            Some(&body),
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        Ok(data.get("reply").and_then(|r| self.parse_comment_item(r)))
    }

    fn upload_comment_picture(
        &self,
        _path: &Path,
        _account: &CommentAccount,
    ) -> Result<Picture, RequestError> {
        Err(unsupported("本地文件路径上传评论图片"))
    }

    fn upload_comment_picture_bytes(
        &self,
        _filename: &str,
        _bytes: &[u8],
        _account: &CommentAccount,
    ) -> Result<Picture, RequestError> {
        Err(unsupported("浏览器端上传评论图片"))
    }

    fn comment_action(
        &self,
        subject: Subject,
        id: NonZeroU64,
        action: CommentAction,
        account: &CommentAccount,
    ) -> Result<(), RequestError> {
        if account.csrf.is_empty() {
            return Err(RequestError::SignIn(String::from(
                "当前登录缺少 CSRF 凭据，请重新登录。",
            )));
        }
        let type_code = match subject.kind {
            SubjectKind::Video => 1,
            SubjectKind::Album => 11,
            SubjectKind::Article => 12,
            SubjectKind::Other(code) => code,
        };
        let mut fields = vec![
            ("type", type_code.to_string()),
            ("oid", subject.oid.to_string()),
            ("rpid", id.to_string()),
            ("csrf", account.csrf.clone()),
        ];
        let endpoint = match action {
            CommentAction::Vote { previous, next } if previous == next => return Ok(()),
            CommentAction::Vote { previous, next } => {
                let target = if next == CommentVote::None {
                    previous
                } else {
                    next
                };
                fields.push(("action", u8::from(next != CommentVote::None).to_string()));
                match target {
                    CommentVote::Like => "/x/v2/reply/action",
                    CommentVote::Dislike => "/x/v2/reply/hate",
                    CommentVote::None => return Ok(()),
                }
            }
            CommentAction::Delete => "/x/v2/reply/del",
            CommentAction::Pin(pinned) => {
                fields.push(("action", u8::from(pinned).to_string()));
                "/x/v2/reply/top"
            }
            CommentAction::Report { reason, detail } => {
                fields.extend([
                    ("reason", reason.to_string()),
                    ("content", detail),
                    ("add_blacklist", String::from("false")),
                    ("scene", String::from("main")),
                    ("platform", String::from("web")),
                    ("gaia_source", String::from("main_web")),
                ]);
                "/x/v2/reply/report"
            }
        };
        let body = encode_form_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())));
        self.bili_json_opts(
            "api",
            "POST",
            endpoint,
            Some(&account.cookie),
            Some(&body),
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .map(|_| ())
    }
}

struct ProtoCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

enum ProtoField<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Skipped,
}

impl<'a> ProtoCursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_varint(&mut self) -> Result<u64, ()> {
        let mut out = 0_u64;
        let mut shift = 0_u32;
        while self.pos < self.buf.len() {
            let b = self.buf[self.pos];
            self.pos += 1;
            if shift >= 64 {
                return Err(());
            }
            out |= u64::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
        Err(())
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], ()> {
        let end = self.pos.checked_add(len).ok_or(())?;
        if end > self.buf.len() {
            return Err(());
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn next_field(&mut self) -> Result<Option<(u32, ProtoField<'a>)>, ()> {
        if self.pos >= self.buf.len() {
            return Ok(None);
        }
        let tag = self.read_varint()?;
        let field_num = u32::try_from(tag >> 3).map_err(|_| ())?;
        if field_num == 0 {
            return Err(());
        }
        let wire_type = tag & 0x07;
        let value = match wire_type {
            0 => ProtoField::Varint(self.read_varint()?),
            1 => {
                let _ = self.read_bytes(8)?;
                ProtoField::Skipped
            }
            2 => {
                let len = usize::try_from(self.read_varint()?).map_err(|_| ())?;
                ProtoField::Bytes(self.read_bytes(len)?)
            }
            5 => {
                let _ = self.read_bytes(4)?;
                ProtoField::Skipped
            }
            _ => return Err(()),
        };
        Ok(Some((field_num, value)))
    }
}

fn danmaku_picture_url(resource: &str) -> Option<Url> {
    let trimmed = resource.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if trimmed.starts_with("//") || trimmed.contains("://") {
        normalize_https_url(trimmed)?
    } else {
        normalize_https_url(&format!("https://{trimmed}"))?
    };
    (normalized.scheme() == "https"
        && normalized.port().is_none()
        && app_core::bili_image_host(&normalized))
    .then_some(normalized)
}

fn parse_danmaku_animation_picture(raw: &str) -> Option<Arc<DanmakuPicture>> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let id = parsed.get("id")?.as_u64()?;
    let resource = parsed.get("resource")?.as_str()?;
    let url = danmaku_picture_url(resource)?;
    Some(Arc::new(match id {
        20004 => DanmakuPicture::Replace(url),
        20005 => DanmakuPicture::Prefix(url),
        20006 => DanmakuPicture::Suffix(url),
        _ => return None,
    }))
}

fn decode_dm_elem_pb(bytes: &[u8], order: usize) -> Result<Option<Danmaku>, ()> {
    const MAX_RGB: u32 = 0xff_ffff;
    const VIP_COLOR: i32 = 60001;

    let mut cur = ProtoCursor::new(bytes);
    let mut id_num = 0_i64;
    let mut progress = 0_i32;
    let mut mode_raw = 0_i32;
    let mut font_size = 0_i32;
    let mut color: Option<u32> = None;
    let mut user_hash = String::new();
    let mut text = String::new();
    let mut weight = 0_i32;
    let mut id_str = String::new();
    let mut likes = 0_i64;
    let mut animation = String::new();
    let mut colorful = 0_i32;

    while let Some((field, val)) = cur.next_field()? {
        match (field, val) {
            (1, ProtoField::Varint(v)) => id_num = v as i64,
            (2, ProtoField::Varint(v)) => progress = v as i32,
            (3, ProtoField::Varint(v)) => mode_raw = v as i32,
            (4, ProtoField::Varint(v)) => font_size = v as i32,
            (5, ProtoField::Varint(v)) => color = u32::try_from(v).ok(),
            (6, ProtoField::Bytes(b)) => user_hash = std::str::from_utf8(b).map_err(|_| ())?.to_owned(),
            (7, ProtoField::Bytes(b)) => text = std::str::from_utf8(b).map_err(|_| ())?.to_owned(),
            (9, ProtoField::Varint(v)) => weight = v as i32,
            (12, ProtoField::Bytes(b)) => id_str = std::str::from_utf8(b).map_err(|_| ())?.to_owned(),
            (15, ProtoField::Varint(v)) => likes = v as i64,
            (22, ProtoField::Bytes(b)) => animation = std::str::from_utf8(b).map_err(|_| ())?.to_owned(),
            (24, ProtoField::Varint(v)) => colorful = v as i32,
            _ => {}
        }
    }

    let id = u64::try_from(id_num)
        .ok()
        .and_then(NonZeroU64::new)
        .or_else(|| id_str.parse().ok());
    let Some(id) = id else {
        return Ok(None);
    };
    let Ok(progress_ms) = u64::try_from(progress) else {
        return Ok(None);
    };
    let color = color.unwrap_or(MAX_RGB);
    if color > MAX_RGB {
        return Ok(None);
    }
    let mode = match mode_raw {
        1..=3 => DanmakuMode::Scroll,
        4 => DanmakuMode::Bottom,
        5 => DanmakuMode::Top,
        6 => DanmakuMode::Reverse,
        7 => DanmakuMode::Advanced,
        other => DanmakuMode::Other(other),
    };
    let picture = match mode {
        DanmakuMode::Scroll | DanmakuMode::Bottom | DanmakuMode::Top | DanmakuMode::Reverse
            if !animation.is_empty() =>
        {
            parse_danmaku_animation_picture(&animation)
        }
        _ => None,
    };
    if text.trim().is_empty() && !matches!(picture.as_deref(), Some(DanmakuPicture::Replace(_))) {
        return Ok(None);
    }
    let position = Duration::from_millis(progress_ms);
    let advanced = (mode == DanmakuMode::Advanced)
        .then(|| {
            parse_advanced_danmaku(
                &text,
                DanmakuLayer {
                    segment: danmaku_segment_index(position),
                    order,
                },
            )
            .map(Arc::new)
        })
        .flatten();
    Ok(Some(Danmaku {
        id,
        position,
        mode,
        font_size: u32::try_from(font_size).ok().and_then(NonZeroU32::new),
        color,
        colorful: colorful == VIP_COLOR,
        likes: u64::try_from(likes).unwrap_or_default(),
        user_hash: u32::from_str_radix(user_hash.trim(), 16)
            .ok()
            .map(UserHash::new),
        text,
        picture,
        advanced,
        weight,
    }))
}

fn decode_dm_seg_mobile_reply_pb(bytes: &[u8]) -> Result<DanmakuSegment, ()> {
    let mut cur = ProtoCursor::new(bytes);
    let mut comments = Vec::new();
    let mut state = 0_i32;
    let mut order = 0_usize;
    while let Some((field, val)) = cur.next_field()? {
        match (field, val) {
            (1, ProtoField::Bytes(elem_bytes)) => {
                if let Some(dm) = decode_dm_elem_pb(elem_bytes, order)? {
                    comments.push(dm);
                }
                order += 1;
            }
            (2, ProtoField::Varint(v)) => state = v as i32,
            _ => {}
        }
    }
    comments.sort_by_key(|c| c.position);
    Ok(DanmakuSegment {
        closed: state == 1,
        comments,
    })
}

fn decode_dm_expression_pb(bytes: &[u8]) -> Result<Option<DanmakuExpression>, ()> {
    let mut cur = ProtoCursor::new(bytes);
    let mut keywords = Vec::new();
    let mut raw_url = String::new();
    let mut periods = Vec::new();
    while let Some((field, val)) = cur.next_field()? {
        match (field, val) {
            (1, ProtoField::Bytes(b)) => {
                let kw = std::str::from_utf8(b).map_err(|_| ())?;
                if !kw.trim().is_empty() {
                    keywords.push(kw.to_owned());
                }
            }
            (2, ProtoField::Bytes(b)) => {
                raw_url = std::str::from_utf8(b).map_err(|_| ())?.to_owned();
            }
            (3, ProtoField::Bytes(pb)) => {
                let mut pcur = ProtoCursor::new(pb);
                let mut start = 0_i64;
                let mut end = 0_i64;
                while let Some((pf, pv)) = pcur.next_field()? {
                    match (pf, pv) {
                        (1, ProtoField::Varint(v)) => start = v as i64,
                        (2, ProtoField::Varint(v)) => end = v as i64,
                        _ => {}
                    }
                }
                if end == -1 {
                    periods.push(Duration::ZERO..=Duration::MAX);
                } else if let (Ok(s), Ok(e)) = (u64::try_from(start), u64::try_from(end)) {
                    let s = Duration::from_millis(s);
                    let e = Duration::from_millis(e);
                    if s <= e {
                        periods.push(s..=e);
                    }
                }
            }
            _ => {}
        }
    }
    let Some(url) = danmaku_picture_url(&raw_url) else {
        return Ok(None);
    };
    Ok((!keywords.is_empty() && !periods.is_empty()).then_some(DanmakuExpression {
        keywords,
        url,
        periods,
    }))
}

fn decode_dm_web_view_reply_pb(bytes: &[u8]) -> Result<DanmakuIndex, ()> {
    let mut cur = ProtoCursor::new(bytes);
    let mut state = 0_i32;
    let mut segments = 0_u64;
    let mut expressions = Vec::new();
    while let Some((field, val)) = cur.next_field()? {
        match (field, val) {
            (1, ProtoField::Varint(v)) => state = v as i32,
            (4, ProtoField::Bytes(cfg)) => {
                let mut ccur = ProtoCursor::new(cfg);
                while let Some((cf, cv)) = ccur.next_field()? {
                    if let (2, ProtoField::Varint(v)) = (cf, cv) {
                        segments = u64::try_from(v as i64).unwrap_or(0);
                    }
                }
            }
            (12, ProtoField::Bytes(group)) => {
                let mut gcur = ProtoCursor::new(group);
                while let Some((gf, gv)) = gcur.next_field()? {
                    if let (1, ProtoField::Bytes(eb)) = (gf, gv)
                        && let Some(expr) = decode_dm_expression_pb(eb)?
                    {
                        expressions.push(expr);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(DanmakuIndex {
        segments,
        closed: state == 1,
        expressions,
    })
}

impl DanmakuService for LiveRemote {
    fn change_block_rule(
        &self,
        session: &Session,
        buvid: Option<&Buvid>,
        change: &RuleChange,
    ) -> Result<(), RequestError> {
        let csrf = session
            .csrf()
            .ok_or_else(|| RequestError::SignIn(String::from("缺少 CSRF 凭据。")))?;
        let cookie = session.cookie_header(buvid);
        let (path, body) = match change {
            RuleChange::Remove(id) => (
                "/x/dm/filter/user/del",
                encode_form_pairs([("ids", id.to_string().as_str()), ("csrf", csrf)]),
            ),
            RuleChange::AddKeyword(text) => (
                "/x/dm/filter/user/add",
                encode_form_pairs([("type", "0"), ("filter", text.as_str()), ("csrf", csrf)]),
            ),
            RuleChange::AddRegex(text) => (
                "/x/dm/filter/user/add",
                encode_form_pairs([("type", "1"), ("filter", text.as_str()), ("csrf", csrf)]),
            ),
        };
        self.bili_json_opts(
            "api",
            "POST",
            path,
            Some(&cookie),
            Some(&body),
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .map(|_| ())
    }

    fn block_rules(
        &self,
        session: &Session,
        buvid: Option<&Buvid>,
    ) -> Result<BlockRules, RequestError> {
        let cookie = session.cookie_header(buvid);
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            "/x/dm/filter/user",
            Some(&cookie),
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        let rules = data
            .get("rule")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        let id = r.get("id").and_then(parse_u64_field).and_then(NonZeroU64::new);
                        let kind = r.get("type").and_then(Value::as_u64).unwrap_or(0);
                        let filter = r.get("filter")?.as_str()?.to_owned();
                        let value = match kind {
                            0 => BlockRule::Keyword(filter),
                            1 => BlockRule::Regex(filter),
                            2 => BlockRule::User(
                                u32::from_str_radix(filter.trim(), 16)
                                    .ok()
                                    .map(UserHash::new)?,
                            ),
                            _ => return None,
                        };
                        Some(AccountRule { id, value })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let valid_for = data
            .get("valid")
            .and_then(parse_u64_field)
            .filter(|&v| v > 0)
            .unwrap_or(300);
        Ok(BlockRules {
            owner: session.account().mid,
            rules,
            synced_at: media_core::time::system_now(),
            valid_for: Duration::from_secs(valid_for),
        })
    }

    fn danmaku_index(
        &self,
        bvid: &Bvid,
        aid: NonZeroU64,
        cid: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<DanmakuIndex, RequestError> {
        let path = format!("/x/v2/dm/web/view?type=1&oid={cid}&pid={aid}");
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        if let Ok(reply) = self.bili_proxy_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            true,
            Some(&referer),
        ) && reply.status == 200
            && let Ok(bytes) = BASE64.decode(reply.body.trim())
            && !bytes.is_empty()
            && !bytes.starts_with(b"{")
            && let Ok(mut idx) = decode_dm_web_view_reply_pb(&bytes)
        {
            if idx.segments == 0 && !idx.closed {
                idx.segments = 1;
            }
            return Ok(idx);
        }
        Ok(DanmakuIndex {
            segments: 1,
            closed: false,
            expressions: Vec::new(),
        })
    }

    fn danmaku_segment(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        index: u64,
        cookie: Option<&HeaderValue>,
    ) -> Result<Option<DanmakuSegment>, RequestError> {
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let seg_path = format!("/x/v2/dm/web/seg.so?type=1&oid={cid}&segment_index={index}");
        let seg_result = self.bili_proxy_opts(
            "api",
            "GET",
            &seg_path,
            cookie,
            None,
            false,
            false,
            true,
            Some(&referer),
        );
        match seg_result {
            Ok(reply) if reply.status == 304 => return Ok(None),
            Ok(reply) if (200..300).contains(&reply.status) => {
                if let Ok(bytes) = BASE64.decode(reply.body.trim()) {
                    if bytes.starts_with(b"{") {
                        if index > 1
                            && let Ok(root) = serde_json::from_slice::<Value>(&bytes)
                            && let Some(code) = root.get("code").and_then(Value::as_i64)
                            && code != 0
                        {
                            let msg = root
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("弹幕分段加载失败");
                            return Err(map_bili_code_error(code, msg));
                        }
                    } else if let Ok(segment) = decode_dm_seg_mobile_reply_pb(&bytes) {
                        return Ok(Some(segment));
                    }
                }
            }
            _ => {}
        }

        if index > 1 {
            return Ok(None);
        }
        let fallback_path = format!("/x/v1/dm/list.so?oid={cid}&format=json");
        let reply = self.bili_proxy_opts(
            "api",
            "GET",
            &fallback_path,
            cookie,
            None,
            false,
            false,
            false,
            Some(&referer),
        )?;
        let comments = parse_danmaku_rows(&reply.body);
        Ok(Some(DanmakuSegment {
            closed: false,
            comments,
        }))
    }

    fn send_danmaku(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        draft: &DanmakuDraft,
        session: &Session,
        buvid: Option<&Buvid>,
    ) -> Result<SentDanmaku, RequestError> {
        if draft.text.trim().is_empty() {
            return Err(RequestError::Unavailable(String::from("请输入弹幕内容。")));
        }
        let csrf = session
            .csrf()
            .ok_or_else(|| RequestError::SignIn(String::from("缺少 CSRF 凭据。")))?;
        let progress = i32::try_from(draft.position.as_millis())
            .map_err(|_| RequestError::Unavailable(String::from("弹幕发送时间超出范围。")))?;
        let mode = match draft.mode {
            SendMode::Scroll => "1",
            SendMode::Bottom => "4",
            SendMode::Top => "5",
        };
        let fontsize = match draft.size {
            SendSize::Small => "18",
            SendSize::Standard => "25",
        };
        let color = match draft.color {
            SendColor::Rgb(c) if c <= 0xff_ffff => c,
            SendColor::Rgb(_) => {
                return Err(RequestError::Unavailable(String::from("弹幕颜色无效。")));
            }
            SendColor::Vip => 0xff_ffff,
        };
        let rnd = media_core::time::system_now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_micros())
            .unwrap_or(0);
        let mut fields = vec![
            ("type", String::from("1")),
            ("oid", cid.to_string()),
            ("bvid", bvid.as_str().to_owned()),
            ("progress", progress.to_string()),
            ("msg", draft.text.clone()),
            ("mode", mode.to_owned()),
            ("fontsize", fontsize.to_owned()),
            ("color", color.to_string()),
            ("rnd", rnd.to_string()),
            ("csrf", csrf.to_owned()),
        ];
        if draft.color == SendColor::Vip {
            fields.push(("colorful", String::from("60001")));
        }
        let body = encode_form_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())));
        let cookie = session.cookie_header(buvid);
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let (data, _) = self.bili_json_opts(
            "api",
            "POST",
            "/x/v2/dm/post",
            Some(&cookie),
            Some(&body),
            false,
            false,
            Some(&referer),
        )?;
        let id = data
            .get("dmid")
            .or_else(|| data.get("dmid_str"))
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .ok_or_else(|| {
                RequestError::InvalidResponse(String::from("哔哩哔哩返回的数据不完整或格式有误。"))
            })?;
        let picture = match data.get("animation") {
            Some(Value::String(raw)) => parse_danmaku_animation_picture(raw),
            Some(val) if val.is_object() => parse_danmaku_animation_picture(&val.to_string()),
            _ => None,
        };
        Ok(SentDanmaku { id, picture })
    }

    fn danmaku_action(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        id: NonZeroU64,
        action: DanmakuAction,
        session: &Session,
        buvid: Option<&Buvid>,
    ) -> Result<ActionResult, RequestError> {
        let csrf = session
            .csrf()
            .ok_or_else(|| RequestError::SignIn(String::from("缺少 CSRF 凭据。")))?;
        let cookie = session.cookie_header(buvid);
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let mut fields = vec![("dmid", id.to_string()), ("csrf", csrf.to_owned())];
        let endpoint = match &action {
            DanmakuAction::Like(like) => {
                fields.extend([
                    ("op", String::from(if *like { "1" } else { "2" })),
                    ("oid", cid.to_string()),
                    ("platform", String::from("web_player")),
                ]);
                "/x/v2/dm/thumbup/add"
            }
            DanmakuAction::Report { reason, detail } => {
                if *reason == 11 && detail.trim().is_empty() {
                    return Err(RequestError::Unavailable(String::from("请填写举报详情。")));
                }
                fields.extend([
                    ("cid", cid.to_string()),
                    ("originCid", cid.to_string()),
                    ("reason", reason.to_string()),
                    ("block", String::from("false")),
                ]);
                if !detail.trim().is_empty() {
                    fields.push(("content", detail.clone()));
                }
                "/x/dm/report/add"
            }
            DanmakuAction::Recall => {
                fields.extend([("cid", cid.to_string()), ("type", String::from("1"))]);
                "/x/dm/recall"
            }
        };
        if !matches!(action, DanmakuAction::Recall) {
            fields.extend([
                ("polaris_app_id", String::from("100")),
                ("polaris_platform", String::from("5")),
                ("spmid", String::from("333.788.0.0")),
                ("from_spmid", String::from("333.788.0.0")),
                (
                    "statistics",
                    String::from(r#"{"appId":100,"platform":5,"abtest":"","version":""}"#),
                ),
            ]);
        }
        let body = encode_form_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())));
        let (root, _) = self.bili_json_raw_opts(
            "api",
            "POST",
            endpoint,
            Some(&cookie),
            Some(&body),
            false,
            false,
            Some(&referer),
        )?;
        let code = root.get("code").and_then(Value::as_i64).unwrap_or(-1);
        match (action, code) {
            (DanmakuAction::Like(true), 65006) | (DanmakuAction::Like(false), 65004) => {
                Ok(ActionResult::AlreadyApplied)
            }
            (_, 0) => Ok(ActionResult::Applied),
            (_, c) => {
                let msg = root
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("弹幕操作失败");
                Err(map_bili_code_error(c, msg))
            }
        }
    }

    fn danmaku_vip(&self, session: &Session, buvid: Option<&Buvid>) -> Result<bool, RequestError> {
        let cookie = session.cookie_header(buvid);
        let (nav, _) = self.bili_json_opts(
            "api",
            "GET",
            "/x/web-interface/nav",
            Some(&cookie),
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        if nav.get("isLogin").and_then(Value::as_bool) != Some(true) {
            return Err(RequestError::SignIn(String::from("请先登录 B 站账号。")));
        }
        Ok(nav.get("vipStatus").and_then(Value::as_u64) == Some(1))
    }

    fn danmaku_mask(
        &self,
        _bvid: &Bvid,
        _cid: NonZeroU64,
        _cookie: Option<&HeaderValue>,
    ) -> Result<Option<mask::Track>, RequestError> {
        Ok(None)
    }

    fn decode_danmaku_segment(&self, bytes: &[u8]) -> Result<DanmakuSegment, RequestError> {
        decode_dm_seg_mobile_reply_pb(bytes).map_err(|()| {
            RequestError::InvalidResponse(String::from("哔哩哔哩返回的弹幕格式无效。"))
        })
    }
}

fn video_action_context_fields() -> [(&'static str, &'static str); 7] {
    [
        ("from_spmid", ""),
        ("spmid", "333.788.0.0"),
        ("statistics", r#"{"appId":100,"platform":5}"#),
        ("eab_x", "2"),
        ("ramval", "0"),
        ("source", "web_normal"),
        ("ga", "1"),
    ]
}

impl VideoActions for LiveRemote {
    fn video_tags(
        &self,
        bvid: &Bvid,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<Tag>, RequestError> {
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let path = format!("/x/web-interface/view/detail/tag?bvid={bvid}");
        let (data, _) = self
            .bili_json_opts("api", "GET", &path, cookie, None, false, false, Some(&referer))
            .or_else(|_| {
                let fallback = format!("/x/tag/archive/tags?bvid={bvid}");
                self.bili_json_opts(
                    "api",
                    "GET",
                    &fallback,
                    cookie,
                    None,
                    false,
                    false,
                    Some(&referer),
                )
            })?;
        Ok(data
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| {
                        Some(Tag {
                            id: t
                                .get("tag_id")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?,
                            name: t
                                .get("tag_name")?
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())?
                                .to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn video_online_total(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<String, RequestError> {
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let path = format!("/x/player/online/total?bvid={bvid}&cid={cid}");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            Some(&referer),
        )?;
        Ok(data
            .get("total")
            .and_then(Value::as_str)
            .unwrap_or("0")
            .to_owned())
    }

    fn video_relation(
        &self,
        target: &VideoTarget,
        account: &VideoAccount<'_>,
    ) -> Result<Relation, RequestError> {
        let referer = format!("https://www.bilibili.com/video/{}/", target.bvid);
        let path = format!(
            "/x/web-interface/archive/relation?aid={}&bvid={}",
            target.aid, target.bvid
        );
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            Some(account.cookie),
            None,
            false,
            false,
            Some(&referer),
        )?;
        let dislike = flag_enabled(data.get("dislike"));
        let like = flag_enabled(data.get("like"));
        let coins = u8::try_from(data.get("coin").and_then(Value::as_u64).unwrap_or(0)).unwrap_or(0);
        let favorited = flag_enabled(data.get("favorite"));
        let season_favored = data
            .get("season_fav")
            .map(|v| v.as_bool() == Some(true) || v.as_u64() == Some(1));
        Ok(Relation {
            vote: if dislike {
                VideoVote::Dislike
            } else if like {
                VideoVote::Like
            } else {
                VideoVote::None
            },
            coins,
            favorited,
            season_favored,
        })
    }

    fn set_video_vote(
        &self,
        target: &VideoTarget,
        account: &VideoAccount<'_>,
        action: VoteAction,
    ) -> Result<(), RequestError> {
        let like_code = match action {
            VoteAction::Like => "1",
            VoteAction::Unlike => "2",
            VoteAction::Dislike | VoteAction::Undislike => {
                return Err(RequestError::Unavailable(String::from(
                    "点踩需要 App 登录凭据，浏览器端暂不支持。",
                )));
            }
        };
        let csrf = account.csrf()?;
        let aid = target.aid.to_string();
        let mut pairs: Vec<(&str, &str)> = vec![("aid", aid.as_str()), ("like", like_code)];
        pairs.extend(video_action_context_fields());
        pairs.push(("csrf", csrf));
        let body = encode_form_pairs(pairs);
        let referer = format!("https://www.bilibili.com/video/{}/", target.bvid);
        self.bili_json_opts(
            "api",
            "POST",
            "/x/web-interface/archive/like",
            Some(account.cookie),
            Some(&body),
            false,
            false,
            Some(&referer),
        )
        .map(|_| ())
    }

    fn coin_video(
        &self,
        target: &VideoTarget,
        account: &VideoAccount<'_>,
        amount: CoinAmount,
        also_like: bool,
    ) -> Result<Option<bool>, RequestError> {
        let csrf = account.csrf()?;
        let aid = target.aid.to_string();
        let multiply = amount.count().to_string();
        let select_like = if also_like { "1" } else { "0" };
        let mut pairs: Vec<(&str, &str)> = vec![
            ("aid", aid.as_str()),
            ("multiply", multiply.as_str()),
            ("select_like", select_like),
            ("cross_domain", "true"),
        ];
        pairs.extend(video_action_context_fields());
        pairs.push(("csrf", csrf));
        let body = encode_form_pairs(pairs);
        let referer = format!("https://www.bilibili.com/video/{}/", target.bvid);
        let (root, _) = self.bili_json_raw_opts(
            "api",
            "POST",
            "/x/web-interface/coin/add",
            Some(account.cookie),
            Some(&body),
            false,
            false,
            Some(&referer),
        )?;
        let code = root.get("code").and_then(Value::as_i64).unwrap_or(-1);
        match code {
            0 => Ok(root
                .get("data")
                .and_then(|d| d.get("like"))
                .and_then(Value::as_bool)),
            -104 => Err(RequestError::Unavailable(String::from("硬币余额不足。"))),
            34005 => Err(RequestError::Unavailable(String::from("已达此视频的投币上限。"))),
            _ => {
                let msg = root
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("投币失败");
                Err(map_bili_code_error(code, msg))
            }
        }
    }

    fn triple_video(
        &self,
        target: &VideoTarget,
        account: &VideoAccount<'_>,
    ) -> Result<TripleOutcome, RequestError> {
        let csrf = account.csrf()?;
        let aid = target.aid.to_string();
        let mut pairs: Vec<(&str, &str)> = vec![("aid", aid.as_str())];
        pairs.extend(video_action_context_fields());
        pairs.push(("csrf", csrf));
        let body = encode_form_pairs(pairs);
        let referer = format!("https://www.bilibili.com/video/{}/", target.bvid);
        let (root, _) = self.bili_json_raw_opts(
            "api",
            "POST",
            "/x/web-interface/archive/like/triple",
            Some(account.cookie),
            Some(&body),
            false,
            false,
            Some(&referer),
        )?;
        let code = root.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code == -104 {
            return Err(RequestError::Unavailable(String::from("硬币余额不足。")));
        }
        if code != 0 {
            let msg = root
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("一键三连失败");
            return Err(map_bili_code_error(code, msg));
        }
        let data = root.get("data").unwrap_or(&Value::Null);
        Ok(TripleOutcome {
            liked: data.get("like").and_then(Value::as_bool).unwrap_or(true),
            coined: data.get("coin").and_then(Value::as_bool).unwrap_or(false),
            favorited: data.get("fav").and_then(Value::as_bool).unwrap_or(false),
            coins_added: data
                .get("multiply")
                .and_then(Value::as_u64)
                .and_then(|v| u8::try_from(v).ok()),
        })
    }

    fn video_folders(
        &self,
        target: &VideoTarget,
        account: &VideoAccount<'_>,
    ) -> Result<Vec<Folder>, RequestError> {
        let referer = format!("https://www.bilibili.com/video/{}/", target.bvid);
        let path = format!(
            "/x/v3/fav/folder/created/list-all?type=2&rid={}&up_mid={}",
            target.aid, account.mid
        );
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            Some(account.cookie),
            None,
            false,
            false,
            Some(&referer),
        )?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|f| self.parse_folder(f)).collect())
            .unwrap_or_default())
    }

    fn set_video_folders(
        &self,
        target: &VideoTarget,
        account: &VideoAccount<'_>,
        add: &[NonZeroU64],
        remove: &[NonZeroU64],
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let add_ids = add
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let del_ids = remove
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let aid = target.aid.to_string();
        let body = encode_form_pairs([
            ("rid", aid.as_str()),
            ("type", "2"),
            ("add_media_ids", add_ids.as_str()),
            ("del_media_ids", del_ids.as_str()),
            ("csrf", csrf),
        ]);
        let referer = format!("https://www.bilibili.com/video/{}/", target.bvid);
        self.bili_json_opts(
            "api",
            "POST",
            "/x/v3/fav/resource/deal",
            Some(account.cookie),
            Some(&body),
            false,
            false,
            Some(&referer),
        )
        .map(|_| ())
    }
}

impl LiveDirectory for LiveRemote {
    fn live_hot(
        &self,
        page: NonZeroU32,
        session: Option<&Session>,
        buvid: Option<&Buvid>,
    ) -> Result<LiveRoomPage, RequestError> {
        let cookie = app_core::accounts::account_cookie(session, buvid);
        let path = format!(
            "/xlive/web-interface/v1/second/getUserRecommend?page={page}&page_size=24&platform=web"
        );
        let parse_cards = |data: &Value| -> Vec<LiveRoomCard> {
            data.get("list")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|r| {
                            Some(LiveRoomCard {
                                room: NonZeroU64::new(r.get("roomid")?.as_u64()?)?,
                                title: r.get("title")?.as_str()?.to_owned(),
                                streamer_id: r
                                    .get("uid")
                                    .and_then(Value::as_u64)
                                    .and_then(NonZeroU64::new),
                                streamer: r.get("uname").and_then(Value::as_str).map(str::to_owned),
                                area: r
                                    .get("area_name")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                                cover: r
                                    .get("cover")
                                    .or_else(|| r.get("system_cover"))
                                    .or_else(|| r.get("user_cover"))
                                    .and_then(Value::as_str)
                                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                                first_frame: None,
                                live: true,
                                online: r.get("online").and_then(Value::as_u64),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let (data, _) = match self.bili_json_opts(
            "live",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            true,
            false,
            Some("https://live.bilibili.com/"),
        ) {
            Ok(reply) => reply,
            Err(_) => {
                let fallback = format!(
                    "/room/v3/area/getRoomList?platform=web&parent_area_id=0&cate_id=0&area_id=0&sort_type=online&page={page}&page_size=24"
                );
                self.bili_json_opts(
                    "live",
                    "GET",
                    &fallback,
                    cookie.as_ref(),
                    None,
                    false,
                    false,
                    Some("https://live.bilibili.com/"),
                )?
            }
        };
        let rooms = parse_cards(&data);
        let has_more = data
            .get("has_more")
            .and_then(Value::as_u64)
            .map_or(rooms.len() >= 24, |flag| flag == 1);
        Ok(LiveRoomPage {
            rooms,
            has_next: has_more,
        })
    }

    fn live_following(
        &self,
        page: NonZeroU32,
        cookie: &HeaderValue,
    ) -> Result<LiveRoomPage, RequestError> {
        let path = format!("/xlive/web-ucenter/user/following?page={page}&page_size=24");
        let (data, _) = call_bili_json_opts(
            &self.api_base,
            "live",
            "GET",
            &path,
            Some(cookie),
            None,
            false,
            false,
            Some("https://live.bilibili.com/"),
        )?;
        let rooms: Vec<LiveRoomCard> = data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        Some(LiveRoomCard {
                            room: NonZeroU64::new(r.get("roomid")?.as_u64()?)?,
                            title: r.get("title")?.as_str()?.to_owned(),
                            streamer_id: r
                                .get("uid")
                                .and_then(Value::as_u64)
                                .and_then(NonZeroU64::new),
                            streamer: r.get("uname").and_then(Value::as_str).map(str::to_owned),
                            area: r
                                .get("area_name_v2")
                                .or_else(|| r.get("area_name"))
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            cover: r
                                .get("room_cover")
                                .or_else(|| r.get("face"))
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            first_frame: None,
                            live: r.get("live_status").and_then(Value::as_u64) == Some(1),
                            online: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let total = data.get("totalPage").and_then(Value::as_u64).unwrap_or(1);
        Ok(LiveRoomPage {
            rooms,
            has_next: u64::from(page.get()) < total,
        })
    }

    fn live_areas(&self, cookie: Option<&HeaderValue>) -> Result<Vec<LiveArea>, RequestError> {
        let (data, _) = call_bili_json_opts(
            &self.api_base,
            "live",
            "GET",
            "/room/v1/Area/getList",
            cookie,
            None,
            false,
            false,
            Some("https://live.bilibili.com/"),
        )?;
        Ok(data
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| {
                        let id = p
                            .get("id")
                            .and_then(parse_u64_field)
                            .and_then(|n| u32::try_from(n).ok())
                            .and_then(NonZeroU32::new)?;
                        let name = p.get("name")?.as_str()?.to_owned();
                        let children = p
                            .get("list")
                            .and_then(Value::as_array)
                            .map(|subs| {
                                subs.iter()
                                    .filter_map(|s| {
                                        let sid = s
                                            .get("id")
                                            .and_then(parse_u64_field)
                                            .and_then(|n| u32::try_from(n).ok())
                                            .and_then(NonZeroU32::new)?;
                                        Some(LiveSubarea {
                                            id: sid,
                                            name: s.get("name")?.as_str()?.to_owned(),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        Some(LiveArea { id, name, children })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn live_area_sorted(
        &self,
        parent: NonZeroU32,
        child: Option<NonZeroU32>,
        sort: LiveSort,
        page: NonZeroU32,
        cookie: Option<&HeaderValue>,
    ) -> Result<LiveRoomPage, RequestError> {
        let area_id = child.map_or(0, NonZeroU32::get);
        let sort_str = match sort {
            LiveSort::Popular => "online",
            LiveSort::Newest => "livetime",
        };
        let path = format!(
            "/xlive/web-interface/v1/second/getList?platform=web&parent_area_id={parent}&area_id={area_id}&sort_type={sort_str}&page={page}"
        );
        let (data, _) = call_bili_json(&self.api_base, "live", "GET", &path, cookie, None, true)?;
        let rooms = data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        Some(LiveRoomCard {
                            room: NonZeroU64::new(r.get("roomid")?.as_u64()?)?,
                            title: r.get("title")?.as_str()?.to_owned(),
                            streamer_id: r
                                .get("uid")
                                .and_then(Value::as_u64)
                                .and_then(NonZeroU64::new),
                            streamer: r.get("uname").and_then(Value::as_str).map(str::to_owned),
                            area: r
                                .get("area_name")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            cover: r
                                .get("cover")
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            first_frame: None,
                            live: true,
                            online: r.get("online").and_then(Value::as_u64),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(LiveRoomPage {
            rooms,
            has_next: data.get("has_more").and_then(Value::as_u64) == Some(1),
        })
    }
}

fn merge_qr_cookies(set_cookie: Option<&str>, redirect_url: Option<&str>) -> Option<Cookies> {
    const ALLOWED: [&str; 8] = [
        "SESSDATA",
        "bili_jct",
        "DedeUserID",
        "DedeUserID__ckMd5",
        "sid",
        "buvid3",
        "buvid4",
        "b_nut",
    ];
    let mut merged: BTreeMap<&'static str, String> = BTreeMap::new();
    let mut absorb = |name: &str, value: &str| {
        if let Some(&key) = ALLOWED.iter().find(|&&k| k == name) {
            let trimmed = value
                .trim()
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value.trim());
            if !trimmed.is_empty() {
                merged.entry(key).or_insert_with(|| trimmed.to_owned());
            }
        }
    };
    if let Some(raw) = set_cookie {
        for pair in raw.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=') {
                absorb(k.trim(), v);
            }
        }
    }
    if let Some(raw_url) = redirect_url
        && let Ok(parsed) = Url::parse(raw_url)
    {
        for (k, v) in parsed.query_pairs() {
            absorb(&k, &v);
        }
    }
    let pairs: Vec<String> = merged
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    Cookies::from_pairs(pairs.iter().map(String::as_str))
}

impl LiveRemote {
    fn verify_cookies_with_method(
        &self,
        cookies: Cookies,
        method: LoginMethod,
    ) -> Result<Session, AuthError> {
        let header = cookies.header(None);
        let (nav, _) = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/web-interface/nav",
            Some(&header),
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .map_err(|err| match err {
            RequestError::SignIn(_) => AuthError::Expired,
            RequestError::RiskControl => AuthError::RiskControl,
            _ => AuthError::InvalidResponse,
        })?;
        if nav.get("isLogin").and_then(Value::as_bool) != Some(true) {
            return Err(AuthError::Expired);
        }
        let mid = nav
            .get("mid")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .ok_or(AuthError::InvalidResponse)?;
        let uname = nav
            .get("uname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("B站用户")
            .to_owned();
        Ok(Session::new(
            Account {
                mid,
                name: uname,
                method,
            },
            cookies,
            None,
        ))
    }
}

impl Authentication for LiveRemote {
    fn begin_qr(&self) -> Result<QrChallenge, AuthError> {
        let (data, _) = call_bili_json_opts(
            &self.api_base,
            "passport",
            "GET",
            "/x/passport-login/web/qrcode/generate",
            None,
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .map_err(|err| match err {
            RequestError::RiskControl => AuthError::RiskControl,
            _ => AuthError::InvalidResponse,
        })?;
        let url_str = data
            .get("url")
            .and_then(Value::as_str)
            .ok_or(AuthError::InvalidResponse)?;
        let key = data
            .get("qrcode_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(AuthError::InvalidResponse)?;
        let parsed = Url::parse(url_str)
            .ok()
            .filter(|u| u.scheme() == "https" && u.port().is_none())
            .ok_or(AuthError::InvalidResponse)?;
        Ok(QrChallenge::new(
            parsed,
            key.to_owned(),
            Instant::now() + Duration::from_secs(180),
        ))
    }

    fn poll_qr(&self, challenge: &QrChallenge) -> Result<QrPoll, AuthError> {
        if Instant::now() >= challenge.expires_at() {
            return Ok(QrPoll::Expired);
        }
        let encoded_key: String =
            url::form_urlencoded::byte_serialize(challenge.key().as_bytes()).collect();
        let path = format!("/x/passport-login/web/qrcode/poll?qrcode_key={encoded_key}");
        let (data, set_cookie) = call_bili_json_opts(
            &self.api_base,
            "passport",
            "GET",
            &path,
            None,
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .map_err(|err| match err {
            RequestError::RiskControl => AuthError::RiskControl,
            _ => AuthError::InvalidResponse,
        })?;
        let status_code = data.get("code").and_then(Value::as_i64).unwrap_or(86101);
        match status_code {
            86101 | 86039 => Ok(QrPoll::WaitingForScan),
            86090 => Ok(QrPoll::WaitingForConfirmation),
            86038 => Ok(QrPoll::Expired),
            0 => {
                let redirect_url = data.get("url").and_then(Value::as_str);
                let _refresh_token = data
                    .get("refresh_token")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty());
                let cookies = merge_qr_cookies(set_cookie.as_deref(), redirect_url)
                    .ok_or(AuthError::InvalidResponse)?;
                self.verify_cookies_with_method(cookies, LoginMethod::App)
                    .map(QrPoll::Confirmed)
            }
            -352 | -401 | -412 | -429 => Err(AuthError::RiskControl),
            _ => Err(AuthError::InvalidResponse),
        }
    }

    fn import_cookie(&self, cookie: &str) -> Result<Session, AuthError> {
        let cookies = Cookies::parse(cookie).ok_or(AuthError::InvalidCookie)?;
        self.verify_cookies_with_method(cookies, LoginMethod::Cookie)
    }

    fn recheck_session(
        &self,
        session: &Session,
        buvid: Option<&Buvid>,
    ) -> Result<Session, AuthError> {
        let header = session.cookie_header(buvid);
        let (nav, _) = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/web-interface/nav",
            Some(&header),
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )
        .map_err(|err| match err {
            RequestError::SignIn(_) => AuthError::Expired,
            RequestError::RiskControl => AuthError::RiskControl,
            _ => AuthError::InvalidResponse,
        })?;
        if nav.get("isLogin").and_then(Value::as_bool) != Some(true) {
            return Err(AuthError::Expired);
        }
        let mid = nav
            .get("mid")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .ok_or(AuthError::InvalidResponse)?;
        if mid != session.account().mid {
            return Err(AuthError::AccountChanged);
        }
        let uname = nav
            .get("uname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| session.account().name.clone(), str::to_owned);
        Ok(Session::new(
            Account {
                mid,
                name: uname,
                method: session.account().method,
            },
            session.cookies().clone(),
            session.access_key().map(str::to_owned),
        ))
    }

    fn logout_session(&self, session: &Session, buvid: Option<&Buvid>) -> Result<(), AuthError> {
        let csrf = session.csrf().ok_or(AuthError::MissingCsrf)?;
        let body = encode_form_pairs([("biliCSRF", csrf)]);
        let header = session.cookie_header(buvid);
        match call_bili_json_opts(
            &self.api_base,
            "passport",
            "POST",
            "/login/exit/v2",
            Some(&header),
            Some(&body),
            false,
            false,
            Some("https://www.bilibili.com/"),
        ) {
            Ok(_) | Err(RequestError::SignIn(_)) => Ok(()),
            Err(RequestError::RiskControl) => Err(AuthError::RiskControl),
            Err(_) => Err(AuthError::InvalidResponse),
        }
    }

    fn random_buvid(&self) -> Result<Buvid, AuthError> {
        self.bootstrap_guest(None)
    }
}

impl Subtitles for LiveRemote {
    fn subtitle_tracks(
        &self,
        bvid: &Bvid,
        _aid: Option<NonZeroU64>,
        cid: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<OnlineTrack>, RequestError> {
        let path = format!("/x/player/wbi/v2?bvid={bvid}&cid={cid}");
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some(&referer),
        )?;
        let tracks = data
            .get("subtitle")
            .and_then(|s| s.get("subtitles"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| {
                        let label = t.get("lan_doc")?.as_str()?.to_owned();
                        let raw_url = t.get("subtitle_url")?.as_str()?;
                        let url = normalize_https_url(raw_url)?;
                        let auto = t.get("ai_type").and_then(Value::as_u64).unwrap_or(0) > 0;
                        Some(OnlineTrack::new(label, auto, url))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(tracks)
    }

    fn last_watched_part(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        cookie: &HeaderValue,
    ) -> Result<Option<NonZeroU64>, RequestError> {
        let path = format!("/x/player/wbi/v2?bvid={bvid}&cid={cid}");
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        if let Ok((data, _)) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            Some(cookie),
            None,
            true,
            false,
            Some(&referer),
        ) {
            return Ok(data
                .get("last_play_cid")
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new));
        }
        Ok(None)
    }

    fn subtitle_cues(
        &self,
        _bvid: &Bvid,
        track: &OnlineTrack,
        max_cues: usize,
    ) -> Result<Vec<Cue>, RequestError> {
        let url = track.url();
        let Some(host) = url.host_str() else {
            return Ok(Vec::new());
        };
        let mut pq = format!("/{host}{}", url.path());
        if let Some(q) = url.query() {
            pq.push('?');
            pq.push_str(q);
        }
        let reply = call_bili_proxy(&self.api_base, "subtitle", "GET", &pq, None, None, false)?;
        let root: Value = serde_json::from_str(&reply.body)
            .map_err(|_| RequestError::InvalidResponse(String::from("字幕格式无效。")))?;
        Ok(root
            .get("body")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .take(max_cues)
                    .filter_map(|row| {
                        Cue::new(
                            row.get("from")?.as_f64()?,
                            row.get("to")?.as_f64()?,
                            row.get("content")?.as_str()?.to_owned(),
                        )
                        .ok()
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn subtitle_text(
        &self,
        bvid: &Bvid,
        track: &OnlineTrack,
        format: SubtitleFormat,
    ) -> Result<String, RequestError> {
        let cues = self.subtitle_cues(bvid, track, 2000)?;
        Ok(match format {
            SubtitleFormat::WebVtt => media_core::subtitles::render(cues, TextFormat::WebVtt),
            SubtitleFormat::Srt => media_core::subtitles::render(cues, TextFormat::Srt),
            SubtitleFormat::Json => String::from("{\"body\":[]}"),
        })
    }

    fn import_bcc(&self, source: &str) -> Result<String, String> {
        Ok(source.to_owned())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireHeatResponse {
    Modular { modules: Vec<WireHeatModule> },
    Flat(WireHeatData),
}

#[derive(Deserialize)]
struct WireHeatModule {
    name: Option<String>,
    params: Option<Value>,
}

#[derive(Deserialize)]
struct WireHeatParams {
    data: WireHeatData,
}

#[derive(Deserialize)]
struct WireHeatData {
    step_sec: f64,
    events: WireHeatEvents,
}

#[derive(Deserialize)]
struct WireHeatEvents {
    default: Option<Vec<f64>>,
}

fn parse_video_heat_response(raw: &str) -> Result<Option<Heatmap>, RequestError> {
    let invalid = || RequestError::InvalidResponse(String::from("哔哩哔哩返回的高能进度条数据无效。"));
    let parsed: WireHeatResponse = serde_json::from_str(raw).map_err(|_| invalid())?;
    let data = match parsed {
        WireHeatResponse::Modular { modules } => {
            let allow_unnamed = modules.len() == 1;
            let Some(module) = modules.into_iter().find(|m| match m.name.as_deref() {
                Some("pbp") => true,
                None => allow_unnamed,
                _ => false,
            }) else {
                return Ok(None);
            };
            let params: WireHeatParams =
                serde_json::from_value(module.params.ok_or_else(invalid)?)
                    .map_err(|_| invalid())?;
            params.data
        }
        WireHeatResponse::Flat(data) => data,
    };
    let values = match data.events.default {
        Some(values) => values,
        None if data.step_sec == 0.0 => return Ok(None),
        None => return Err(invalid()),
    };
    if values.len() > 4096 {
        return Err(invalid());
    }
    Heatmap::normalize(data.step_sec, values).map_err(|_| invalid())
}

fn timeline_sprite_url(raw: &str) -> Option<Url> {
    let url = normalize_https_url(raw)?;
    (url.scheme() == "https" && url.port().is_none() && app_core::bili_image_host(&url))
        .then_some(url)
}

fn build_storyboard(data: &Value, pvdata_bytes: Option<&[u8]>) -> Option<Storyboard> {
    let grid = SpriteGrid {
        columns: u32::try_from(data.get("img_x_len")?.as_u64()?).ok()?,
        rows: u32::try_from(data.get("img_y_len")?.as_u64()?).ok()?,
        width: u32::try_from(data.get("img_x_size")?.as_u64()?).ok()?,
        height: u32::try_from(data.get("img_y_size")?.as_u64()?).ok()?,
    };
    let width = grid.columns.checked_mul(grid.width)?;
    let height = grid.rows.checked_mul(grid.height)?;
    let raw_images = data.get("image").and_then(Value::as_array)?;
    if !(1..=20).contains(&grid.columns)
        || !(1..=20).contains(&grid.rows)
        || !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || u64::from(width) * u64::from(height) > 32_000_000
        || !(1..=128).contains(&raw_images.len())
    {
        return None;
    }
    let max_frames = raw_images.len() * (grid.columns * grid.rows) as usize;
    let inline_times: Vec<u16> = data
        .get("index")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_u64().and_then(|n| u16::try_from(n).ok()))
                .take(max_frames)
                .collect()
        })
        .unwrap_or_default();
    let times = if !inline_times.is_empty() && inline_times.is_sorted() {
        inline_times
    } else {
        let bytes = pvdata_bytes?;
        let (chunks, []) = bytes.as_chunks::<2>() else {
            return None;
        };
        let decoded: Vec<u16> = chunks
            .iter()
            .skip(1)
            .take(max_frames)
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        if decoded.is_empty() || !decoded.is_sorted() {
            return None;
        }
        decoded
    };
    let sheets: Vec<Option<Url>> = raw_images
        .iter()
        .map(|u| u.as_str().and_then(timeline_sprite_url))
        .collect();
    if sheets.iter().all(Option::is_none) {
        return None;
    }
    Some(Storyboard::new(sheets, times, grid))
}

impl Timeline for LiveRemote {
    fn video_heat(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        aid: NonZeroU64,
    ) -> Result<Option<Heatmap>, RequestError> {
        let path = format!(
            "/bvc.bilivideo.com/pbp/data?aid={aid}&bvid={bvid}&cid={cid}&r=loader"
        );
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let reply = call_bili_proxy_opts(
            &self.api_base,
            "media",
            "GET",
            &path,
            None,
            None,
            false,
            false,
            false,
            Some(&referer),
        )?;
        if reply.body.trim().is_empty() {
            return Ok(None);
        }
        parse_video_heat_response(&reply.body)
    }

    fn video_chapters(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<Chapter>, RequestError> {
        let path = format!("/x/player/wbi/v2?bvid={bvid}&cid={cid}");
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some(&referer),
        )?;
        let mut chapters: Vec<Chapter> = data
            .get("view_points")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|vp| {
                let start = vp.get("from")?.as_f64()?;
                let end = vp.get("to")?.as_f64()?;
                let title = vp.get("content")?.as_str()?.trim();
                (vp.get("type").and_then(Value::as_u64) == Some(2)
                    && start >= 0.0
                    && end > start
                    && !title.is_empty())
                .then(|| Chapter {
                    start,
                    end,
                    title: title.to_owned(),
                })
            })
            .take(128)
            .collect();
        chapters.sort_by(|left, right| left.start.total_cmp(&right.start));
        Ok(chapters)
    }

    fn video_storyboard(
        &self,
        bvid: &Bvid,
        cid: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Option<Storyboard> {
        let path = format!("/x/player/videoshot?bvid={bvid}&cid={cid}&index=1");
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let (data, _) = self
            .bili_json_opts(
                "api",
                "GET",
                &path,
                cookie,
                None,
                false,
                false,
                Some(&referer),
            )
            .ok()?;
        if let Some(sb) = build_storyboard(&data, None) {
            return Some(sb);
        }
        let pvdata_url = data
            .get("pvdata")
            .and_then(Value::as_str)
            .and_then(timeline_sprite_url)?;
        let pvdata_bytes = self.fetch_media_bytes(pvdata_url.as_str()).ok()?;
        build_storyboard(&data, Some(&pvdata_bytes))
    }

    fn sprite_image(&self, sheet: &Url) -> Result<Arc<[u8]>, RequestError> {
        self.fetch_media_bytes(sheet.as_str())
    }
}

impl VideoInsights for LiveRemote {
    fn video_notes(
        &self,
        _target: &VideoTarget,
        _owner: Option<NonZeroU64>,
        _page: NonZeroU32,
        _account: Option<&VideoAccount<'_>>,
    ) -> Result<NotePage, RequestError> {
        Ok(NotePage {
            notes: Vec::new(),
            has_more: false,
        })
    }
}

impl Articles for LiveRemote {
    fn article(
        &self,
        source: ArticleSource,
        cookie: Option<&HeaderValue>,
    ) -> Result<Article, RequestError> {
        match source {
            ArticleSource::Opus(id) => {
                let path = format!("/x/polymer/web-dynamic/v1/opus/detail?id={id}");
                let (data, _) =
                    call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, true)?;
                let item = data.get("item").unwrap_or(&data);
                let modules = item.get("modules").and_then(Value::as_array);
                let mut title = None;
                let mut author = None;
                let mut published = None;
                let mut blocks = Vec::new();
                let mut cover = None;
                let mut summary = String::new();
                if let Some(mods) = modules {
                    for m in mods {
                        if let Some(t) = m.get("module_title").and_then(|v| v.get("text")).and_then(Value::as_str) {
                            title = Some(t.to_owned());
                        }
                        if let Some(a) = m.get("module_author")
                            && let Some(uid) = a.get("mid").and_then(parse_u64_field).and_then(NonZeroU64::new)
                        {
                            author = Some(Person {
                                id: uid,
                                name: a.get("name").and_then(Value::as_str).unwrap_or("UP主").to_owned(),
                                avatar: a.get("face").and_then(Value::as_str).and_then(|u| proxy_image_url(&self.media_base, u)),
                            });
                            published = a.get("pub_time").and_then(Value::as_str).map(str::to_owned);
                        }
                        if let Some(paras) = m.get("module_content").and_then(|c| c.get("paragraphs")).and_then(Value::as_array) {
                            for p in paras {
                                if let Some(nodes) = p.get("text").and_then(|t| t.get("nodes")).and_then(Value::as_array) {
                                    let mut spans = Vec::new();
                                    for n in nodes {
                                        if let Some(word) = n.get("word").and_then(|w| w.get("words")).and_then(Value::as_str) {
                                            if summary.len() < 120 {
                                                summary.push_str(word);
                                            }
                                            spans.push(ArticleSpan {
                                                text: word.to_owned(),
                                                ..ArticleSpan::default()
                                            });
                                        }
                                    }
                                    if !spans.is_empty() {
                                        blocks.push(ArticleBlock::Text {
                                            kind: TextKind::Paragraph,
                                            spans,
                                        });
                                    }
                                }
                                if let Some(pics) = p.get("pic").and_then(|x| x.get("pics")).and_then(Value::as_array) {
                                    for pic in pics {
                                        if let Some(url) = pic.get("url").and_then(Value::as_str).and_then(|u| proxy_image_url(&self.media_base, u)) {
                                            if cover.is_none() {
                                                cover = Some(url.clone());
                                            }
                                            blocks.push(ArticleBlock::Image(ArticleImage {
                                                still: url,
                                                motion: None,
                                                size: None,
                                            }));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Article {
                    source,
                    title,
                    author,
                    published,
                    blocks,
                    dynamic: Some(DynamicId(id)),
                    subject: Some(Subject {
                        kind: SubjectKind::Other(17),
                        oid: id,
                    }),
                    album_id: None,
                    comments: None,
                    comments_closed: false,
                    likes: Some(Toggle {
                        active: false,
                        count: None,
                    }),
                    favorites: Some(Toggle {
                        active: false,
                        count: None,
                    }),
                    forwards: None,
                    cover,
                    summary,
                })
            }
            ArticleSource::Read(cvid) => {
                let path = format!("/x/article/viewinfo?id={cvid}");
                let (data, _) =
                    call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
                let title = data
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let author = data
                    .get("mid")
                    .and_then(parse_u64_field)
                    .and_then(NonZeroU64::new)
                    .map(|uid| Person {
                        id: uid,
                        name: data
                            .get("author_name")
                            .and_then(Value::as_str)
                            .unwrap_or("UP主")
                            .to_owned(),
                        avatar: None,
                    });
                let cover = data
                    .get("banner_url")
                    .and_then(Value::as_str)
                    .and_then(|u| proxy_image_url(&self.media_base, u));
                let dynamic = data
                    .get("dyn_id_str")
                    .and_then(parse_u64_field)
                    .and_then(NonZeroU64::new)
                    .map(DynamicId);
                Ok(Article {
                    source,
                    title,
                    author,
                    published: None,
                    blocks: vec![ArticleBlock::Text {
                        kind: TextKind::Paragraph,
                        spans: vec![ArticleSpan {
                            text: String::from("请点击外部链接查看完整 HTML 专栏正文，或浏览图文 Opus 专栏。"),
                            ..ArticleSpan::default()
                        }],
                    }],
                    dynamic,
                    subject: Some(Subject {
                        kind: SubjectKind::Article,
                        oid: cvid,
                    }),
                    album_id: None,
                    comments: data
                        .get("stats")
                        .and_then(|s| s.get("reply"))
                        .and_then(Value::as_u64),
                    comments_closed: false,
                    likes: Some(Toggle {
                        active: data.get("like").and_then(Value::as_u64) == Some(1),
                        count: data
                            .get("stats")
                            .and_then(|s| s.get("like"))
                            .and_then(Value::as_u64),
                    }),
                    favorites: Some(Toggle {
                        active: data.get("favorite").and_then(Value::as_bool).unwrap_or(false),
                        count: data
                            .get("stats")
                            .and_then(|s| s.get("favorite"))
                            .and_then(Value::as_u64),
                    }),
                    forwards: data
                        .get("stats")
                        .and_then(|s| s.get("share"))
                        .and_then(Value::as_u64),
                    cover,
                    summary: String::new(),
                })
            }
        }
    }

    fn set_article_favorite(
        &self,
        source: ArticleSource,
        favorite: bool,
        account: &VideoAccount<'_>,
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let id = match source {
            ArticleSource::Read(id) | ArticleSource::Opus(id) => id,
        };
        let path = if favorite {
            "/x/article/favorites/add"
        } else {
            "/x/article/favorites/del"
        };
        let body = format!("id={id}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            path,
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }
}

impl DynamicRead for LiveRemote {
    fn dynamic_feed(
        &self,
        source: DynamicSource,
        offset: Option<&str>,
        cookie: Option<&HeaderValue>,
    ) -> Result<FeedPage, RequestError> {
        let referer = match source {
            DynamicSource::User(uid) => format!("https://space.bilibili.com/{uid}/dynamic"),
            _ => String::from("https://t.bilibili.com/"),
        };
        let encoded_features: String =
            url::form_urlencoded::byte_serialize(DYNAMIC_FEATURES.as_bytes()).collect();
        let mut path = match source {
            DynamicSource::All | DynamicSource::TextAndImage | DynamicSource::Forward => format!(
                "/x/polymer/web-dynamic/v1/feed/all?type=all&timezone_offset=-480&features={encoded_features}"
            ),
            DynamicSource::Video => format!(
                "/x/polymer/web-dynamic/v1/feed/all?type=video&timezone_offset=-480&features={encoded_features}"
            ),
            DynamicSource::Pgc => format!(
                "/x/polymer/web-dynamic/v1/feed/all?type=pgc&timezone_offset=-480&features={encoded_features}"
            ),
            DynamicSource::Followed(uid) => format!(
                "/x/polymer/web-dynamic/v1/feed/all?host_mid={uid}&timezone_offset=-480&features={encoded_features}"
            ),
            DynamicSource::User(uid) => format!(
                "/x/polymer/web-dynamic/v1/feed/space?host_mid={uid}&timezone_offset=-480&features={encoded_features}"
            ),
            DynamicSource::Topic { id, sort } => {
                let s = sort.unwrap_or_default();
                format!(
                    "/x/polymer/web-dynamic/v1/feed/topic?topic_id={id}&sort_by={s}&page_size=20&source=Web&features={encoded_features}"
                )
            }
            DynamicSource::FoldedTopic { id, sort } => {
                let s = sort.unwrap_or_default();
                format!("/x/topic/web/details/fold?topic_id={id}&sort_by={s}")
            }
        };
        if !matches!(source, DynamicSource::FoldedTopic { .. })
            && let Some(off) = offset.filter(|s| !s.is_empty())
        {
            let encoded: String = url::form_urlencoded::byte_serialize(off.as_bytes()).collect();
            path.push_str("&offset=");
            path.push_str(&encoded);
        }
        let (root, _) = self.bili_json_raw_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some(&referer),
        )?;
        let code = root.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code == 4101132 {
            return Ok(parse_dynamic_feed_for_source(
                &self.media_base,
                &Value::Null,
                offset,
                source,
            ));
        }
        if code != 0 {
            let msg = root
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("动态加载失败");
            return Err(map_bili_code_error(code, msg));
        }
        let data = root.get("data").unwrap_or(&Value::Null);
        Ok(parse_dynamic_feed_for_source(
            &self.media_base,
            data,
            offset,
            source,
        ))
    }

    fn has_dynamic_feed_updates(
        &self,
        _source: DynamicSource,
        baseline: &str,
        cookie: Option<&HeaderValue>,
    ) -> Result<Option<bool>, RequestError> {
        let encoded: String = url::form_urlencoded::byte_serialize(baseline.as_bytes()).collect();
        let path = format!(
            "/x/polymer/web-dynamic/v1/feed/all/update?type=all&update_baseline={encoded}"
        );
        if let Ok((data, _)) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            false,
            false,
            Some("https://t.bilibili.com/"),
        ) {
            let count = data.get("update_num").and_then(Value::as_u64).unwrap_or(0);
            return Ok(Some(count > 0));
        }
        Ok(Some(false))
    }

    fn dynamic_detail(
        &self,
        target: DetailTarget,
        cookie: Option<&HeaderValue>,
    ) -> Result<Post, RequestError> {
        let encoded_features: String =
            url::form_urlencoded::byte_serialize(DYNAMIC_DETAIL_FEATURES.as_bytes()).collect();
        let path = match target {
            DetailTarget::Dynamic(id) => format!(
                "/x/polymer/web-dynamic/v1/detail?id={}&timezone_offset=-480&features={encoded_features}",
                id.0
            ),
            DetailTarget::Album(id) => format!(
                "/x/polymer/web-dynamic/v1/detail?rid={}&type=2&timezone_offset=-480&features={encoded_features}",
                id.0
            ),
        };
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            cookie,
            None,
            true,
            false,
            Some("https://t.bilibili.com/"),
        )?;
        let mut post = data
            .get("item")
            .and_then(|item| parse_dynamic_post(&self.media_base, item))
            .ok_or_else(|| RequestError::Unavailable(String::from("动态不存在或不可查看。")))?;
        if post.full_text_in_opus {
            let opus_features: String =
                url::form_urlencoded::byte_serialize(DYNAMIC_OPUS_FEATURES.as_bytes()).collect();
            let opus_path = format!(
                "/x/polymer/web-dynamic/v1/opus/detail?id={}&timezone_offset=-480&features={opus_features}",
                post.id.0
            );
            if let Ok((opus_data, _)) = self.bili_json_opts(
                "api",
                "GET",
                &opus_path,
                cookie,
                None,
                true,
                false,
                Some("https://www.bilibili.com/"),
            ) {
                apply_dynamic_opus(&self.media_base, &mut post, &opus_data["item"]);
            }
        }
        Ok(post)
    }

    fn check_dynamic_visibility(&self, id: DynamicId) -> Result<bool, RequestError> {
        Ok(self.dynamic_detail(DetailTarget::Dynamic(id), None).is_ok())
    }

    fn dynamic_followed(
        &self,
        _offset: Option<&str>,
        cookie: Option<&HeaderValue>,
    ) -> Result<DynamicPage<FollowedAuthor>, RequestError> {
        let (data, _) = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/polymer/web-dynamic/v1/portal",
            cookie,
            None,
            false,
            false,
            Some("https://t.bilibili.com/"),
        )?;
        let items = data
            .get("up_list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| {
                        let uid = u
                            .get("mid")
                            .and_then(parse_u64_field)
                            .and_then(NonZeroU64::new)?;
                        Some(FollowedAuthor {
                            person: Person {
                                id: uid,
                                name: u.get("uname")?.as_str()?.to_owned(),
                                avatar: u
                                    .get("face")
                                    .and_then(Value::as_str)
                                    .and_then(|s| proxy_image_url(&self.media_base, s)),
                            },
                            has_update: u
                                .get("has_update")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            room: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(DynamicPage { items, next: None })
    }

    fn dynamic_topics(
        &self,
        keyword: Option<&str>,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<Topic>, RequestError> {
        let kw: String =
            url::form_urlencoded::byte_serialize(keyword.unwrap_or("").trim().as_bytes()).collect();
        let path = format!("/x/topic/pub/search?keywords={kw}&page_size=20");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        Ok(data
            .get("topic_items")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| {
                        Some(Topic {
                            id: t
                                .get("id")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?,
                            name: t.get("name")?.as_str()?.to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn dynamic_topic(
        &self,
        id: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<TopicDetail, RequestError> {
        let path = format!("/x/topic/web/details/top?topic_id={id}");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let item = data.get("top_details").and_then(|d| d.get("topic_item"));
        Ok(TopicDetail {
            topic: Topic {
                id,
                name: item
                    .and_then(|t| t.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("话题")
                    .to_owned(),
            },
            description: item
                .and_then(|t| t.get("description"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            likes: item
                .and_then(|t| t.get("like"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            liked: item
                .and_then(|t| t.get("is_like"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            favorite: item
                .and_then(|t| t.get("is_fav"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    fn dynamic_reactions(
        &self,
        id: DynamicId,
        offset: Option<&str>,
        cookie: Option<&HeaderValue>,
    ) -> Result<DynamicPage<Reaction>, RequestError> {
        let mut path = format!("/x/polymer/web-dynamic/v1/detail/reaction?id={}", id.0);
        if let Some(off) = offset.filter(|s| !s.is_empty()) {
            path.push_str("&offset=");
            path.push_str(off);
        }
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let items = data
            .get("items")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        let uid = r
                            .get("mid")
                            .and_then(parse_u64_field)
                            .and_then(NonZeroU64::new)?;
                        Some(Reaction {
                            person: Person {
                                id: uid,
                                name: r.get("name")?.as_str()?.to_owned(),
                                avatar: r
                                    .get("face")
                                    .and_then(Value::as_str)
                                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                            },
                            action: r
                                .get("action")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            post: None,
                            text: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let next = data
            .get("has_more")
            .and_then(Value::as_bool)
            .filter(|&m| m)
            .and_then(|_| {
                data.get("offset")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        Ok(DynamicPage { items, next })
    }

    fn dynamic_mentions(
        &self,
        keyword: Option<&str>,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<Person>, RequestError> {
        let kw: String =
            url::form_urlencoded::byte_serialize(keyword.unwrap_or("").trim().as_bytes()).collect();
        let path = format!("/x/polymer/web-dynamic/v1/mention/search?keyword={kw}");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let mut out = Vec::new();
        if let Some(groups) = data.get("groups").and_then(Value::as_array) {
            for g in groups {
                if let Some(items) = g.get("items").and_then(Value::as_array) {
                    for u in items {
                        if let Some(uid) = u
                            .get("uid")
                            .and_then(parse_u64_field)
                            .and_then(NonZeroU64::new)
                            && let Some(name) = u.get("name").and_then(Value::as_str)
                        {
                            out.push(Person {
                                id: uid,
                                name: name.to_owned(),
                                avatar: u
                                    .get("face")
                                    .and_then(Value::as_str)
                                    .and_then(|s| proxy_image_url(&self.media_base, s)),
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn dynamic_vote(
        &self,
        id: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<DynamicVote, RequestError> {
        let path = format!("/x/vote/vote_info?vote_id={id}");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let info = data.get("info").unwrap_or(&data);
        let options = info
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| {
                        Some(VoteChoice {
                            id: o
                                .get("idx")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?,
                            text: o
                                .get("desc")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            image: o
                                .get("img_url")
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            count: o.get("cnt").and_then(Value::as_u64),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(DynamicVote {
            title: info
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("投票")
                .to_owned(),
            options,
            max_choices: usize::try_from(
                info.get("choice_cnt").and_then(Value::as_u64).unwrap_or(1),
            )
            .unwrap_or(1),
            ends_at: info.get("end_time").and_then(Value::as_i64),
            selected: info
                .get("my_votes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| parse_u64_field(v).and_then(NonZeroU64::new))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

impl DynamicReactions for LiveRemote {
    fn dynamic_likes(
        &self,
        id: DynamicId,
        offset: Option<&str>,
        _access_key: Option<&str>,
    ) -> Result<DynamicPage<Reaction>, RequestError> {
        self.dynamic_reactions(id, offset, None)
    }

    fn dynamic_reposts(
        &self,
        id: DynamicId,
        offset: Option<&str>,
        _access_key: Option<&str>,
    ) -> Result<DynamicPage<Reaction>, RequestError> {
        self.dynamic_reactions(id, offset, None)
    }
}

impl DynamicWrite for LiveRemote {
    fn publish_dynamic(
        &self,
        account: &Session,
        cookie: &HeaderValue,
        draft: DynamicDraft,
    ) -> Result<Option<DynamicId>, RequestError> {
        draft.validate()?;
        let csrf = account
            .csrf()
            .ok_or_else(|| RequestError::SignIn(String::from("缺少 CSRF 凭据。")))?;
        let mut contents: Vec<Value> = draft
            .body
            .into_iter()
            .map(|seg| match seg {
                DynamicSegment::Text(t) => json!({ "raw_text": t, "type": 1, "biz_id": "" }),
                DynamicSegment::Emoji { token, .. } => {
                    json!({ "raw_text": token, "type": 9, "biz_id": "" })
                }
                DynamicSegment::Mention(p) => {
                    json!({ "raw_text": format!("@{}", p.name), "type": 2, "biz_id": p.id.to_string() })
                }
                DynamicSegment::Topic(t) => {
                    json!({ "raw_text": format!("#{}#", t.name), "type": 1, "biz_id": "" })
                }
                DynamicSegment::Link { url, .. } => {
                    json!({ "raw_text": url.as_str(), "type": 1, "biz_id": "" })
                }
                DynamicSegment::Lottery { label, url } => json!({
                    "raw_text": url.as_ref().map_or(label.as_str(), Url::as_str),
                    "type": 1,
                    "biz_id": ""
                }),
            })
            .collect();
        if contents.is_empty() {
            contents.push(json!({ "raw_text": "", "type": 1, "biz_id": "" }));
        }
        let scene = if draft.repost.is_some() {
            4
        } else if !draft.pictures.is_empty() {
            2
        } else {
            1
        };
        let upload_id = format!("{}_{}_1001", account.account().mid, now_unix_secs());
        let mut payload = json!({
            "dyn_req": {
                "content": { "contents": contents },
                "option": {},
                "scene": scene,
                "upload_id": upload_id,
                "meta": {
                    "app_meta": {
                        "from": "create.dynamic.web",
                        "mobi_app": "web"
                    }
                }
            }
        });
        if let Some(repost) = draft.repost {
            payload["web_repost_src"] = json!({ "dyn_id_str": repost.0.to_string() });
        }
        if !draft.title.is_empty() {
            payload["dyn_req"]["content"]["title"] = json!(draft.title);
        }
        if !draft.pictures.is_empty() {
            let pics: Vec<Value> = draft
                .pictures
                .into_iter()
                .map(|p| {
                    json!({
                        "img_src": p.url,
                        "img_width": p.width,
                        "img_height": p.height,
                    })
                })
                .collect();
            payload["dyn_req"]["pics"] = Value::Array(pics);
        }
        if let Some(topic) = draft.topic {
            payload["dyn_req"]["topic"] = json!({
                "id": topic.id,
                "name": topic.name,
                "from_source": "dyn.web.list",
                "from_topic_id": 0,
            });
        }
        if draft.access == app_core::dynamics::Access::Private {
            payload["dyn_req"]["option"]["private_pub"] = json!(1);
        }
        match draft.comments {
            app_core::dynamics::CommentMode::Open => {}
            app_core::dynamics::CommentMode::Closed => {
                payload["dyn_req"]["option"]["close_comment"] = json!(1);
            }
            app_core::dynamics::CommentMode::Selected => {
                payload["dyn_req"]["option"]["up_choose_comment"] = json!(1);
            }
        }
        if let Some(scheduled_at) = draft.scheduled_at {
            payload["dyn_req"]["option"]["timer_pub_time"] = json!(scheduled_at);
        }
        let body = payload.to_string();
        let query = encode_form_pairs([
            ("platform", "web"),
            ("csrf", csrf),
            ("x-bili-device-req-json", r#"{"platform": "web", "device": "pc"}"#),
            ("x-bili-web-req-json", r#"{"spm_id": "333.999"}"#),
        ]);
        let path = format!("/x/dynamic/feed/create/dyn?{query}");
        let (data, _) = self.bili_json_opts(
            "api",
            "POST",
            &path,
            Some(cookie),
            Some(&body),
            false,
            true,
            Some("https://www.bilibili.com/"),
        )?;
        Ok(data
            .get("dyn_id")
            .or_else(|| data.get("dyn_id_str"))
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .map(DynamicId))
    }

    fn edit_dynamic(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _id: DynamicId,
        _draft: DynamicDraft,
    ) -> Result<(), RequestError> {
        Err(unsupported("编辑动态"))
    }

    fn upload_dynamic_picture(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _path: &Path,
    ) -> Result<Picture, RequestError> {
        Err(unsupported("从本地路径上传动态图片"))
    }

    fn upload_dynamic_picture_bytes(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _filename: &str,
        _bytes: &[u8],
    ) -> Result<Picture, RequestError> {
        Err(unsupported("浏览器端上传动态图片"))
    }

    fn dynamic_action(
        &self,
        account: &Session,
        cookie: &HeaderValue,
        id: DynamicId,
        action: DynamicAction,
    ) -> Result<(), RequestError> {
        let csrf = account
            .csrf()
            .ok_or_else(|| RequestError::SignIn(String::from("缺少 CSRF 凭据。")))?;
        match action {
            DynamicAction::Like(like) => {
                let up = if like { 1 } else { 2 };
                let payload = json!({
                    "dyn_id_str": id.0.to_string(),
                    "up": up
                })
                .to_string();
                let path = format!("/x/dynamic/feed/dyn/thumb?csrf={csrf}");
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    &path,
                    Some(cookie),
                    Some(&payload),
                    false,
                    true,
                    Some("https://t.bilibili.com/"),
                )
                .map(|_| ())
            }
            DynamicAction::Delete => {
                let payload = json!({ "dyn_id_str": id.0.to_string() }).to_string();
                let path = format!("/x/dynamic/feed/operate/remove?csrf={csrf}");
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    &path,
                    Some(cookie),
                    Some(&payload),
                    false,
                    true,
                    Some("https://t.bilibili.com/"),
                )
                .map(|_| ())
            }
            DynamicAction::Pin(pin) => {
                let endpoint = if pin {
                    "/x/dynamic/feed/space/set_top"
                } else {
                    "/x/dynamic/feed/space/rm_top"
                };
                let payload = json!({ "dyn_id_str": id.0.to_string() }).to_string();
                let path = format!("{endpoint}?csrf={csrf}");
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    &path,
                    Some(cookie),
                    Some(&payload),
                    false,
                    true,
                    Some("https://t.bilibili.com/"),
                )
                .map(|_| ())
            }
            DynamicAction::Access(_) | DynamicAction::Report { .. } => {
                Err(unsupported("该动态操作"))
            }
        }
    }

    fn dynamic_topic_action(
        &self,
        account: &Session,
        cookie: &HeaderValue,
        id: NonZeroU64,
        action: TopicAction,
    ) -> Result<(), RequestError> {
        let csrf = account
            .csrf()
            .ok_or_else(|| RequestError::SignIn(String::from("缺少 CSRF 凭据。")))?;
        let (path, body) = match action {
            TopicAction::Like(like) => (
                "/x/topic/like",
                format!("topic_id={id}&action={}&csrf={csrf}", if like { 1 } else { 2 }),
            ),
            TopicAction::Favorite(true) => (
                "/x/topic/fav/sub/add",
                format!("topic_id={id}&csrf={csrf}"),
            ),
            TopicAction::Favorite(false) => (
                "/x/topic/fav/sub/cancel",
                format!("topic_id={id}&csrf={csrf}"),
            ),
        };
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            path,
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }
}

impl DynamicAttachments for LiveRemote {
    fn create_dynamic_vote(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _draft: VoteDraft,
    ) -> Result<NonZeroU64, RequestError> {
        Err(unsupported("创建动态投票"))
    }
    fn upload_dynamic_vote_picture(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _path: &Path,
    ) -> Result<Picture, RequestError> {
        Err(unsupported("上传投票图片"))
    }
    fn create_dynamic_reservation(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _draft: ReservationDraft,
    ) -> Result<NonZeroU64, RequestError> {
        Err(unsupported("创建动态预约"))
    }
    fn click_dynamic_reservation(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _post: DynamicId,
        _reservation: &Reservation,
    ) -> Result<ReservationUpdate, RequestError> {
        Err(unsupported("操作动态预约"))
    }
    fn cast_dynamic_vote(
        &self,
        _account: &Session,
        _cookie: &HeaderValue,
        _post: DynamicId,
        _vote_id: NonZeroU64,
        _choices: Vec<NonZeroU64>,
    ) -> Result<(), RequestError> {
        Err(unsupported("参与动态投票"))
    }
}

impl Favorites for LiveRemote {
    fn favorite_folders(
        &self,
        owner: NonZeroU64,
        cookie: &HeaderValue,
    ) -> Result<Vec<Folder>, RequestError> {
        let path = format!("/x/v3/fav/folder/created/list-all?up_mid={owner}");
        let (data, _) =
            call_bili_json(&self.api_base, "api", "GET", &path, Some(cookie), None, false)?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|f| self.parse_folder(f)).collect())
            .unwrap_or_default())
    }

    fn owned_favorite_folders(
        &self,
        owner: NonZeroU64,
        cookie: &HeaderValue,
    ) -> Result<Vec<Folder>, RequestError> {
        self.favorite_folders(owner, cookie)
    }

    fn is_favorite_subscription(
        &self,
        _account: &VideoAccount<'_>,
        _target: SubscriptionId,
    ) -> Result<bool, RequestError> {
        Ok(false)
    }

    fn favorite_page(
        &self,
        scope: FavoriteScope,
        keyword: &str,
        order: FavoriteOrder,
        page: u64,
        cookie: Option<&HeaderValue>,
    ) -> Result<FavoritePage, RequestError> {
        let pn = page.max(1);
        let media_id = match scope {
            FavoriteScope::Folder(id) => id,
            FavoriteScope::All(owner) => {
                let c = cookie.ok_or_else(|| RequestError::SignIn(String::from("请先登录 B 站账号。")))?;
                let folders = self.favorite_folders(owner, c)?;
                let Some(first) = folders.first() else {
                    return Ok(FavoritePage {
                        complete: true,
                        total: Some(0),
                        items: Vec::new(),
                        info: None,
                        has_more: false,
                    });
                };
                first.id
            }
        };
        let order_str = match order {
            FavoriteOrder::Added => "mtime",
            FavoriteOrder::Views => "view",
            FavoriteOrder::Published => "pubtime",
        };
        let kw: String = url::form_urlencoded::byte_serialize(keyword.trim().as_bytes()).collect();
        let path = format!(
            "/x/v3/fav/resource/list?media_id={media_id}&pn={pn}&ps=20&keyword={kw}&order={order_str}&type=0&tid=0&platform=web"
        );
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let info = data.get("info").and_then(|i| self.parse_folder(i));
        let items = data
            .get("medias")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| self.parse_favorite_resource(m))
                    .collect()
            })
            .unwrap_or_default();
        let has_more = data
            .get("has_more")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let total = info.as_ref().map(|i| i.media_count);
        Ok(FavoritePage {
            complete: !has_more,
            total,
            items,
            info,
            has_more,
        })
    }

    fn favorite_subscriptions(
        &self,
        owner: NonZeroU64,
        page: u64,
        cookie: &HeaderValue,
    ) -> Result<SubscriptionPage, RequestError> {
        let pn = page.max(1);
        let path = format!(
            "/x/v3/fav/folder/collected/list?pn={pn}&ps=20&up_mid={owner}&platform=web"
        );
        let (data, _) =
            call_bili_json(&self.api_base, "api", "GET", &path, Some(cookie), None, false)?;
        let items = data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|row| {
                        let folder = self.parse_folder(row)?;
                        let kind = row.get("type").and_then(Value::as_u64).unwrap_or(11);
                        let id = if kind == 21 {
                            SubscriptionId::Season(folder.id)
                        } else {
                            SubscriptionId::Folder(folder.id)
                        };
                        Some(Subscription {
                            id,
                            folder,
                            available: row.get("state").and_then(Value::as_u64).unwrap_or(0) == 0,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let has_more = data
            .get("has_more")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(SubscriptionPage { items, has_more })
    }

    fn subscribed_season_page(
        &self,
        id: NonZeroU64,
        page: u64,
        cookie: Option<&HeaderValue>,
    ) -> Result<FavoritePage, RequestError> {
        let pn = page.max(1);
        let path = format!("/x/space/fav/season/list?season_id={id}&pn={pn}&ps=20");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let info = data.get("info").and_then(|i| self.parse_folder(i));
        let items = data
            .get("medias")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| self.parse_favorite_resource(m))
                    .collect()
            })
            .unwrap_or_default();
        let total = info.as_ref().map(|i| i.media_count);
        let has_more = total.is_some_and(|t| pn.saturating_mul(20) < t);
        Ok(FavoritePage {
            complete: !has_more,
            total,
            items,
            info,
            has_more,
        })
    }

    fn save_favorite_folder(
        &self,
        account: &VideoAccount<'_>,
        folder: Option<&Folder>,
        draft: FolderDraft,
    ) -> Result<Folder, RequestError> {
        let csrf = account.csrf()?;
        let title: String = url::form_urlencoded::byte_serialize(draft.title.as_bytes()).collect();
        let intro: String = url::form_urlencoded::byte_serialize(draft.intro.as_bytes()).collect();
        let privacy = if draft.public { 0 } else { 1 };
        let (path, body) = if let Some(existing) = folder {
            (
                "/x/v3/fav/folder/edit",
                format!(
                    "media_id={}&title={title}&intro={intro}&privacy={privacy}&csrf={csrf}",
                    existing.id
                ),
            )
        } else {
            (
                "/x/v3/fav/folder/add",
                format!("title={title}&intro={intro}&privacy={privacy}&csrf={csrf}"),
            )
        };
        let (data, _) = call_bili_json(
            &self.api_base,
            "api",
            "POST",
            path,
            Some(account.cookie),
            Some(&body),
            false,
        )?;
        self.parse_folder(&data).ok_or_else(|| {
            RequestError::InvalidResponse(String::from("保存收藏夹响应解析失败。"))
        })
    }

    fn upload_favorite_cover(
        &self,
        _account: &VideoAccount<'_>,
        _path: &Path,
    ) -> Result<String, RequestError> {
        Err(unsupported("上传收藏夹封面"))
    }

    fn delete_favorite_folder(
        &self,
        account: &VideoAccount<'_>,
        folder: NonZeroU64,
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let body = format!("media_ids={folder}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v3/fav/folder/del",
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn clean_favorite_folder(
        &self,
        account: &VideoAccount<'_>,
        folder: NonZeroU64,
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let body = format!("media_id={folder}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v3/fav/resource/clean",
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn sort_favorite_folders(
        &self,
        account: &VideoAccount<'_>,
        folders: &[NonZeroU64],
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let sort = folders
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let body = format!("sort={sort}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v3/fav/folder/sort",
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn sort_favorite_resources(
        &self,
        account: &VideoAccount<'_>,
        folder: NonZeroU64,
        order: &[ResourceId],
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let sort = order
            .iter()
            .map(|r| {
                let kind = match r.kind {
                    ResourceKind::Video => 2,
                    ResourceKind::Audio => 12,
                    ResourceKind::Episode => 24,
                    ResourceKind::Other(k) => k,
                };
                format!("{}:{kind}", r.id)
            })
            .collect::<Vec<_>>()
            .join(",");
        let body = format!("media_id={folder}&sort={sort}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v3/fav/resource/sort",
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn set_favorite_resources(
        &self,
        account: &VideoAccount<'_>,
        resources: &[ResourceId],
        add: &[NonZeroU64],
        remove: &[NonZeroU64],
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let res_str = resources
            .iter()
            .map(|r| {
                let kind = match r.kind {
                    ResourceKind::Video => 2,
                    ResourceKind::Audio => 12,
                    ResourceKind::Episode => 24,
                    ResourceKind::Other(k) => k,
                };
                format!("{}:{kind}", r.id)
            })
            .collect::<Vec<_>>()
            .join(",");
        let add_ids = add
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let del_ids = remove
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let body = format!(
            "resources={res_str}&add_media_ids={add_ids}&del_media_ids={del_ids}&csrf={csrf}"
        );
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v3/fav/resource/batch-deal",
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn transfer_favorite_resources(
        &self,
        account: &VideoAccount<'_>,
        operation: Transfer,
        source: NonZeroU64,
        destination: NonZeroU64,
        resources: &[ResourceId],
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let res_str = resources
            .iter()
            .map(|r| {
                let kind = match r.kind {
                    ResourceKind::Video => 2,
                    ResourceKind::Audio => 12,
                    ResourceKind::Episode => 24,
                    ResourceKind::Other(k) => k,
                };
                format!("{}:{kind}", r.id)
            })
            .collect::<Vec<_>>()
            .join(",");
        let path = match operation {
            Transfer::Copy => "/x/v3/fav/resource/copy",
            Transfer::Move => "/x/v3/fav/resource/move",
        };
        let body = format!(
            "src_media_id={source}&tar_media_id={destination}&mid={}&resources={res_str}&platform=web&csrf={csrf}",
            account.mid
        );
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            path,
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn set_favorite_subscription(
        &self,
        account: &VideoAccount<'_>,
        id: SubscriptionId,
        subscribed: bool,
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let (path, param, raw_id) = match (id, subscribed) {
            (SubscriptionId::Folder(fid), true) => ("/x/v3/fav/folder/fav", "media_id", fid),
            (SubscriptionId::Folder(fid), false) => ("/x/v3/fav/folder/unfav", "media_id", fid),
            (SubscriptionId::Season(sid), true) => ("/x/v3/fav/season/fav", "season_id", sid),
            (SubscriptionId::Season(sid), false) => ("/x/v3/fav/season/unfav", "season_id", sid),
        };
        let body = format!("{param}={raw_id}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            path,
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn share_favorite_folder(
        &self,
        _account: &VideoAccount<'_>,
        _folder: NonZeroU64,
        _text: &str,
    ) -> Result<(), RequestError> {
        Err(unsupported("分享收藏夹到动态"))
    }
}

impl FavoriteCategories for LiveRemote {
    fn favorite_entries(
        &self,
        category: FavoriteCategory,
        page: u64,
        owner: NonZeroU64,
        cookie: &HeaderValue,
        _csrf: Option<&str>,
    ) -> Result<FavoriteEntryPage, RequestError> {
        match category {
            FavoriteCategory::Pgc(kind, status) => {
                let follows =
                    self.pgc_follows(kind, page, owner, cookie, Some(status))?;
                let items = follows
                    .items
                    .into_iter()
                    .map(|f| FavoriteEntry {
                        title: f.card.title,
                        subtitle: f.progress_text.unwrap_or_default(),
                        cover: f.card.cover,
                        link: Url::parse(&f.card.target.address())
                            .ok()
                            .map(LinkTarget::Page),
                        action: Some(FavoriteEntryTarget::Pgc {
                            season: f.id,
                            status: f.status,
                        }),
                    })
                    .collect();
                Ok(FavoriteEntryPage {
                    items,
                    has_more: follows.has_next,
                })
            }
            _ => Ok(FavoriteEntryPage {
                items: Vec::new(),
                has_more: false,
            }),
        }
    }

    fn remove_favorite_entry(
        &self,
        account: &VideoAccount<'_>,
        entry: FavoriteEntryTarget,
    ) -> Result<(), RequestError> {
        match entry {
            FavoriteEntryTarget::Pgc { season, status } => {
                self.set_season_follow(season, status, FollowStatus::Unfollowed, account)
            }
            _ => Err(unsupported("移除该类型收藏项")),
        }
    }

    fn delete_notes(
        &self,
        _account: &VideoAccount<'_>,
        _kind: NoteKind,
        _ids: &[NonZeroU64],
    ) -> Result<(), RequestError> {
        Err(unsupported("删除笔记"))
    }
}

impl Library for LiveRemote {
    fn content_list(
        &self,
        list: List<'_>,
        keyword: &str,
        cursor: Option<&ListCursor>,
        cookie: &HeaderValue,
    ) -> Result<ListPage, RequestError> {
        match list {
            List::WatchLater(query) => {
                let pn = match cursor {
                    Some(ListCursor::Page(p)) => p.get(),
                    _ => 1,
                };
                let kw: String =
                    url::form_urlencoded::byte_serialize(keyword.trim().as_bytes()).collect();
                let asc = matches!(query.order, app_core::list::AddedOrder::Oldest);
                let viewed = match query.filter {
                    app_core::list::WatchLaterFilter::All => 0,
                    app_core::list::WatchLaterFilter::Unfinished => 2,
                };
                let path = format!(
                    "/x/v2/history/toview/web?ps=20&pn={pn}&key={kw}&viewed={viewed}&asc={asc}"
                );
                let (data, _) =
                    call_bili_json(&self.api_base, "api", "GET", &path, Some(cookie), None, false)?;
                let items: Vec<ListItem> = data
                    .get("list")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| {
                                let aid = v
                                    .get("aid")
                                    .and_then(parse_u64_field)
                                    .and_then(NonZeroU64::new)?;
                                let bvid = v
                                    .get("bvid")
                                    .and_then(Value::as_str)
                                    .and_then(Bvid::parse)
                                    .or_else(|| Bvid::from_aid(aid))?;
                                let progress_sec =
                                    v.get("progress").and_then(Value::as_i64).unwrap_or(0);
                                let progress = if progress_sec < 0 {
                                    Some(Progress::Completed)
                                } else if progress_sec > 0 {
                                    Some(Progress::Elapsed(Duration::from_secs(
                                        u64::try_from(progress_sec).unwrap_or(0),
                                    )))
                                } else {
                                    None
                                };
                                Some(ListItem {
                                    title: v.get("title")?.as_str()?.to_owned(),
                                    subtitle: v
                                        .get("owner")
                                        .and_then(|o| o.get("name"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned(),
                                    owner_id: v
                                        .get("owner")
                                        .and_then(|o| o.get("mid"))
                                        .and_then(parse_u64_field)
                                        .and_then(NonZeroU64::new),
                                    cover: v
                                        .get("pic")
                                        .and_then(Value::as_str)
                                        .and_then(|u| proxy_image_url(&self.media_base, u)),
                                    target: Some(LinkTarget::Video(VideoLink {
                                        id: VideoId::Bv(bvid),
                                        part: None,
                                        start: None,
                                    })),
                                    key: Some(ListKey::WatchLater(aid)),
                                    progress,
                                    duration: v
                                        .get("duration")
                                        .and_then(Value::as_u64)
                                        .map(Duration::from_secs),
                                    viewed_at: v
                                        .get("add_at")
                                        .and_then(Value::as_i64)
                                        .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)),
                                    is_live: None,
                                    queueable: true,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let count = data.get("count").and_then(Value::as_u64).unwrap_or(0);
                let next = (u64::from(pn).saturating_mul(20) < count && !items.is_empty())
                    .then(|| NonZeroU32::new(pn + 1).map(ListCursor::Page))
                    .flatten();
                Ok(ListPage {
                    items,
                    next,
                    categories: None,
                })
            }
            List::History(category) => {
                let mut path = if !keyword.trim().is_empty() {
                    let pn = match cursor {
                        Some(ListCursor::Page(p)) => p.get(),
                        _ => 1,
                    };
                    let kw: String =
                        url::form_urlencoded::byte_serialize(keyword.trim().as_bytes()).collect();
                    format!("/x/web-interface/history/search?pn={pn}&keyword={kw}&business=all")
                } else {
                    let mut p = String::from("/x/web-interface/history/cursor?ps=20");
                    if let Some(cat) = category {
                        p.push_str("&type=");
                        p.push_str(&cat.kind);
                    }
                    if let Some(ListCursor::History(pos)) = cursor {
                        p.push_str(&format!(
                            "&max={}&view_at={}",
                            pos.item_id, pos.viewed_at
                        ));
                    }
                    p
                };
                let (data, _) =
                    call_bili_json(&self.api_base, "api", "GET", &path, Some(cookie), None, false)?;
                let categories = data.get("tab").and_then(Value::as_array).map(|tabs| {
                    tabs.iter()
                        .filter_map(|t| {
                            Some(HistoryCategory {
                                kind: t.get("type")?.as_str()?.to_owned(),
                                name: t.get("name")?.as_str()?.to_owned(),
                            })
                        })
                        .collect()
                });
                let items: Vec<ListItem> = data
                    .get("list")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|row| {
                                let hist = row.get("history")?;
                                let business = hist
                                    .get("business")
                                    .and_then(Value::as_str)
                                    .unwrap_or("archive")
                                    .to_owned();
                                let oid = hist
                                    .get("oid")
                                    .and_then(parse_u64_field)
                                    .and_then(NonZeroU64::new)?;
                                let target = match business.as_str() {
                                    "archive" => hist
                                        .get("bvid")
                                        .and_then(Value::as_str)
                                        .and_then(Bvid::parse)
                                        .or_else(|| Bvid::from_aid(oid))
                                        .map(|b| {
                                            LinkTarget::Video(VideoLink {
                                                id: VideoId::Bv(b),
                                                part: None,
                                                start: None,
                                            })
                                        }),
                                    "pgc" => hist
                                        .get("epid")
                                        .and_then(parse_u64_field)
                                        .and_then(NonZeroU64::new)
                                        .map(SeasonLink::Episode)
                                        .or(Some(SeasonLink::Season(oid)))
                                        .and_then(|link| Url::parse(&link.address()).ok())
                                        .map(LinkTarget::Page),
                                    "live" => Url::parse(&format!("https://live.bilibili.com/{oid}"))
                                        .ok()
                                        .map(LinkTarget::Page),
                                    "article" => Some(LinkTarget::Page(ArticleSource::Read(oid).url())),
                                    _ => None,
                                };
                                let progress_sec =
                                    row.get("progress").and_then(Value::as_i64).unwrap_or(0);
                                let progress = if progress_sec < 0 {
                                    Some(Progress::Completed)
                                } else if progress_sec > 0 {
                                    Some(Progress::Elapsed(Duration::from_secs(
                                        u64::try_from(progress_sec).unwrap_or(0),
                                    )))
                                } else {
                                    None
                                };
                                Some(ListItem {
                                    title: row.get("title")?.as_str()?.to_owned(),
                                    subtitle: row
                                        .get("author_name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned(),
                                    owner_id: row
                                        .get("author_mid")
                                        .and_then(parse_u64_field)
                                        .and_then(NonZeroU64::new),
                                    cover: row
                                        .get("cover")
                                        .and_then(Value::as_str)
                                        .and_then(|u| proxy_image_url(&self.media_base, u)),
                                    target,
                                    key: Some(ListKey::History(HistoryKey {
                                        business: business.clone(),
                                        kid: oid,
                                    })),
                                    progress,
                                    duration: row
                                        .get("duration")
                                        .and_then(Value::as_u64)
                                        .map(Duration::from_secs),
                                    viewed_at: row
                                        .get("view_at")
                                        .and_then(Value::as_i64)
                                        .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)),
                                    is_live: (business == "live")
                                        .then(|| row.get("live_status").and_then(Value::as_u64) == Some(1)),
                                    queueable: business == "archive",
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let next = if !keyword.trim().is_empty() {
                    let has_more = data.get("has_more").and_then(Value::as_bool).unwrap_or(false);
                    let pn = match cursor {
                        Some(ListCursor::Page(p)) => p.get(),
                        _ => 1,
                    };
                    has_more
                        .then(|| NonZeroU32::new(pn + 1).map(ListCursor::Page))
                        .flatten()
                } else {
                    data.get("cursor").and_then(|c| {
                        let view_at = c
                            .get("view_at")
                            .and_then(parse_u64_field)
                            .and_then(NonZeroU64::new)?;
                        let max = c.get("max").and_then(parse_u64_field).unwrap_or(0);
                        let biz = match c.get("business").and_then(Value::as_str) {
                            Some("archive") => Some(HistoryBusiness::Video),
                            Some("pgc") => Some(HistoryBusiness::Season),
                            Some("live") => Some(HistoryBusiness::Live),
                            Some("article") => Some(HistoryBusiness::Article),
                            Some("article-list") => Some(HistoryBusiness::ArticleSeries),
                            _ => None,
                        };
                        (!items.is_empty()).then_some(ListCursor::History(HistoryPosition {
                            item_id: max,
                            viewed_at: view_at,
                            business: biz,
                        }))
                    })
                };
                path.clear();
                Ok(ListPage {
                    items,
                    next,
                    categories,
                })
            }
        }
    }

    fn history_paused(&self, cookie: &HeaderValue) -> Result<bool, RequestError> {
        let (data, _) = call_bili_json(
            &self.api_base,
            "api",
            "GET",
            "/x/v2/history/shadow?jsonp=jsonp",
            Some(cookie),
            None,
            false,
        )?;
        Ok(data.as_bool().unwrap_or(false))
    }

    fn set_history_paused(
        &self,
        cookie: &HeaderValue,
        csrf: &str,
        paused: bool,
    ) -> Result<(), RequestError> {
        let body = format!("switch={paused}&jsonp=jsonp&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v2/history/shadow/set",
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn delete_history(
        &self,
        cookie: &HeaderValue,
        csrf: &str,
        keys: &[HistoryKey],
    ) -> Result<(), RequestError> {
        for key in keys {
            let kid = format!("{}_{}", key.business, key.kid);
            let body = format!("kid={kid}&jsonp=jsonp&csrf={csrf}");
            call_bili_json(
                &self.api_base,
                "api",
                "POST",
                "/x/v2/history/delete",
                Some(cookie),
                Some(&body),
                false,
            )?;
        }
        Ok(())
    }

    fn clear_history(&self, cookie: &HeaderValue, csrf: &str) -> Result<(), RequestError> {
        let body = format!("jsonp=jsonp&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v2/history/clear",
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn watch_later_contains(
        &self,
        cookie: &HeaderValue,
        aid: NonZeroU64,
    ) -> Result<bool, RequestError> {
        let page = self.content_list(
            List::WatchLater(Default::default()),
            "",
            None,
            cookie,
        )?;
        Ok(page
            .items
            .iter()
            .any(|item| item.key == Some(ListKey::WatchLater(aid))))
    }

    fn delete_watch_later(
        &self,
        cookie: &HeaderValue,
        csrf: &str,
        aids: &[NonZeroU64],
    ) -> Result<(), RequestError> {
        let joined = aids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let body = format!("resources={joined}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v2/history/toview/v2/dels",
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn clear_watch_later(
        &self,
        cookie: &HeaderValue,
        csrf: &str,
        cleanup: WatchLaterCleanup,
    ) -> Result<(), RequestError> {
        let clean_type = match cleanup {
            WatchLaterCleanup::Invalid => 1,
            WatchLaterCleanup::Completed => 2,
            WatchLaterCleanup::All => 0,
        };
        let body = format!("clean_type={clean_type}&csrf={csrf}");
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            "/x/v2/history/toview/clear",
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn transfer_watch_later(
        &self,
        cookie: &HeaderValue,
        csrf: &str,
        aids: &[NonZeroU64],
        destination: NonZeroU64,
        transfer: WatchLaterTransfer,
        uid: NonZeroU64,
    ) -> Result<(), RequestError> {
        let res = aids
            .iter()
            .map(|a| format!("{a}:2"))
            .collect::<Vec<_>>()
            .join(",");
        let path = match transfer {
            WatchLaterTransfer::Copy => "/x/v2/history/toview/copy",
            WatchLaterTransfer::Move => "/x/v2/history/toview/move",
        };
        let body = format!(
            "tar_media_id={destination}&mid={uid}&resources={res}&platform=web&csrf={csrf}"
        );
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            path,
            Some(cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }
}

impl SeasonCatalog for LiveRemote {
    fn season(
        &self,
        link: SeasonLink,
        cookie: Option<&HeaderValue>,
    ) -> Result<Season, RequestError> {
        let path = match link {
            SeasonLink::Season(id) => format!("/pgc/view/web/season?season_id={id}"),
            SeasonLink::Episode(id) => format!("/pgc/view/web/season?ep_id={id}"),
            SeasonLink::Media(id) => {
                let (mdata, _) = call_bili_json(
                    &self.api_base,
                    "api",
                    "GET",
                    &format!("/pgc/review/user?media_id={id}"),
                    cookie,
                    None,
                    false,
                )?;
                let sid = mdata
                    .get("media")
                    .and_then(|m| m.get("season_id"))
                    .and_then(parse_u64_field)
                    .and_then(NonZeroU64::new)
                    .ok_or_else(|| RequestError::Unavailable(String::from("未找到对应番剧。")))?;
                format!("/pgc/view/web/season?season_id={sid}")
            }
            SeasonLink::Course(_) | SeasonLink::Lesson(_) => {
                return Err(unsupported("课堂课程详情"));
            }
        };
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let id = data
            .get("season_id")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .ok_or_else(|| RequestError::InvalidResponse(String::from("缺少剧集 season_id。")))?;
        let raw_type = data.get("type").and_then(Value::as_u64).unwrap_or(1);
        let kind = match raw_type {
            1 | 4 => SeasonKind::Anime,
            _ => SeasonKind::Film,
        };
        let parse_ep = |e: &Value| -> Option<SeasonEpisode> {
            let eid = e
                .get("id")
                .or_else(|| e.get("ep_id"))
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new)?;
            let short = e.get("title").and_then(Value::as_str).unwrap_or("");
            let long = e.get("long_title").and_then(Value::as_str).unwrap_or("");
            let title = if long.is_empty() {
                short.to_owned()
            } else if short.is_empty() {
                long.to_owned()
            } else {
                format!("{short} {long}")
            };
            Some(SeasonEpisode {
                id: eid,
                title,
                cover: e
                    .get("cover")
                    .and_then(Value::as_str)
                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                badge: e
                    .get("badge")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                restriction: None,
                preview: None,
                aid: e.get("aid").and_then(parse_u64_field).and_then(NonZeroU64::new),
                bvid: e.get("bvid").and_then(Value::as_str).and_then(Bvid::parse),
                cid: e.get("cid").and_then(parse_u64_field).and_then(NonZeroU64::new),
                duration_ms: e.get("duration").and_then(Value::as_u64).unwrap_or(0),
            })
        };

        let mut sections = Vec::new();
        if let Some(eps) = data.get("episodes").and_then(Value::as_array) {
            let episodes: Vec<SeasonEpisode> = eps.iter().filter_map(parse_ep).collect();
            if !episodes.is_empty() {
                sections.push(EpisodeSection {
                    title: String::from("正片"),
                    episodes,
                });
            }
        }
        if let Some(secs) = data.get("section").and_then(Value::as_array) {
            for sec in secs {
                let episodes: Vec<SeasonEpisode> = sec
                    .get("episodes")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(parse_ep).collect())
                    .unwrap_or_default();
                if !episodes.is_empty() {
                    sections.push(EpisodeSection {
                        title: sec
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("花絮")
                            .to_owned(),
                        episodes,
                    });
                }
            }
        }
        let selected = match link {
            SeasonLink::Episode(target_ep) => sections.iter().enumerate().find_map(|(si, sec)| {
                sec.episodes
                    .iter()
                    .position(|e| e.id == target_ep)
                    .map(|ei| (si, ei))
            }),
            _ => (!sections.is_empty()).then_some((0, 0)),
        };
        let rating = data.get("rating").and_then(|r| {
            Some(Rating {
                score: r.get("score")?.as_f64()? as f32,
                count: r.get("count").and_then(Value::as_u64),
            })
        });
        let seasons = data
            .get("seasons")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        Some(SeasonChoice {
                            progress: None,
                            id: s
                                .get("season_id")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?,
                            title: s
                                .get("season_title")
                                .or_else(|| s.get("title"))
                                .and_then(Value::as_str)?
                                .to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(Season {
            id,
            kind,
            category: u8::try_from(raw_type).ok().and_then(NonZeroU8::new),
            media_id: data
                .get("media_id")
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new),
            title: data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("番剧")
                .to_owned(),
            subtitle: data
                .get("subtitle")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            description: data
                .get("evaluate")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            cover: data
                .get("cover")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            areas: data
                .get("areas")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("name").and_then(Value::as_str).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            styles: data
                .get("styles")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            rating,
            stats: SeasonStats {
                views: data
                    .get("stat")
                    .and_then(|s| s.get("views"))
                    .and_then(Value::as_u64),
                danmakus: data
                    .get("stat")
                    .and_then(|s| s.get("danmakus"))
                    .and_then(Value::as_u64),
                follow_text: data
                    .get("stat")
                    .and_then(|s| s.get("follow_text"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            },
            update: data
                .get("new_ep")
                .and_then(|n| n.get("desc"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            published: data
                .get("publish")
                .and_then(|p| p.get("pub_time_show"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            seasons,
            sections,
            selected,
            resume: None,
            viewing: SeasonViewing {
                history: EpisodeHistory::default(),
                earlier_season: false,
                start: None,
            },
            owner: None,
        })
    }

    fn related_seasons(
        &self,
        season_id: NonZeroU64,
        cookie: Option<&HeaderValue>,
    ) -> Result<Vec<RelatedSeason>, RequestError> {
        let path = format!("/pgc/season/web/related/recommend?season_id={season_id}");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        Ok(data
            .get("season")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        Some(RelatedSeason {
                            season_id: s
                                .get("season_id")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)?,
                            title: s.get("title")?.as_str()?.to_owned(),
                            cover: s
                                .get("cover")
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            rating_score: s
                                .get("rating")
                                .and_then(|r| r.get("score"))
                                .and_then(Value::as_f64)
                                .map(|v| v as f32),
                            badge: s
                                .get("badge")
                                .and_then(Value::as_str)
                                .filter(|b| !b.is_empty())
                                .map(str::to_owned),
                            subtitle: s
                                .get("new_ep")
                                .and_then(|n| n.get("index_show"))
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            stat: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl Seasons for LiveRemote {
    fn season_follow(
        &self,
        season: NonZeroU64,
        account: &VideoAccount<'_>,
    ) -> Result<FollowStatus, RequestError> {
        let path = format!("/pgc/view/web/season/user/status?season_id={season}");
        let (data, _) = call_bili_json(
            &self.api_base,
            "api",
            "GET",
            &path,
            Some(account.cookie),
            None,
            false,
        )?;
        if data.get("follow").and_then(Value::as_u64) != Some(1) {
            return Ok(FollowStatus::Unfollowed);
        }
        Ok(match data.get("follow_status").and_then(Value::as_u64) {
            Some(1) => FollowStatus::Plan,
            Some(3) => FollowStatus::Finished,
            _ => FollowStatus::Watching,
        })
    }

    fn set_season_follow(
        &self,
        season: NonZeroU64,
        previous: FollowStatus,
        next: FollowStatus,
        account: &VideoAccount<'_>,
    ) -> Result<(), RequestError> {
        let csrf = account.csrf()?;
        let (path, body) = match (previous, next) {
            (_, FollowStatus::Unfollowed) => (
                "/pgc/web/follow/del",
                format!("season_id={season}&csrf={csrf}"),
            ),
            (FollowStatus::Unfollowed, _) => (
                "/pgc/web/follow/add",
                format!("season_id={season}&csrf={csrf}"),
            ),
            (_, status) => {
                let code = match status {
                    FollowStatus::Plan => 1,
                    FollowStatus::Watching => 2,
                    FollowStatus::Finished => 3,
                    FollowStatus::Unfollowed => 0,
                };
                (
                    "/pgc/web/follow/status/update",
                    format!("season_id={season}&status={code}&csrf={csrf}"),
                )
            }
        };
        call_bili_json(
            &self.api_base,
            "api",
            "POST",
            path,
            Some(account.cookie),
            Some(&body),
            false,
        )
        .map(|_| ())
    }

    fn season_episode_relation(
        &self,
        episode: NonZeroU64,
        account: &VideoAccount<'_>,
    ) -> Result<Relation, RequestError> {
        let path = format!("/pgc/season/episode/community?ep_id={episode}");
        let (data, _) = call_bili_json(
            &self.api_base,
            "api",
            "GET",
            &path,
            Some(account.cookie),
            None,
            false,
        )?;
        Ok(Relation {
            vote: if data.get("like").and_then(Value::as_u64) == Some(1) {
                VideoVote::Like
            } else {
                VideoVote::None
            },
            coins: u8::try_from(data.get("coin_number").and_then(Value::as_u64).unwrap_or(0))
                .unwrap_or(0),
            favorited: data.get("favorite").and_then(Value::as_u64) == Some(1),
            season_favored: None,
        })
    }

    fn triple_season_episode(
        &self,
        _episode: NonZeroU64,
        _account: &VideoAccount<'_>,
    ) -> Result<TripleOutcome, RequestError> {
        Err(unsupported("番剧分集一键三连"))
    }
}

impl SeasonDirectory for LiveRemote {
    fn pgc_recommendations(
        &self,
        kind: BrowseKind,
        page: NonZeroU32,
        cookie: Option<&HeaderValue>,
    ) -> Result<CardPage, RequestError> {
        let season_type = match kind {
            BrowseKind::Anime => 1,
            BrowseKind::Film => 2,
        };
        let path = format!(
            "/pgc/season/index/result?st={season_type}&order=3&season_version=-1&spoken_language_type=-1&area=-1&is_finish=-1&copyright=-1&season_status=-1&season_month=-1&year=-1&style_id=-1&sort=0&page={page}&season_type={season_type}&pagesize=20&type=1"
        );
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let cards = data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|s| self.parse_pgc_card(s)).collect())
            .unwrap_or_default();
        Ok(CardPage {
            cards,
            has_next: data.get("has_next").and_then(Value::as_u64) == Some(1),
        })
    }

    fn pgc_watch_page(
        &self,
        after: Option<HistoryPosition>,
        cookie: &HeaderValue,
    ) -> Result<PgcWatchPage, RequestError> {
        let path = build_history_cursor_path("archive", after, 30);
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            Some(cookie),
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        let scanned = data
            .get("list")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let parsed = parse_recent_watch_page(&data, after);
        Ok(PgcWatchPage {
            scanned,
            items: parsed.entries.seasons,
            next: parsed.next,
        })
    }

    fn pgc_index_filters(
        &self,
        category: IndexCategory,
        cookie: Option<&HeaderValue>,
    ) -> Result<IndexFilters, RequestError> {
        let st = match category {
            IndexCategory::Anime => 1,
            IndexCategory::Film(FilmCategory::Movie) => 2,
            IndexCategory::Film(FilmCategory::Documentary) => 3,
            IndexCategory::Film(FilmCategory::Series) => 5,
            IndexCategory::Film(FilmCategory::Variety) => 7,
            IndexCategory::Film(FilmCategory::All) => 2,
        };
        let path = format!("/pgc/season/index/condition?season_type={st}&type=1");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let mut groups = Vec::new();
        if let Some(orders) = data.get("order").and_then(Value::as_array) {
            let opts: Vec<IndexOption> = orders
                .iter()
                .filter_map(|o| {
                    Some(IndexOption {
                        name: o.get("name")?.as_str()?.to_owned(),
                        keyword: o.get("field")?.as_str()?.to_owned(),
                        sort: o.get("sort").and_then(Value::as_str).map(str::to_owned),
                    })
                })
                .collect();
            if let Some(g) = IndexGroup::new(String::from("排序"), IndexField::Order, opts) {
                groups.push(g);
            }
        }
        if let Some(filters) = data.get("filter").and_then(Value::as_array) {
            for f in filters {
                let Some(name) = f.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let Some(field_str) = f.get("field").and_then(Value::as_str) else {
                    continue;
                };
                let field = match field_str {
                    "area" => IndexField::Region,
                    "style_id" => IndexField::Style,
                    "year" => IndexField::Year,
                    "release_date" => IndexField::ReleaseDate,
                    "season_status" | "is_finish" => IndexField::Status,
                    "season_version" => IndexField::Version,
                    other => IndexField::Filter(other.to_owned()),
                };
                let opts: Vec<IndexOption> = f
                    .get("values")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| {
                                Some(IndexOption {
                                    name: v.get("name")?.as_str()?.to_owned(),
                                    keyword: v.get("keyword")?.as_str()?.to_owned(),
                                    sort: None,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(g) = IndexGroup::new(name.to_owned(), field, opts) {
                    groups.push(g);
                }
            }
        }
        Ok(IndexFilters(groups))
    }

    fn pgc_index_page(
        &self,
        category: IndexCategory,
        filters: &IndexFilters,
        page: NonZeroU32,
        cookie: Option<&HeaderValue>,
    ) -> Result<CardPage, RequestError> {
        let st = match category {
            IndexCategory::Anime => 1,
            IndexCategory::Film(FilmCategory::Movie) => 2,
            IndexCategory::Film(FilmCategory::Documentary) => 3,
            IndexCategory::Film(FilmCategory::Series) => 5,
            IndexCategory::Film(FilmCategory::Variety) => 7,
            IndexCategory::Film(FilmCategory::All) => 2,
        };
        let mut params = vec![
            (String::from("st"), st.to_string()),
            (String::from("season_type"), st.to_string()),
            (String::from("type"), String::from("1")),
            (String::from("page"), page.to_string()),
            (String::from("pagesize"), String::from("20")),
        ];
        for group in &filters.0 {
            let opt = group.selected_option();
            let key = match group.field() {
                IndexField::Order => "order",
                IndexField::Region => "area",
                IndexField::Style => "style_id",
                IndexField::Year => "year",
                IndexField::ReleaseDate => "release_date",
                IndexField::Status => "season_status",
                IndexField::Version => "season_version",
                IndexField::Filter(raw) => raw.as_str(),
            };
            params.push((key.to_owned(), opt.keyword.clone()));
            if let Some(sort) = &opt.sort {
                params.push((String::from("sort"), sort.clone()));
            }
        }
        let query = params
            .into_iter()
            .map(|(k, v)| {
                let enc: String = url::form_urlencoded::byte_serialize(v.as_bytes()).collect();
                format!("{k}={enc}")
            })
            .collect::<Vec<_>>()
            .join("&");
        let path = format!("/pgc/season/index/result?{query}");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let cards = data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|s| self.parse_pgc_card(s)).collect())
            .unwrap_or_default();
        Ok(CardPage {
            cards,
            has_next: data.get("has_next").and_then(Value::as_u64) == Some(1),
        })
    }

    fn pgc_follows(
        &self,
        kind: BrowseKind,
        page: u64,
        uid: NonZeroU64,
        cookie: &HeaderValue,
        status: Option<FollowStatus>,
    ) -> Result<FollowPage, RequestError> {
        let pn = page.max(1);
        let type_code = match kind {
            BrowseKind::Anime => 1,
            BrowseKind::Film => 2,
        };
        let status_code = match status {
            Some(FollowStatus::Plan) => 1,
            Some(FollowStatus::Watching) => 2,
            Some(FollowStatus::Finished) => 3,
            _ => 0,
        };
        let path = format!(
            "/x/space/bangumi/follow/list?type={type_code}&follow_status={status_code}&pn={pn}&ps=15&vmid={uid}"
        );
        let (data, _) =
            call_bili_json(&self.api_base, "api", "GET", &path, Some(cookie), None, false)?;
        let items: Vec<FollowedSeason> = data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        let card = self.parse_pgc_card(s)?;
                        let id = card.season_id?;
                        let st = match s.get("follow_status").and_then(Value::as_u64) {
                            Some(1) => FollowStatus::Plan,
                            Some(3) => FollowStatus::Finished,
                            _ => FollowStatus::Watching,
                        };
                        Some(FollowedSeason {
                            id,
                            card,
                            status: st,
                            total: s
                                .get("total_count")
                                .and_then(Value::as_u64)
                                .and_then(|n| u32::try_from(n).ok())
                                .and_then(NonZeroU32::new),
                            latest: None,
                            ongoing: s.get("is_finish").and_then(Value::as_u64) == Some(0),
                            unread: false,
                            updated_at: None,
                            position: None,
                            watch: None,
                            meta: None,
                            progress_text: s
                                .get("progress")
                                .and_then(Value::as_str)
                                .filter(|p| !p.is_empty())
                                .map(str::to_owned),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let total = data.get("total").and_then(Value::as_u64);
        let has_next = total.is_some_and(|t| pn.saturating_mul(15) < t);
        Ok(FollowPage {
            items,
            has_next,
            total,
        })
    }
}

impl Reviews for LiveRemote {
    fn pgc_reviews(
        &self,
        media_id: NonZeroU64,
        kind: ReviewKind,
        sort: ReviewSort,
        _cursor: Option<&ReviewCursor>,
        cookie: Option<&HeaderValue>,
    ) -> Result<ReviewPage, RequestError> {
        let endpoint = match kind {
            ReviewKind::Short => "/pgc/review/short/list",
            ReviewKind::Long => "/pgc/review/long/list",
        };
        let sort_code = match sort {
            ReviewSort::Default => 0,
            ReviewSort::Newest => 1,
        };
        let path = format!("{endpoint}?media_id={media_id}&ps=20&sort={sort_code}");
        let (data, _) = call_bili_json(&self.api_base, "api", "GET", &path, cookie, None, false)?;
        let items: Vec<Review> = data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|r| {
                        let author = r.get("author");
                        let score = r.get("score").and_then(Value::as_u64).and_then(|s| match s {
                            1..=2 => Some(ReviewScore::One),
                            3..=4 => Some(ReviewScore::Two),
                            5..=6 => Some(ReviewScore::Three),
                            7..=8 => Some(ReviewScore::Four),
                            9..=10 => Some(ReviewScore::Five),
                            _ => None,
                        });
                        Review {
                            id: None,
                            author_id: author
                                .and_then(|a| a.get("mid"))
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new),
                            author: author
                                .and_then(|a| a.get("uname"))
                                .and_then(Value::as_str)
                                .unwrap_or("用户")
                                .to_owned(),
                            avatar: author
                                .and_then(|a| a.get("avatar"))
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            likes: r
                                .get("stat")
                                .and_then(|s| s.get("likes"))
                                .and_then(Value::as_u64),
                            title: r
                                .get("title")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned),
                            content: r
                                .get("content")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            date: r
                                .get("ctime")
                                .and_then(Value::as_i64)
                                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
                                .map(|dt| dt.format("%Y-%m-%d").to_string()),
                            score,
                            article: r
                                .get("article_id")
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new)
                                .map(ArticleSource::Read),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(ReviewPage {
            items,
            next: None,
            total: data.get("total").and_then(Value::as_u64),
        })
    }

    fn own_pgc_short_review(
        &self,
        _media_id: NonZeroU64,
        _cookie: &HeaderValue,
    ) -> Result<Option<OwnShortReview>, RequestError> {
        Ok(None)
    }

    fn submit_pgc_short_review(
        &self,
        _media_id: NonZeroU64,
        _action: ShortReviewAction,
        _score: ReviewScore,
        _content: String,
        _cookie: &HeaderValue,
        _csrf: &str,
    ) -> Result<Option<OwnShortReview>, RequestError> {
        Err(unsupported("发表番剧短评"))
    }
}

impl LiveEvents for LiveRemote {
    fn live_events(
        &self,
        room: NonZeroU64,
        user: Option<NonZeroU64>,
        cookie: Option<HeaderValue>,
    ) -> async_channel::Receiver<Events> {
        let eff = self.effective_cookie("live", "/xlive/web-room/v1/index/getDanmuInfo", cookie.as_ref());
        start_live_events(self.api_base.clone(), room, user, eff)
    }
}

const COMPLETED_REPORT_SECONDS: i64 = -1;
const COMPLETED_PLAYER_MILLIS: i64 = COMPLETED_REPORT_SECONDS * 1000;

fn parse_wire_progress(raw: Option<i64>) -> Option<Progress> {
    match raw? {
        -1 => Some(Progress::Completed),
        secs => u64::try_from(secs)
            .ok()
            .map(|s| Progress::Elapsed(Duration::from_secs(s))),
    }
}

fn parse_episode_number_prefix(text: &str) -> Option<NonZeroU32> {
    let stripped = text.trim().strip_prefix('第')?;
    let digits: String = stripped
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<u32>().ok().and_then(NonZeroU32::new)
}

fn build_history_cursor_path(
    category: &str,
    after: Option<HistoryPosition>,
    page_size: u64,
) -> String {
    let max = after.map_or(0, |p| p.item_id);
    let view_at = after.map_or(0, |p| p.viewed_at.get());
    let business = match after.and_then(|p| p.business) {
        Some(HistoryBusiness::Video) => "archive",
        Some(HistoryBusiness::Season) => "pgc",
        Some(HistoryBusiness::Live) => "live",
        Some(HistoryBusiness::Article) => "article",
        Some(HistoryBusiness::ArticleSeries) => "article-list",
        None => "",
    };
    format!(
        "/x/web-interface/history/cursor?type={category}&ps={page_size}&max={max}&view_at={view_at}&business={business}"
    )
}

fn parse_recent_watch_page(data: &Value, after: Option<HistoryPosition>) -> RecentWatchPage {
    let mut entries = RecentWatches::default();
    let list = data.get("list").and_then(Value::as_array);
    if let Some(rows) = list {
        for row in rows {
            let Some(hist) = row.get("history") else {
                continue;
            };
            let biz = hist
                .get("business")
                .and_then(Value::as_str)
                .unwrap_or("archive");
            let viewed = row
                .get("view_at")
                .and_then(parse_u64_field)
                .and_then(NonZeroU64::new)
                .and_then(|s| i64::try_from(s.get()).ok())
                .and_then(|s| DateTime::<Utc>::from_timestamp(s, 0));
            let Some(watched_at) = viewed else {
                continue;
            };
            if biz == "pgc" {
                let season = row
                    .get("kid")
                    .and_then(parse_u64_field)
                    .and_then(NonZeroU64::new)
                    .or_else(|| {
                        let uri = row.get("uri").and_then(Value::as_str)?;
                        let parsed = Url::parse(uri).ok()?;
                        match SeasonLink::from_url(&parsed)? {
                            SeasonLink::Season(sid) => Some(sid),
                            _ => None,
                        }
                    });
                let episode = hist
                    .get("epid")
                    .and_then(parse_u64_field)
                    .and_then(NonZeroU64::new);
                if let (Some(season), Some(episode)) = (season, episode) {
                    entries.seasons.push(PgcWatch {
                        season,
                        episode,
                        number: row
                            .get("show_title")
                            .and_then(Value::as_str)
                            .and_then(parse_episode_number_prefix),
                        viewed_at: watched_at,
                        progress: parse_wire_progress(row.get("progress").and_then(Value::as_i64)),
                        duration: row
                            .get("duration")
                            .and_then(parse_u64_field)
                            .map(Duration::from_secs),
                    });
                }
            } else if biz == "archive" || biz.is_empty() {
                let bvid = hist
                    .get("bvid")
                    .and_then(Value::as_str)
                    .and_then(Bvid::parse)
                    .or_else(|| {
                        hist.get("oid")
                            .and_then(parse_u64_field)
                            .and_then(NonZeroU64::new)
                            .and_then(Bvid::from_aid)
                    });
                let progress = match parse_wire_progress(row.get("progress").and_then(Value::as_i64))
                {
                    Some(Progress::Completed) => Some(WatchProgress::Completed),
                    Some(Progress::Elapsed(t)) if !t.is_zero() => Some(WatchProgress::At(t)),
                    _ => None,
                };
                if let (Some(bvid), Some(progress)) = (bvid, progress) {
                    entries.videos.push(RemotePlaybackActivity {
                        bvid,
                        part: hist
                            .get("page")
                            .and_then(parse_u64_field)
                            .and_then(|p| u32::try_from(p).ok())
                            .and_then(NonZeroU32::new),
                        cid: hist
                            .get("cid")
                            .and_then(parse_u64_field)
                            .and_then(NonZeroU64::new),
                        watched_at,
                        progress,
                    });
                }
            }
        }
    }

    let has_more = data
        .get("has_more")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| list.is_some_and(|rows| !rows.is_empty()));
    let next = if has_more && let Some(rows) = list && let Some(last) = rows.last() {
        let cursor = data.get("cursor");
        let last_hist = last.get("history");
        let item_id = cursor
            .and_then(|c| c.get("max"))
            .and_then(parse_u64_field)
            .or_else(|| {
                last.get("kid")
                    .or_else(|| last_hist.and_then(|h| h.get("oid")))
                    .and_then(parse_u64_field)
            });
        let viewed_at = cursor
            .and_then(|c| c.get("view_at"))
            .and_then(parse_u64_field)
            .or_else(|| last.get("view_at").and_then(parse_u64_field))
            .and_then(NonZeroU64::new);
        let biz_str = cursor
            .and_then(|c| c.get("business"))
            .and_then(Value::as_str)
            .or_else(|| last_hist.and_then(|h| h.get("business")).and_then(Value::as_str));
        let business = match biz_str {
            Some("archive") => Some(HistoryBusiness::Video),
            Some("pgc") => Some(HistoryBusiness::Season),
            Some("live") => Some(HistoryBusiness::Live),
            Some("article") => Some(HistoryBusiness::Article),
            Some("article-list") => Some(HistoryBusiness::ArticleSeries),
            _ => None,
        };
        match (item_id, viewed_at) {
            (Some(item_id), Some(viewed_at)) => {
                let pos = HistoryPosition {
                    item_id,
                    viewed_at,
                    business,
                };
                (Some(pos) != after).then_some(pos)
            }
            _ => None,
        }
    } else {
        None
    };

    RecentWatchPage { entries, next }
}

#[derive(Deserialize)]
struct WireWatchPoint {
    cid: NonZeroU64,
    login_mid: u64,
    last_play_cid: Option<u64>,
    last_play_time: Option<i64>,
}

impl WireWatchPoint {
    fn into_point(
        self,
        uid: NonZeroU64,
        requested_cid: NonZeroU64,
    ) -> Result<Option<WatchPoint>, RequestError> {
        if self.login_mid == 0 {
            return Err(RequestError::SignIn(String::from("观看记录账号的登录已失效。")));
        }
        if self.cid != requested_cid || self.login_mid != uid.get() {
            return Err(RequestError::InvalidResponse(String::from(
                "哔哩哔哩返回的播放进度与请求的账号或分 P 不符。",
            )));
        }
        let Some(cid) = self.last_play_cid.and_then(NonZeroU64::new) else {
            return Ok(None);
        };
        let progress = match self.last_play_time {
            Some(COMPLETED_PLAYER_MILLIS) => WatchProgress::Completed,
            Some(time) if time >= 0 => {
                WatchProgress::At(Duration::from_millis(u64::try_from(time).unwrap_or(0)))
            }
            _ => return Ok(None),
        };
        Ok(Some(WatchPoint { cid, progress }))
    }
}

fn parse_season_progress_data(
    data: &Value,
    target: SeasonWatch,
) -> Result<Option<Progress>, RequestError> {
    let season_id = data
        .get("season_id")
        .and_then(parse_u64_field)
        .and_then(NonZeroU64::new)
        .ok_or_else(|| RequestError::InvalidResponse(String::from("哔哩哔哩返回的剧集进度不完整。")))?;
    if season_id != target.season {
        return Err(RequestError::InvalidResponse(String::from(
            "哔哩哔哩返回了其他季度的观看进度。",
        )));
    }
    let Some(progress_obj) = data.get("user_status").and_then(|u| u.get("progress")) else {
        return Ok(None);
    };
    let last_ep = progress_obj
        .get("last_ep_id")
        .and_then(parse_u64_field)
        .and_then(NonZeroU64::new);
    if last_ep != Some(target.episode) {
        return Ok(None);
    }
    let progress = parse_wire_progress(progress_obj.get("last_time").and_then(Value::as_i64));
    Ok(match progress {
        Some(Progress::Elapsed(time))
            if !time.is_zero() && time.as_secs() == target.duration.as_secs() =>
        {
            Some(Progress::Completed)
        }
        other => other,
    })
}

fn watch_report_fields(report: &WatchReport) -> [(&'static str, String); 3] {
    let progress = match report.point.progress {
        WatchProgress::At(position) => position.as_secs().to_string(),
        WatchProgress::Completed => COMPLETED_REPORT_SECONDS.to_string(),
    };
    [
        ("aid", report.aid.to_string()),
        ("cid", report.point.cid.to_string()),
        ("progress", progress),
    ]
}

fn season_heartbeat_fields(
    report: &WatchReport,
    beat: SeasonHeartbeat,
) -> Result<Vec<(&'static str, String)>, RequestError> {
    let category = beat.target.category.ok_or_else(|| {
        RequestError::Unavailable(String::from("缺少作品类型，无法同步分集进度。"))
    })?;
    let duration = beat.target.duration.as_secs();
    if duration == 0 {
        return Err(RequestError::Unavailable(String::from(
            "缺少分集时长，无法同步观看进度。",
        )));
    }
    let position = match report.point.progress {
        WatchProgress::At(time) => time.as_secs().min(duration),
        WatchProgress::Completed => duration,
    };
    let furthest = beat.furthest.as_secs().max(position).min(duration);
    Ok(vec![
        ("aid", report.aid.to_string()),
        ("cid", report.point.cid.to_string()),
        ("sid", beat.target.season.to_string()),
        ("epid", beat.target.episode.to_string()),
        ("type", String::from("4")),
        ("sub_type", category.to_string()),
        ("dt", String::from("2")),
        ("play_type", String::from("0")),
        ("session", beat.session.simple().to_string()),
        ("start_ts", beat.started_at.to_string()),
        ("realtime", beat.played.as_secs().to_string()),
        ("real_played_time", beat.played.as_secs().to_string()),
        ("played_time", position.to_string()),
        ("last_play_progress_time", position.to_string()),
        ("max_play_progress_time", furthest.to_string()),
        ("video_duration", duration.to_string()),
        ("platform", String::from("web")),
        ("mobi_app", String::from("web")),
        ("device", String::from("web")),
        ("spmid", String::from("666.25")),
    ])
}

fn season_heartbeat_query(fields: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    let mut query: Vec<(&'static str, String)> = fields
        .iter()
        .filter_map(|(name, value)| {
            let key = match *name {
                "aid" => "w_aid",
                "dt" => "w_dt",
                "start_ts" => "w_start_ts",
                "realtime" => "w_realtime",
                "played_time" => "w_played_time",
                "real_played_time" => "w_real_played_time",
                "video_duration" => "w_video_duration",
                "last_play_progress_time" => "w_last_play_progress_time",
                _ => return None,
            };
            Some((key, value.clone()))
        })
        .collect();
    query.push(("web_location", String::from("1315873")));
    query
}

impl WatchRemote for LiveRemote {
    fn recent_watch_page(
        &self,
        after: Option<HistoryPosition>,
        cookie: &HeaderValue,
    ) -> Result<RecentWatchPage, RequestError> {
        let path = build_history_cursor_path("archive", after, 20);
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            Some(cookie),
            None,
            false,
            false,
            Some("https://www.bilibili.com/"),
        )?;
        Ok(parse_recent_watch_page(&data, after))
    }

    fn read_watch_point(
        &self,
        uid: NonZeroU64,
        bvid: &Bvid,
        cid: NonZeroU64,
        cookie: &HeaderValue,
    ) -> Result<Option<WatchPoint>, RequestError> {
        let path = format!("/x/player/wbi/v2?bvid={bvid}&cid={cid}");
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            Some(cookie),
            None,
            true,
            false,
            Some(&referer),
        )?;
        let resp_cid = data
            .get("cid")
            .and_then(parse_u64_field)
            .and_then(NonZeroU64::new)
            .ok_or_else(|| {
                RequestError::InvalidResponse(String::from("哔哩哔哩返回的播放进度不完整。"))
            })?;
        let login_mid = data
            .get("login_mid")
            .and_then(parse_u64_field)
            .ok_or_else(|| {
                RequestError::InvalidResponse(String::from("哔哩哔哩返回的播放进度不完整。"))
            })?;
        WireWatchPoint {
            cid: resp_cid,
            login_mid,
            last_play_cid: data.get("last_play_cid").and_then(parse_u64_field),
            last_play_time: data.get("last_play_time").and_then(Value::as_i64),
        }
        .into_point(uid, cid)
    }

    fn read_season_progress(
        &self,
        target: SeasonWatch,
        cookie: &HeaderValue,
    ) -> Result<Option<Progress>, RequestError> {
        let path = format!("/pgc/view/web/season?season_id={}", target.season);
        let referer = SeasonLink::Episode(target.episode).address();
        let (data, _) = self.bili_json_opts(
            "api",
            "GET",
            &path,
            Some(cookie),
            None,
            false,
            false,
            Some(&referer),
        )?;
        parse_season_progress_data(&data, target)
    }

    fn report_watch(
        &self,
        report: &WatchReport,
        cookie: &HeaderValue,
        csrf: &str,
    ) -> Result<(), RequestError> {
        if csrf.is_empty() {
            return Err(RequestError::SignIn(String::from(
                "当前登录缺少 CSRF 凭据，请重新登录。",
            )));
        }
        match report.season {
            Some(beat) => {
                let mut fields = season_heartbeat_fields(report, beat)?;
                let query_pairs = season_heartbeat_query(&fields);
                fields.push(("csrf", csrf.to_owned()));
                let query =
                    encode_form_pairs(query_pairs.iter().map(|(k, v)| (*k, v.as_str())));
                let body = encode_form_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())));
                let path = format!("/x/click-interface/web/heartbeat?{query}");
                self.bili_json_opts(
                    "api",
                    "POST",
                    &path,
                    Some(cookie),
                    Some(&body),
                    true,
                    false,
                    Some("https://www.bilibili.com/"),
                )
                .map(|_| ())
            }
            None => {
                let mut fields = watch_report_fields(report).to_vec();
                fields.push(("csrf", csrf.to_owned()));
                let body = encode_form_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())));
                self.bili_json_opts(
                    "api",
                    "POST",
                    "/x/v2/history/report",
                    Some(cookie),
                    Some(&body),
                    false,
                    false,
                    Some("https://www.bilibili.com/"),
                )
                .map(|_| ())
            }
        }
    }
}

impl Segments for LiveRemote {
    fn community_segments(
        &self,
        _server: &Url,
        _bvid: &Bvid,
        _cid: NonZeroU64,
        _refresh: bool,
    ) -> Result<Vec<CommunitySegment>, ConnectionError> {
        Ok(Vec::new())
    }
    fn probe_server(&self, _server: &Url) -> Result<(), ConnectionError> {
        Ok(())
    }
    fn vote_segment(
        &self,
        _server: &str,
        _user_id: &str,
        _uuid: &str,
        _vote: SegmentVote,
    ) -> Result<(), RequestError> {
        Err(unsupported("空降助手投票"))
    }
    fn submit_segments(
        &self,
        _server: &str,
        _user_id: &str,
        _bvid: &Bvid,
        _cid: NonZeroU64,
        _duration: f64,
        _segments: &[SegmentSpec],
    ) -> Result<(), RequestError> {
        Err(unsupported("提交空降片段"))
    }
}

impl LinkResolver for LiveRemote {
    fn web_preview(&self, _url: &Url) -> Option<WebPreview> {
        None
    }

    fn resolve_short_link(&self, input: &Url) -> Result<LinkTarget, RequestError> {
        let host = input
            .host_str()
            .ok_or_else(|| RequestError::InvalidResponse(String::from("无效的短链接。")))?;
        let mut path = format!("/{host}{}", input.path());
        if let Some(q) = input.query() {
            path.push('?');
            path.push_str(q);
        }
        let (data, _) =
            call_bili_json(&self.api_base, "shortlink", "GET", &path, None, None, false)?;
        let resolved = data
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| RequestError::InvalidResponse(String::from("无法解析短链接目标。")))?;
        LinkTarget::from_web(resolved)
            .ok_or_else(|| RequestError::Unavailable(String::from("短链接指向了不支持的页面。")))
    }
}

struct LiveTransport;
impl MediaTransport for LiveTransport {
    fn request(
        &self,
        _url: &str,
        _referer: &str,
        _start: u64,
        _end: Option<u64>,
    ) -> Result<MediaResponse, String> {
        Err(String::from("浏览器端不支持离线下载流传输"))
    }
}

impl Downloads for LiveRemote {
    fn download_catalog(
        &self,
        _source: &DownloadSource,
        _cookie: Option<&HeaderValue>,
    ) -> Result<DownloadCatalog, RequestError> {
        Err(unsupported("离线下载"))
    }
    fn download_streams(
        &self,
        _episode: &DownloadEpisode,
        _quality: u32,
        _cookie: Option<&HeaderValue>,
    ) -> Result<DownloadStreams, RequestError> {
        Err(unsupported("离线下载"))
    }
}

impl OfflineDownloads for LiveRemote {
    fn download_danmaku(
        &self,
        _episode: &DownloadEpisode,
        _cookie: Option<&HeaderValue>,
    ) -> Result<Vec<u8>, RequestError> {
        Err(unsupported("离线下载"))
    }
    fn download_play_info(
        &self,
        _episode: &DownloadEpisode,
        _cookie: Option<&HeaderValue>,
    ) -> Result<PlayInfo, RequestError> {
        Err(unsupported("离线下载"))
    }
    fn download_sponsor(
        &self,
        _server: &Url,
        _episode: &DownloadEpisode,
    ) -> Result<Vec<Marker>, RequestError> {
        Ok(Vec::new())
    }
    fn download_group(
        &self,
        _episode: &DownloadEpisode,
        _cookie: Option<&HeaderValue>,
    ) -> Result<Option<Group>, RequestError> {
        Ok(None)
    }
    fn media_transport(&self) -> Box<dyn MediaTransport> {
        Box::new(LiveTransport)
    }
}

impl InteractiveVideo for LiveRemote {
    fn interaction(
        &self,
        _bvid: Bvid,
        _cid: NonZeroU64,
        _cookie: Option<&HeaderValue>,
    ) -> Result<(Graph, Node), RequestError> {
        Err(unsupported("互动视频分支"))
    }
    fn interaction_node(
        &self,
        _graph: &Graph,
        _edge: Option<NonZeroU64>,
        _cookie: Option<&HeaderValue>,
    ) -> Result<Node, RequestError> {
        Err(unsupported("互动视频分支"))
    }
}

impl Casting for LiveRemote {
    fn cast_media(
        &self,
        _bvid: &Bvid,
        _cid: NonZeroU64,
        _episode: Option<PlaybackEpisode>,
        _quality: u32,
        _cookie: Option<&HeaderValue>,
    ) -> Result<Media, RequestError> {
        Err(unsupported("局域网投屏"))
    }
    fn discover_cast_devices(&self, _protocol: Protocol) -> Result<Vec<Device>, String> {
        Ok(Vec::new())
    }
}

impl Updates for LiveRemote {
    fn download_component(&self, _tag: &str, _name: &str) -> Result<Box<dyn Read>, String> {
        Err(String::from("浏览器端不支持组件下载"))
    }
    fn releases(
        &self,
        _platform: UpdatePlatform,
        _channel: UpdateChannel,
        _package: Option<PackageKind>,
    ) -> Result<Vec<Release>, String> {
        Ok(Vec::new())
    }
    fn download_update(
        &self,
        _package: &Package,
        _output: &mut File,
        _cache: &Path,
        _cancelled: &dyn Fn() -> bool,
        _progress: &mut dyn FnMut(DownloadProgress),
    ) -> Result<DownloadOutcome, String> {
        Ok(DownloadOutcome::Cancelled)
    }
}

impl Sessions for LiveRemote {
    fn messages(
        &self,
        session: Session,
        buvid: Option<Buvid>,
    ) -> app_core::messages::MessagesClient {
        Arc::new(LiveMessagesSession {
            api_base: self.api_base.clone(),
            media_base: self.media_base.clone(),
            session,
            buvid,
        })
    }

    fn space(
        &self,
        session: Option<Session>,
        buvid: Option<Buvid>,
    ) -> app_core::space::SpaceClient {
        Arc::new(LiveSpaceSession {
            api_base: self.api_base.clone(),
            media_base: self.media_base.clone(),
            session,
            buvid,
        })
    }

    fn own_space(
        &self,
        session: Session,
        buvid: Option<Buvid>,
    ) -> app_core::space::account::OwnSpace {
        Arc::new(LiveOwnSpaceSession {
            api_base: self.api_base.clone(),
            media_base: self.media_base.clone(),
            session,
            buvid,
        })
    }

    fn live(
        &self,
        session: Option<&Session>,
        buvid: Option<&Buvid>,
    ) -> app_core::live_interaction::LiveClient {
        Arc::new(LiveInteractionSession {
            api_base: self.api_base.clone(),
            session: session.cloned(),
            buvid: buvid.cloned(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut byte = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    fn push_pb_varint(out: &mut Vec<u8>, field: u32, v: u64) {
        push_varint(out, u64::from(field << 3));
        push_varint(out, v);
    }

    fn push_pb_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
        push_varint(out, u64::from((field << 3) | 2));
        push_varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    #[test]
    fn parse_danmaku_rows_accepts_proxy_envelope_and_string_ids() {
        let body = r#"{"code":0,"message":"0","data":[{"time":3.5,"mode":5,"size":25,"color":16711680,"sentAt":1700000000,"pool":0,"senderHash":"12ab34cd","id":"9876543210123","text":"前方高能"}]}"#;
        let parsed = parse_danmaku_rows(body);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id.get(), 9876543210123);
        assert_eq!(parsed[0].mode, DanmakuMode::Top);
        assert_eq!(parsed[0].color, 0xFF0000);
        assert_eq!(parsed[0].text, "前方高能");
    }

    #[test]
    fn parse_danmaku_rows_still_accepts_bare_array() {
        let body = r#"[{"time":1.2,"mode":1,"size":25,"color":16777215,"id":42,"text":"hello"}]"#;
        let parsed = parse_danmaku_rows(body);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id.get(), 42);
        assert_eq!(parsed[0].text, "hello");
    }

    #[test]
    fn protobuf_decoder_parses_dm_seg_mobile_reply_and_web_view_reply() {
        let mut elem1 = Vec::new();
        push_pb_varint(&mut elem1, 1, 9001);
        push_pb_varint(&mut elem1, 2, 12_500);
        push_pb_varint(&mut elem1, 3, 5);
        push_pb_varint(&mut elem1, 4, 25);
        push_pb_varint(&mut elem1, 5, 0xFF6699);
        push_pb_bytes(&mut elem1, 6, b"1a2b3c4d");
        push_pb_bytes(&mut elem1, 7, "高能预警".as_bytes());
        push_pb_varint(&mut elem1, 9, 10);
        push_pb_varint(&mut elem1, 15, 77);
        push_pb_varint(&mut elem1, 24, 60001);

        let mut elem2 = Vec::new();
        push_pb_varint(&mut elem2, 2, 3_000);
        push_pb_varint(&mut elem2, 3, 1);
        push_pb_bytes(&mut elem2, 7, "第一条".as_bytes());
        push_pb_bytes(&mut elem2, 12, b"555555");

        let mut seg_bytes = Vec::new();
        push_pb_bytes(&mut seg_bytes, 1, &elem1);
        push_pb_bytes(&mut seg_bytes, 1, &elem2);
        push_pb_varint(&mut seg_bytes, 2, 1);

        let seg = decode_dm_seg_mobile_reply_pb(&seg_bytes).unwrap();
        assert!(seg.closed);
        assert_eq!(seg.comments.len(), 2);
        assert_eq!(seg.comments[0].id.get(), 555555);
        assert_eq!(seg.comments[0].position, Duration::from_millis(3_000));
        assert_eq!(seg.comments[0].mode, DanmakuMode::Scroll);
        assert_eq!(seg.comments[0].color, 0xFFFFFF);

        assert_eq!(seg.comments[1].id.get(), 9001);
        assert_eq!(seg.comments[1].position, Duration::from_millis(12_500));
        assert_eq!(seg.comments[1].mode, DanmakuMode::Top);
        assert_eq!(seg.comments[1].color, 0xFF6699);
        assert_eq!(seg.comments[1].weight, 10);
        assert_eq!(seg.comments[1].likes, 77);
        assert!(seg.comments[1].colorful);
        assert_eq!(seg.comments[1].user_hash, Some(UserHash::new(0x1a2b3c4d)));

        let mut cfg = Vec::new();
        push_pb_varint(&mut cfg, 2, 6);
        let mut view = Vec::new();
        push_pb_varint(&mut view, 1, 0);
        push_pb_bytes(&mut view, 4, &cfg);
        let idx = decode_dm_web_view_reply_pb(&view).unwrap();
        assert_eq!(idx.segments, 6);
        assert!(!idx.closed);
    }

    #[test]
    fn watch_remote_parses_wire_watch_point_season_progress_and_heartbeat() {
        let uid = nz64(100);
        let cid = nz64(200);
        let other = nz64(300);

        let at = WireWatchPoint {
            cid,
            login_mid: uid.get(),
            last_play_cid: Some(other.get()),
            last_play_time: Some(7_500),
        };
        assert_eq!(
            at.into_point(uid, cid).unwrap(),
            Some(WatchPoint {
                cid: other,
                progress: WatchProgress::At(Duration::from_millis(7_500)),
            })
        );

        let done = WireWatchPoint {
            cid,
            login_mid: uid.get(),
            last_play_cid: Some(cid.get()),
            last_play_time: Some(-1000),
        };
        assert_eq!(
            done.into_point(uid, cid).unwrap(),
            Some(WatchPoint {
                cid,
                progress: WatchProgress::Completed,
            })
        );

        let wrong_user = WireWatchPoint {
            cid,
            login_mid: 999,
            last_play_cid: Some(cid.get()),
            last_play_time: Some(1_000),
        };
        assert!(matches!(
            wrong_user.into_point(uid, cid),
            Err(RequestError::InvalidResponse(_))
        ));

        let signed_out = WireWatchPoint {
            cid,
            login_mid: 0,
            last_play_cid: Some(cid.get()),
            last_play_time: Some(1_000),
        };
        assert!(matches!(
            signed_out.into_point(uid, cid),
            Err(RequestError::SignIn(_))
        ));

        let target = SeasonWatch {
            season: nz64(12),
            episode: nz64(21),
            category: NonZeroU8::new(5),
            duration: Duration::from_secs(1440),
        };
        assert_eq!(
            parse_season_progress_data(
                &json!({
                    "season_id": 12,
                    "user_status": {"progress": {"last_ep_id": 21, "last_time": 756}}
                }),
                target
            )
            .unwrap(),
            Some(Progress::Elapsed(Duration::from_secs(756)))
        );
        assert_eq!(
            parse_season_progress_data(
                &json!({
                    "season_id": 12,
                    "user_status": {"progress": {"last_ep_id": 21, "last_time": 1440}}
                }),
                target
            )
            .unwrap(),
            Some(Progress::Completed)
        );
        assert_eq!(
            parse_season_progress_data(
                &json!({
                    "season_id": 12,
                    "user_status": {"progress": {"last_ep_id": 22, "last_time": 756}}
                }),
                target
            )
            .unwrap(),
            None
        );

        let mut watch_session = app_core::watch_sync::WatchSession::default();
        let t0 = media_core::time::Instant::now();
        let _ = watch_session.observe_position(
            t0,
            &media_core::playback::Phase::Playing,
            Some(Duration::from_secs(886)),
            0,
            1.0,
        );
        let _ = watch_session.observe_position(
            t0 + Duration::from_secs(38),
            &media_core::playback::Phase::Playing,
            Some(Duration::from_secs(924)),
            0,
            1.0,
        );
        let beat = watch_session.heartbeat(target).unwrap();
        let report = WatchReport {
            season: Some(beat),
            bvid: Bvid::parse("BV1xx411c7mD").unwrap(),
            aid: nz64(42),
            point: WatchPoint {
                cid: nz64(2),
                progress: WatchProgress::At(Duration::from_millis(756_999)),
            },
        };
        let fields: BTreeMap<_, _> = season_heartbeat_fields(&report, beat)
            .unwrap()
            .into_iter()
            .collect();
        let query: BTreeMap<_, _> = season_heartbeat_query(
            &season_heartbeat_fields(&report, beat).unwrap(),
        )
        .into_iter()
        .collect();
        assert_eq!(fields["sub_type"], "5");
        assert_eq!(fields["played_time"], "756");
        assert_eq!(fields["max_play_progress_time"], "924");
        assert_eq!(fields["realtime"], "38");
        assert_eq!(query["w_aid"], "42");
        assert_eq!(query["w_played_time"], "756");
        assert_eq!(query["web_location"], "1315873");

        let recent = parse_recent_watch_page(
            &json!({
                "cursor": {"max": 1001, "view_at": 1_700_000_000, "business": "archive"},
                "list": [
                    {
                        "view_at": 1_700_000_100,
                        "progress": 120,
                        "history": {"business": "archive", "bvid": "BV1xx411c7mD", "cid": 88, "page": 2}
                    },
                    {
                        "kid": 12,
                        "show_title": "第3话 测试",
                        "view_at": 1_700_000_050,
                        "progress": -1,
                        "duration": 1440,
                        "history": {"business": "pgc", "epid": 21}
                    }
                ]
            }),
            None,
        );
        assert_eq!(recent.entries.videos.len(), 1);
        assert_eq!(recent.entries.videos[0].cid, Some(nz64(88)));
        assert_eq!(recent.entries.videos[0].part, Some(nz32(2)));
        assert_eq!(recent.entries.seasons.len(), 1);
        assert_eq!(recent.entries.seasons[0].episode, nz64(21));
        assert_eq!(recent.entries.seasons[0].progress, Some(Progress::Completed));
        assert!(recent.next.is_some());
    }

    #[test]
    fn live_history_isolates_resumes_by_account_and_preserves_saved_timestamp() {
        let store = Arc::new(BrowserLocalStore::new("test-history-isolation"));
        let guest_ready = Arc::new(AtomicBool::new(true));
        let persisted = PersistedLiveState {
            scoped_resumes: vec![PersistedResumeEntry {
                scope: String::from("1001"),
                bvid: String::from("BV1xx411c7mD"),
                cid: 55,
                part: 1,
                position_ms: 42_000,
                updated_at: 1_700_000_123,
            }],
            ..PersistedLiveState::default()
        };
        let state = Arc::new(Mutex::new(LiveClientState::from_persisted(
            persisted,
            store.clone(),
            guest_ready,
        )));
        let history = LiveHistory { state };
        let bvid = Bvid::parse("BV1xx411c7mD").unwrap();
        let acc1 = nz64(1001);
        let acc2 = nz64(2002);

        let (ts1, pt1) = history.resume(Identity::Saved(acc1), &bvid).unwrap().unwrap();
        assert_eq!(ts1, 1_700_000_123);
        assert_eq!(pt1.position, Duration::from_secs(42));
        assert!(history.resume(Identity::Guest, &bvid).unwrap().is_none());
        assert!(history.resume(Identity::Saved(acc2), &bvid).unwrap().is_none());

        history
            .save_resume(
                &bvid,
                ResumePoint {
                    cid: nz64(77),
                    part: nz32(2),
                    position: Duration::from_secs(90),
                },
            )
            .unwrap();
        let (guest_ts_a, guest_pt) = history.resume(Identity::Guest, &bvid).unwrap().unwrap();
        assert_eq!(guest_pt.cid, nz64(77));
        assert_eq!(guest_pt.position, Duration::from_secs(90));
        let (guest_ts_b, _) = history.resume(Identity::Guest, &bvid).unwrap().unwrap();
        assert_eq!(guest_ts_a, guest_ts_b);

        let (still_ts1, still_pt1) = history.resume(Identity::Saved(acc1), &bvid).unwrap().unwrap();
        assert_eq!(still_ts1, 1_700_000_123);
        assert_eq!(still_pt1.cid, nz64(55));

        let synced = WatchPoint {
            cid: nz64(55),
            progress: WatchProgress::At(Duration::from_secs(120)),
        };
        history.save_synced_resume(acc1, &bvid, synced).unwrap();
        let acc_resume = history.account_resume(acc1, &bvid).unwrap();
        assert_eq!(acc_resume.last_synced, Some(synced));
        assert!(history.account_resume(acc2, &bvid).unwrap().last_synced.is_none());
    }

    #[test]
    fn vod_dash_collects_backups_dolby_flac_volume_and_live_stream_orders_variants() {
        let bvid = Bvid::parse("BV1xx411c7mD").unwrap();
        let cid = nz64(42);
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
            referer: String::from("https://www.bilibili.com/"),
        };
        let mut advertised = BTreeMap::new();
        let playurl = json!({
            "last_play_cid": 42,
            "last_play_time": 18_500,
            "volume": {"measured_i": -21.0, "target_i": -14.0, "measured_tp": -3.0, "target_tp": -1.0},
            "support_formats": [
                {"quality": 120, "new_description": "4K 超清", "need_vip": true},
                {"quality": 80, "new_description": "1080P 高清", "need_login": 1}
            ],
            "dash": {
                "video": [{
                    "id": 80,
                    "codecid": 7,
                    "frameRate": "24000/1001",
                    "bandwidth": 3_000_000,
                    "baseUrl": "https://upos-sz.bilivideo.com/v.m4s?a=1",
                    "backupUrl": ["https://upos-hz.bilivideo.com/v.m4s?a=1"]
                }],
                "audio": [{
                    "id": 30280,
                    "codecs": "mp4a.40.2",
                    "baseUrl": "https://upos-sz.bilivideo.com/a.m4s",
                    "backupUrl": ["https://upos-hz.bilivideo.com/a.m4s"]
                }],
                "dolby": {"audio": [{"id": 30250, "baseUrl": "https://upos-sz.bilivideo.com/d.m4s"}]},
                "flac": {"audio": {"id": 30251, "baseUrl": "https://upos-sz.bilivideo.com/f.m4s"}}
            }
        });
        let vod_ctx = VodCatalogContext {
            media_base: "/bili-media",
            bvid: &bvid,
            cid,
            episode: None,
            authenticated: true,
            max_video_quality: u32::MAX,
        };
        merge_vod_playurl_into_catalog(&vod_ctx, &playurl, &mut catalog, &mut advertised).unwrap();
        assert_eq!(catalog.resume_position, Some(Duration::from_millis(18_500)));
        assert!(catalog.volume.is_some());
        assert_eq!(catalog.audio.len(), 3);
        assert_eq!(catalog.audio[0].urls.len(), 2);
        assert_eq!(advertised[&120].availability, QualityAvailability::Membership);

        let live_data = json!({
            "playurl_info": {
                "playurl": {
                    "g_qn_desc": [
                        {"qn": 10000, "desc": "原画"},
                        {"qn": 400, "desc": "蓝光"},
                        {"qn": 150, "desc": "高清"}
                    ],
                    "stream": [
                        {
                            "protocol_name": "http_stream",
                            "format": [{
                                "format_name": "flv",
                                "codec": [{
                                    "codec_name": "avc",
                                    "current_qn": 10000,
                                    "accept_qn": [10000, 400],
                                    "base_url": "/live-bvc/1.flv",
                                    "url_info": [{"host": "https://d1.bilivideo.com", "extra": "?k=1"}]
                                }]
                            }]
                        },
                        {
                            "protocol_name": "http_hls",
                            "format": [{
                                "format_name": "fmp4",
                                "codec": [{
                                    "codec_name": "avc",
                                    "current_qn": 10000,
                                    "accept_qn": [10000, 400],
                                    "base_url": "/live-bvc/1.m3u8",
                                    "url_info": [
                                        {"host": "https://d1.bilivideo.com", "extra": "?k=1"},
                                        {"host": "https://d2.bilivideo.com", "extra": "?k=2"}
                                    ]
                                }]
                            }]
                        }
                    ]
                }
            }
        });
        let live_stream =
            parse_live_stream_from_playinfo("/bili-media", nz64(100), None, &live_data).unwrap();
        assert_eq!(
            live_stream.qualities,
            vec![(10000, String::from("原画")), (400, String::from("蓝光"))]
        );
        let (media, meta) = live_stream.into_parts();
        assert_eq!(media.candidates.len(), 3);
        assert_eq!(meta[0].container, Some(LiveContainer::Fmp4));
        assert_eq!(meta[2].container, Some(LiveContainer::Flv));
        assert!(media.candidates[0].url.ends_with("&__ref=live"));
    }

    #[test]
    fn merges_qr_cookies_from_headers_and_url_and_preserves_proxy_idempotency() {
        let cookies = merge_qr_cookies(
            Some("SESSDATA=abc%2C123; Path=/"),
            Some("https://passport.biligame.com/x/passport-login/web/crossDomain?DedeUserID=42&bili_jct=csrf999&SESSDATA=abc%2C123"),
        )
        .unwrap();
        assert_eq!(cookies.get("SESSDATA"), Some("abc%2C123"));
        assert_eq!(cookies.get("bili_jct"), Some("csrf999"));
        assert_eq!(cookies.get("DedeUserID"), Some("42"));

        let first = proxy_image_url("/bili-media", "//i0.hdslb.com/bfs/archive/a.jpg@100w.webp").unwrap();
        assert_eq!(first, "/bili-media/i0.hdslb.com/bfs/archive/a.jpg");
        assert_eq!(proxy_image_url("/bili-media", &first).unwrap(), first);

        let heat = parse_video_heat_response(
            r#"{"modules":[{"name":"pbp","params":{"data":{"step_sec":3,"events":{"default":[0,10,20,5]}}}}]}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(heat.interval(), 3.0);
    }

    #[test]
    fn dynamic_parser_handles_null_major_slots_archive_opus_draw_and_additional() {
        let data = json!({
            "has_more": true,
            "offset": "cursor_2",
            "items": [
                {
                    "id_str": "1001",
                    "type": "DYNAMIC_TYPE_AV",
                    "modules": {
                        "module_author": {"mid": 77, "name": "真真夜夜", "pub_time": "17分钟前", "pub_action": "投稿了视频"},
                        "module_dynamic": {
                            "desc": null,
                            "major": {
                                "type": "MAJOR_TYPE_ARCHIVE",
                                "opus": null,
                                "draw": null,
                                "archive": {
                                    "bvid": "BV1xx411c7mD",
                                    "title": "实测投稿视频卡片",
                                    "cover": "//i0.hdslb.com/bfs/archive/cover.jpg",
                                    "duration_text": "12:34",
                                    "jump_url": "//www.bilibili.com/video/BV1xx411c7mD/",
                                    "stat": {"play": "12.3万", "danmaku": "456"}
                                }
                            }
                        },
                        "module_stat": {"like": {"count": 186, "status": false}, "comment": {"count": 31}, "forward": {"count": 3}}
                    }
                },
                {
                    "id_str": "1002",
                    "type": "DYNAMIC_TYPE_DRAW",
                    "modules": {
                        "module_author": {"mid": 88, "name": "鸣潮", "pub_time": "2小时前"},
                        "module_dynamic": {
                            "desc": null,
                            "major": {
                                "type": "MAJOR_TYPE_OPUS",
                                "archive": null,
                                "opus": {
                                    "title": "版本前瞻",
                                    "summary": {
                                        "text": "正文摘要",
                                        "rich_text_nodes": [{"type": "RICH_TEXT_NODE_TYPE_TEXT", "text": "正文摘要"}]
                                    },
                                    "pics": [{"url": "https://i0.hdslb.com/bfs/new_dyn/a.jpg", "width": 1920, "height": 1080}]
                                }
                            }
                        }
                    }
                },
                {
                    "id_str": "1003",
                    "type": "DYNAMIC_TYPE_DRAW",
                    "modules": {
                        "module_author": {"mid": 89, "name": "画师", "pub_time": "3小时前"},
                        "module_dynamic": {
                            "desc": {"text": "九宫格配图"},
                            "major": {
                                "type": "MAJOR_TYPE_DRAW",
                                "opus": null,
                                "draw": {
                                    "items": [{"src": "https://i0.hdslb.com/bfs/new_dyn/b.jpg", "width": 800, "height": 600}]
                                }
                            }
                        }
                    }
                },
                {
                    "id_str": "1004",
                    "type": "DYNAMIC_TYPE_WORD",
                    "modules": {
                        "module_author": {"mid": 90, "name": "主播", "pub_time": "4小时前"},
                        "module_dynamic": {
                            "desc": {"text": "开播啦"},
                            "major": {
                                "type": "MAJOR_TYPE_LIVE_RCMD",
                                "opus": null,
                                "live_rcmd": {
                                    "content": "{\"live_play_info\":{\"room_id\":21144080,\"title\":\"正在直播\",\"cover\":\"https://i0.hdslb.com/bfs/live/c.jpg\"}}"
                                }
                            }
                        }
                    }
                }
            ]
        });

        let page = parse_dynamic_feed_for_source("/bili-media", &data, None, DynamicSource::All);
        assert_eq!(page.items.len(), 4);
        assert_eq!(page.next.as_deref(), Some("cursor_2"));

        let FeedItem::Post(av) = &page.items[0] else { panic!("expected av post"); };
        let media = av.media.as_ref().expect("archive media must not be shadowed by null opus");
        assert_eq!(media.label, "实测投稿视频卡片");
        assert_eq!(media.cover.as_deref(), Some("/bili-media/i0.hdslb.com/bfs/archive/cover.jpg"));
        assert_eq!(
            media.target.as_ref().map(Url::as_str),
            Some("https://www.bilibili.com/video/BV1xx411c7mD/")
        );

        let FeedItem::Post(opus) = &page.items[1] else { panic!("expected opus post"); };
        assert_eq!(opus.title, "版本前瞻");
        assert_eq!(opus.body.len(), 1);
        assert_eq!(opus.pictures.len(), 1);
        assert_eq!(opus.pictures[0].url, "/bili-media/i0.hdslb.com/bfs/new_dyn/a.jpg");

        let FeedItem::Post(draw) = &page.items[2] else { panic!("expected draw post"); };
        assert_eq!(draw.pictures.len(), 1);
        assert_eq!(draw.pictures[0].url, "/bili-media/i0.hdslb.com/bfs/new_dyn/b.jpg");

        let FeedItem::Post(live) = &page.items[3] else { panic!("expected live post"); };
        let live_media = live.media.as_ref().expect("live_rcmd media parsed");
        assert_eq!(live_media.label, "正在直播");
        assert_eq!(
            live_media.target.as_ref().map(Url::as_str),
            Some("https://live.bilibili.com/21144080")
        );

        let text_only = parse_dynamic_feed_for_source(
            "/bili-media",
            &data,
            None,
            DynamicSource::TextAndImage,
        );
        assert_eq!(text_only.items.len(), 3);
    }

    #[test]
    fn parses_mode7_advanced_danmaku_from_pb_and_json_rows() {
        let payload = r#"[0.25,0.5,"1-0.2",4.5,"第一行\n第二行",30,60,0.85,0.9,1500,200,1,"SimHei",true]"#;
        let mut elem = Vec::new();
        push_pb_varint(&mut elem, 1, 777);
        push_pb_varint(&mut elem, 2, 400_000);
        push_pb_varint(&mut elem, 3, 7);
        push_pb_varint(&mut elem, 4, 36);
        push_pb_varint(&mut elem, 5, 0x112233);
        push_pb_bytes(&mut elem, 7, payload.as_bytes());
        let mut seg_bytes = Vec::new();
        push_pb_bytes(&mut seg_bytes, 1, &elem);

        let seg = decode_dm_seg_mobile_reply_pb(&seg_bytes).unwrap();
        assert_eq!(seg.comments.len(), 1);
        let dm = &seg.comments[0];
        assert_eq!(dm.mode, DanmakuMode::Advanced);
        let adv = dm.advanced.as_ref().expect("mode 7 must populate advanced");
        assert_eq!(adv.text, "第一行\n第二行");
        assert_eq!(adv.layer, DanmakuLayer { segment: 2, order: 0 });
        assert_eq!(adv.duration, 4.5);
        assert!((adv.travel - 1.5).abs() < 1e-6);
        assert!((adv.delay - 0.2).abs() < 1e-6);
        assert!(adv.ease_in);
        assert!(adv.outline);
        assert!((adv.rotation - 30.0).abs() < 1e-4);
        assert!((adv.horizontal_scale - 0.5).abs() < 1e-4);
        assert_eq!(adv.family.as_deref(), Some("SimHei"));
        assert_eq!(
            adv.trajectory,
            DanmakuTrajectory::Line {
                from: [DanmakuCoordinate::Relative(0.25), DanmakuCoordinate::Relative(0.5)],
                to: [DanmakuCoordinate::Relative(0.85), DanmakuCoordinate::Relative(0.9)],
            }
        );

        let path_payload = r#"[0,0,"0.8",3,"路径",0,0,0,0,1000,0,0,"宋体",false,"M10,20L110,20L110,120"]"#;
        let rows_json = json!([{
            "time": 12.0,
            "mode": 7,
            "size": 28,
            "color": 0xFFFFFF,
            "id": 888,
            "text": path_payload
        }])
        .to_string();
        let rows = parse_danmaku_rows(&rows_json);
        assert_eq!(rows.len(), 1);
        let path_adv = rows[0].advanced.as_ref().expect("json mode 7 must populate advanced");
        assert_eq!(path_adv.text, "路径");
        assert!(!path_adv.outline);
        assert_eq!(path_adv.alpha, (0.8, 0.8));
        match &path_adv.trajectory {
            DanmakuTrajectory::Path(poly) => {
                let pts: Vec<[f32; 2]> = poly.points().collect();
                assert_eq!(pts, vec![[10., 20.], [110., 20.], [110., 120.]]);
            }
            _ => panic!("expected polyline path"),
        }
    }

    #[test]
    fn comment_parser_handles_folded_flag_and_reply_preview_emotes() {
        let base = "https://example.test/bili-media";
        let visible = json!({
            "rpid": 100,
            "rcount": 2,
            "member": { "mid": 1, "uname": "Alice" },
            "content": { "message": "主评" },
            "replies": [
                {
                    "rpid": 101,
                    "member": { "mid": 2, "uname": "Bob" },
                    "content": {
                        "message": "回复 [doge]",
                        "emote": {
                            "[doge]": {
                                "url": "https://i0.hdslb.com/bfs/emote/doge.png",
                                "meta": { "size": 1 }
                            }
                        }
                    }
                },
                {
                    "rpid": 102,
                    "member": { "mid": 3, "uname": "Hidden" },
                    "folder": { "is_folded": true },
                    "content": { "message": "折叠子评" }
                }
            ]
        });
        let parsed = parse_comment_item_with_base(base, &visible).expect("comment");
        assert!(!parsed.folded);
        assert_eq!(parsed.previews.len(), 1);
        assert_eq!(parsed.previews[0].id.get(), 101);
        assert!(parsed.previews[0].emotes.contains_key("[doge]"));

        let folded = json!({
            "rpid": 200,
            "rcount": 1,
            "folder": { "is_folded": true },
            "member": { "mid": 4, "uname": "Folded" },
            "content": { "message": "折叠主评" },
            "replies": [
                { "rpid": 201, "member": { "mid": 5, "uname": "Sub" }, "content": { "message": "子评" } }
            ]
        });
        let parsed_folded = parse_comment_item_with_base(base, &folded).expect("folded comment");
        assert!(parsed_folded.folded);
        assert!(parsed_folded.previews.is_empty());
    }
}
