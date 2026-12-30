use std::{
    num::{NonZeroU32, NonZeroU64},
    time::Duration,
};

use app_core::{
    article::ArticleSource,
    dynamics::DetailTarget,
    links::{VideoId, VideoLink},
    pgc::SeasonLink,
    pgc_browse::{BrowseKind, IndexCategory},
};
use nsh_client::{
    article::{Kind as ArticleKind, Source as ReadingSource},
    catalog::{Browse, Channel, Home, Target},
    library::Query as LibraryQuery,
    social::{Query as SocialQuery, Stream as SocialStream},
};

const APP_TITLE: &str = "GiliGili";
const MAX_START_SECONDS: u64 = 86_400 * 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteSnapshot {
    pub path: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SheetRoute {
    Settings,
    Notifications,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WebRoute {
    Home(Home),
    Dynamics,
    Following,
    Live,
    Mine,
    Favorites,
    History,
    WatchLater,
    Notifications,
    Settings,
    Search(Option<String>),
    Space(NonZeroU64),
    Detail(Target),
}

impl WebRoute {
    pub(crate) fn encode(&self) -> RouteSnapshot {
        match self {
            Self::Home(Home::Recommended) => snapshot("/", APP_TITLE),
            Self::Home(Home::Popular) => snapshot("/popular", "热门 - GiliGili"),
            Self::Home(Home::Ranking) => snapshot("/ranking", "排行榜 - GiliGili"),
            Self::Home(Home::Weekly) => snapshot("/weekly", "每周必看 - GiliGili"),
            Self::Home(Home::Classics) => snapshot("/classics", "入站必刷 - GiliGili"),
            Self::Home(Home::Anime) => snapshot("/anime", "番剧 - GiliGili"),
            Self::Home(Home::Film) => snapshot("/film", "影视 - GiliGili"),
            Self::Dynamics => snapshot("/dynamics", "动态 - GiliGili"),
            Self::Following => snapshot("/following", "关注 - GiliGili"),
            Self::Live => snapshot("/live", "直播 - GiliGili"),
            Self::Mine => snapshot("/mine", "我的 - GiliGili"),
            Self::Favorites => snapshot("/favorites", "收藏夹 - GiliGili"),
            Self::History => snapshot("/history", "观看记录 - GiliGili"),
            Self::WatchLater => snapshot("/watch-later", "稍后再看 - GiliGili"),
            Self::Notifications => snapshot("/notifications", "消息 - GiliGili"),
            Self::Settings => snapshot("/settings", "设置 - GiliGili"),
            Self::Search(Some(term)) if !term.trim().is_empty() => {
                let trimmed = term.trim();
                RouteSnapshot {
                    path: format!("/search?q={}", percent_encode(trimmed)),
                    title: format!("{trimmed} - 搜索 - {APP_TITLE}"),
                }
            }
            Self::Search(_) => snapshot("/search", "搜索 - GiliGili"),
            Self::Space(uid) => RouteSnapshot {
                path: format!("/space/{uid}"),
                title: format!("用户空间 - {APP_TITLE}"),
            },
            Self::Detail(target) => {
                encode_target(target).unwrap_or_else(|| snapshot("/", APP_TITLE))
            }
        }
    }
}

fn snapshot(path: &str, title: &str) -> RouteSnapshot {
    RouteSnapshot {
        path: path.to_owned(),
        title: title.to_owned(),
    }
}

pub(crate) fn is_root_path(raw: &str) -> bool {
    let path = raw
        .trim()
        .split('#')
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default()
        .trim_matches('/');
    path.is_empty()
}

pub(crate) fn extract_navigate_path(value: &serde_json::Value) -> Option<String> {
    if let Some(raw) = value.as_str() {
        return Some(raw.to_owned());
    }
    let obj = value.as_object()?;
    let path = obj.get("path").and_then(serde_json::Value::as_str)?;
    let search = obj
        .get("search")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if search.is_empty() || path.contains('?') {
        Some(path.to_owned())
    } else if search.starts_with('?') {
        Some(format!("{path}{search}"))
    } else {
        Some(format!("{path}?{search}"))
    }
}

pub(crate) fn launch_route(raw: &str) -> Option<app_core::links::LinkTarget> {
    let query = raw.strip_prefix("/open?")?;
    let link = query_param(query, "url")?;
    app_core::links::LinkTarget::from_web(&link)
}

pub(crate) fn from_link(link: app_core::links::LinkTarget) -> Option<WebRoute> {
    use app_core::links::{LinkTarget, PageLink};

    if let LinkTarget::Page(url) = &link {
        match PageLink::from_url(url) {
            Some(PageLink::Search(term)) => return Some(WebRoute::Search(Some(term))),
            Some(PageLink::History) => return Some(WebRoute::History),
            Some(PageLink::WatchLater) => return Some(WebRoute::WatchLater),
            _ => {}
        }
    }
    Target::from_link(link).map(WebRoute::Detail)
}

pub(crate) fn parse(raw: &str) -> Option<WebRoute> {
    let without_fragment = raw.trim().split('#').next().unwrap_or_default();
    let (raw_path, raw_query) = match without_fragment.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (without_fragment, None),
    };
    let trimmed = raw_path.trim_matches('/');
    if trimmed.is_empty() {
        return Some(WebRoute::Home(Home::Recommended));
    }

    match trimmed.to_ascii_lowercase().as_str() {
        "home" | "recommended" => return Some(WebRoute::Home(Home::Recommended)),
        "popular" => return Some(WebRoute::Home(Home::Popular)),
        "ranking" => return Some(WebRoute::Home(Home::Ranking)),
        "weekly" => return Some(WebRoute::Home(Home::Weekly)),
        "classics" => return Some(WebRoute::Home(Home::Classics)),
        "anime" => return Some(WebRoute::Home(Home::Anime)),
        "film" => return Some(WebRoute::Home(Home::Film)),
        "dynamics" => return Some(WebRoute::Dynamics),
        "following" => return Some(WebRoute::Following),
        "live" => return Some(WebRoute::Live),
        "mine" => return Some(WebRoute::Mine),
        "favorites" => return Some(WebRoute::Favorites),
        "history" => return Some(WebRoute::History),
        "watch-later" => return Some(WebRoute::WatchLater),
        "notifications" => return Some(WebRoute::Notifications),
        "settings" => return Some(WebRoute::Settings),
        "search" => {
            let term = raw_query
                .and_then(|q| query_param(q, "q").or_else(|| query_param(q, "keyword")))
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty());
            return Some(WebRoute::Search(term));
        }
        _ => {}
    }

    let mut segments = trimmed.split('/').filter(|seg| !seg.is_empty());
    let first = segments.next()?;
    let second = segments.next()?;

    if first.eq_ignore_ascii_case("video") {
        if segments.next().is_some() || second.contains(':') {
            return None;
        }
        let mut link = VideoLink::parse(second)?;
        if let Some(query) = raw_query {
            link.part = query_param(query, "p").and_then(|v| v.parse::<NonZeroU32>().ok());
            link.start = query_param(query, "t").and_then(|v| parse_seconds(&v));
        }
        return Some(WebRoute::Detail(Target::Online(link)));
    }

    if first.eq_ignore_ascii_case("bangumi") {
        let third = segments.next()?;
        if segments.next().is_some() {
            return None;
        }
        if second.eq_ignore_ascii_case("play") {
            let link = parse_prefixed_id(third, "ep")
                .map(SeasonLink::Episode)
                .or_else(|| parse_prefixed_id(third, "ss").map(SeasonLink::Season))?;
            let start = raw_query
                .and_then(|query| query_param(query, "t"))
                .and_then(|v| parse_seconds(&v));
            let target = match start {
                Some(duration) => Target::TimedSeries(link, duration),
                None => Target::Series(link),
            };
            return Some(WebRoute::Detail(target));
        }
        if second.eq_ignore_ascii_case("media") {
            let id = parse_prefixed_id(third, "md")?;
            return Some(WebRoute::Detail(Target::Series(SeasonLink::Media(id))));
        }
        return None;
    }

    if first.eq_ignore_ascii_case("live") {
        if segments.next().is_some() {
            return None;
        }
        let room = parse_nonzero_u64(second)?;
        return Some(WebRoute::Detail(Target::Live(room)));
    }

    if first.eq_ignore_ascii_case("space") {
        let uid = parse_nonzero_u64(second)?;
        return Some(WebRoute::Space(uid));
    }

    if first.eq_ignore_ascii_case("opus") || first.eq_ignore_ascii_case("dynamic") {
        if segments.next().is_some() {
            return None;
        }
        let id = parse_nonzero_u64(second)?;
        return Some(WebRoute::Detail(Target::Reading(ReadingSource::from(
            ArticleSource::Opus(id),
        ))));
    }

    if first.eq_ignore_ascii_case("read") {
        if segments.next().is_some() {
            return None;
        }
        let id = parse_prefixed_id(second, "cv")?;
        return Some(WebRoute::Detail(Target::Reading(ReadingSource::from(
            ArticleSource::Read(id),
        ))));
    }

    None
}

pub(crate) fn encode_target(target: &Target) -> Option<RouteSnapshot> {
    match target {
        Target::Online(link) | Target::Comment(link, _) => Some(encode_video_link(link)),
        Target::Series(link) => Some(encode_season_link(*link, None)),
        Target::TimedSeries(link, duration) => Some(encode_season_link(*link, Some(*duration))),
        Target::Live(room) => Some(RouteSnapshot {
            path: format!("/live/{room}"),
            title: format!("直播间 {room} - {APP_TITLE}"),
        }),
        Target::Reading(source) => Some(match source.kind {
            ArticleKind::Article(ArticleSource::Read(id)) => RouteSnapshot {
                path: format!("/read/cv{id}"),
                title: format!("专栏 - {APP_TITLE}"),
            },
            ArticleKind::Article(ArticleSource::Opus(id)) => RouteSnapshot {
                path: format!("/opus/{id}"),
                title: format!("动态 - {APP_TITLE}"),
            },
            ArticleKind::Post(DetailTarget::Dynamic(id)) => RouteSnapshot {
                path: format!("/opus/{}", id.0),
                title: format!("动态 - {APP_TITLE}"),
            },
            ArticleKind::Post(DetailTarget::Album(id)) => RouteSnapshot {
                path: format!("/opus/{}", id.0),
                title: format!("动态 - {APP_TITLE}"),
            },
        }),
        Target::Creator(location) => Some(WebRoute::Space(location.uid).encode()),
        Target::Social(_) => Some(WebRoute::Dynamics.encode()),
        Target::Course(id) => Some(RouteSnapshot {
            path: format!("/cheese/play/ss{id}"),
            title: format!("课程 - {APP_TITLE}"),
        }),
        Target::Note(_) | Target::Offline(_) => None,
    }
}

pub(crate) fn encode_browse(route: &Browse) -> RouteSnapshot {
    match route {
        Browse::Home(home) => WebRoute::Home(*home).encode(),
        Browse::Channel(channel) => match channel {
            Channel::Rank(_) => WebRoute::Home(Home::Ranking).encode(),
            Channel::Weekly(_) => WebRoute::Home(Home::Weekly).encode(),
            Channel::Following(query) => match query.kind {
                BrowseKind::Anime => WebRoute::Home(Home::Anime).encode(),
                BrowseKind::Film => WebRoute::Home(Home::Film).encode(),
            },
            Channel::Index(IndexCategory::Anime, _) | Channel::View(BrowseKind::Anime, _) => {
                WebRoute::Home(Home::Anime).encode()
            }
            Channel::Index(IndexCategory::Film(_), _) | Channel::View(BrowseKind::Film, _) => {
                WebRoute::Home(Home::Film).encode()
            }
        },
        Browse::Social(SocialQuery {
            stream: SocialStream::Authors,
            ..
        }) => WebRoute::Following.encode(),
        Browse::Social(_) => WebRoute::Dynamics.encode(),
        Browse::Live(..) => WebRoute::Live.encode(),
        Browse::Mine => WebRoute::Mine.encode(),
        Browse::Creator(query) if query.mine => WebRoute::Mine.encode(),
        Browse::Creator(query) => WebRoute::Space(query.at.uid).encode(),
        Browse::History(_) => WebRoute::History.encode(),
        Browse::Library(query, _) => match query {
            LibraryQuery::WatchLater { .. } => WebRoute::WatchLater.encode(),
            LibraryQuery::Favorites { .. }
            | LibraryQuery::Collection(_)
            | LibraryQuery::Category(_) => WebRoute::Favorites.encode(),
            LibraryQuery::History { .. } => WebRoute::History.encode(),
        },
        Browse::Search(query) => {
            let trimmed = query.term.trim();
            if trimmed.is_empty() {
                WebRoute::Search(None).encode()
            } else {
                WebRoute::Search(Some(trimmed.to_owned())).encode()
            }
        }
    }
}

pub(crate) fn encode_state(
    browse: &Browse,
    detail_target: Option<&Target>,
    search_open: bool,
    sheet: Option<SheetRoute>,
) -> RouteSnapshot {
    if let Some(target) = detail_target
        && let Some(route) = encode_target(target)
    {
        return route;
    }
    if let Some(sheet) = sheet {
        return match sheet {
            SheetRoute::Settings => WebRoute::Settings.encode(),
            SheetRoute::Notifications => WebRoute::Notifications.encode(),
        };
    }
    if search_open {
        if let Browse::Search(query) = browse
            && !query.term.trim().is_empty()
        {
            return encode_browse(browse);
        }
        return WebRoute::Search(None).encode();
    }
    encode_browse(browse)
}

fn encode_video_link(link: &VideoLink) -> RouteSnapshot {
    let id = match &link.id {
        VideoId::Bv(bvid) => bvid.to_string(),
        VideoId::Av(aid) => format!("av{aid}"),
    };
    let mut path = format!("/video/{id}");
    let mut params = Vec::new();
    if let Some(part) = link.part {
        params.push(format!("p={part}"));
    }
    if let Some(start) = link.start.filter(|d| !d.is_zero()) {
        params.push(format!("t={}", format_seconds(start)));
    }
    if !params.is_empty() {
        path.push('?');
        path.push_str(&params.join("&"));
    }
    RouteSnapshot {
        path,
        title: format!("{id} - {APP_TITLE}"),
    }
}

fn encode_season_link(link: SeasonLink, start: Option<Duration>) -> RouteSnapshot {
    let mut path = match link {
        SeasonLink::Episode(id) => format!("/bangumi/play/ep{id}"),
        SeasonLink::Season(id) => format!("/bangumi/play/ss{id}"),
        SeasonLink::Media(id) => format!("/bangumi/media/md{id}"),
        SeasonLink::Course(id) => format!("/cheese/play/ss{id}"),
        SeasonLink::Lesson(id) => format!("/cheese/play/ep{id}"),
    };
    if let Some(duration) = start.filter(|d| !d.is_zero()) {
        path.push_str("?t=");
        path.push_str(&format_seconds(duration));
    }
    RouteSnapshot {
        path,
        title: format!("番剧 - {APP_TITLE}"),
    }
}

fn format_seconds(duration: Duration) -> String {
    let secs = duration.as_secs();
    if duration.subsec_nanos() == 0 {
        return secs.to_string();
    }
    let frac = format!("{:09}", duration.subsec_nanos());
    format!("{secs}.{}", frac.trim_end_matches('0'))
}

fn parse_seconds(raw: &str) -> Option<Duration> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        return (secs > 0 && secs <= MAX_START_SECONDS).then_some(Duration::from_secs(secs));
    }
    let secs = trimmed.parse::<f64>().ok()?;
    if !secs.is_finite() || secs <= 0.0 || secs > MAX_START_SECONDS as f64 {
        return None;
    }
    Duration::try_from_secs_f64(secs).ok()
}

fn parse_nonzero_u64(raw: &str) -> Option<NonZeroU64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

fn parse_prefixed_id(segment: &str, prefix: &str) -> Option<NonZeroU64> {
    let (head, rest) = segment.split_at_checked(prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    parse_nonzero_u64(rest)
}

fn query_param(query: &str, target: &str) -> Option<String> {
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        if key == target {
            return Some(percent_decode(value));
        }
    }
    None
}

fn percent_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_cli_targets_without_accepting_external_urls() {
        let route = |url: &str| {
            launch_route(&format!("/open?url={}", percent_encode(url))).and_then(from_link)
        };
        assert_eq!(
            route("https://search.bilibili.com/all?keyword=a%2Bb+%E8%A7%86%E9%A2%91"),
            Some(WebRoute::Search(Some("a+b 视频".into())))
        );
        assert_eq!(
            route("https://www.bilibili.com/video/BV1GJ411x7h7?p=2&t=45"),
            parse("/video/BV1GJ411x7h7?p=2&t=45")
        );
        assert_eq!(route("https://example.org/"), None);
        assert_eq!(route("file:///tmp/video.mp4"), None);
    }

    #[test]
    fn round_trips_core_routes_and_deep_links() {
        let cases = [
            "/",
            "/popular",
            "/ranking",
            "/weekly",
            "/classics",
            "/dynamics",
            "/following",
            "/live",
            "/anime",
            "/film",
            "/mine",
            "/favorites",
            "/history",
            "/watch-later",
            "/notifications",
            "/settings",
            "/search",
            "/search?q=Rust%20%E7%BC%96%E7%A8%8B",
            "/video/BV1xx411c7mD",
            "/video/BV1xx411c7mD?p=2&t=45",
            "/bangumi/play/ep123",
            "/bangumi/play/ss456",
            "/bangumi/play/ep123?t=90",
            "/live/12345",
            "/space/42",
            "/read/cv456",
            "/opus/789",
        ];
        for path in cases {
            let parsed = parse(path).unwrap_or_else(|| panic!("expected valid route for {path}"));
            let encoded = parsed.encode();
            assert_eq!(encoded.path, path, "round-trip mismatch for {path}");
            assert!(!encoded.title.is_empty());
        }
    }

    #[test]
    fn parses_aliases_trailing_slashes_and_extra_query_params() {
        assert_eq!(parse("/dynamic/789"), parse("/opus/789"));
        assert_eq!(parse("/opus/789/"), parse("/opus/789"));
        assert_eq!(
            parse("/?mode=demo&theme=dark"),
            Some(WebRoute::Home(Home::Recommended))
        );
        assert!(is_root_path("/"));
        assert!(is_root_path("/?mode=live"));
        assert!(!is_root_path("/popular"));

        let parsed_video = parse("/video/BV1xx411c7mD/?p=2&t=45&mode=live").unwrap();
        assert_eq!(parsed_video.encode().path, "/video/BV1xx411c7mD?p=2&t=45");

        let parsed_search = parse("/search?q=hello+world&mode=live").unwrap();
        assert_eq!(parsed_search, WebRoute::Search(Some("hello world".into())));
        assert_eq!(parsed_search.encode().path, "/search?q=hello%20world");

        let parsed_space = parse("/space/42/video").unwrap();
        assert_eq!(parsed_space, WebRoute::Space(NonZeroU64::new(42).unwrap()));

        assert_eq!(parse("/unknown/path"), None);
        assert_eq!(parse("/live/0"), None);
        assert_eq!(parse("/space/abc"), None);
        assert_eq!(parse("/video/notabvid"), None);
        assert_eq!(parse("/read/cv0"), None);
        assert_eq!(parse("/opus/0"), None);
    }

    #[test]
    fn extracts_navigate_event_payloads() {
        let obj = serde_json::json!({ "path": "/video/BV1xx411c7mD", "search": "?p=2&t=45" });
        assert_eq!(
            extract_navigate_path(&obj).as_deref(),
            Some("/video/BV1xx411c7mD?p=2&t=45")
        );
        let root_obj = serde_json::json!({ "path": "/", "search": "" });
        assert_eq!(extract_navigate_path(&root_obj).as_deref(), Some("/"));
        let plain = serde_json::json!("/settings");
        assert_eq!(extract_navigate_path(&plain).as_deref(), Some("/settings"));
    }

    #[test]
    fn encodes_browse_detail_search_and_sheet_priority() {
        let home = Browse::Home(Home::Recommended);
        let video = Target::Online(VideoLink {
            id: VideoId::Bv(app_core::links::Bvid::parse("BV1xx411c7mD").unwrap()),
            part: NonZeroU32::new(2),
            start: Some(Duration::from_secs(45)),
        });
        assert_eq!(
            encode_state(&home, Some(&video), true, Some(SheetRoute::Settings)).path,
            "/video/BV1xx411c7mD?p=2&t=45"
        );
        assert_eq!(
            encode_state(&home, None, true, Some(SheetRoute::Settings)).path,
            "/settings"
        );
        assert_eq!(
            encode_state(&home, None, false, Some(SheetRoute::Notifications)).path,
            "/notifications"
        );
        assert_eq!(encode_state(&home, None, true, None).path, "/search");
        assert_eq!(
            encode_state(
                &Browse::Search(nsh_client::search::Query {
                    term: "B站".into(),
                    ..Default::default()
                }),
                None,
                true,
                None,
            )
            .path,
            "/search?q=B%E7%AB%99"
        );
        assert_eq!(
            encode_state(
                &Browse::Social(SocialStream::Authors.into()),
                None,
                false,
                None
            )
            .path,
            "/following"
        );
        assert_eq!(
            encode_state(
                &Browse::Creator(
                    nsh_client::creator::Location::from(NonZeroU64::new(42).unwrap()).into()
                ),
                None,
                false,
                None
            )
            .path,
            "/space/42"
        );
    }
}
