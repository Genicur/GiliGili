use super::*;
use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU64,
    sync::Mutex,
    time::Instant,
};
use app_core::accounts::{Account, Buvid, Cookies, LoginMethod, Session, WEB_CSRF, account_cookie};
use axum::{
    extract::ConnectInfo,
    body::{Body, Bytes},
    http::{Method, Uri, header},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use serde_json::Value;
use url::Position;

const API: [(&str, &str); 8] = [
    ("api", "api.bilibili.com"),
    ("passport", "passport.bilibili.com"),
    ("live", "api.live.bilibili.com"),
    ("search", "s.search.bilibili.com"),
    ("vc", "api.vc.bilibili.com"),
    ("www", "www.bilibili.com"),
    ("member", "member.bilibili.com"),
    ("space", "space.bilibili.com"),
];
const CDN: [&str; 6] = [
    ".bilivideo.com",
    ".bilivideo.cn",
    ".bilivideo.net",
    ".akamaized.net",
    ".szbdyd.com",
    ".mountaintoys.cn",
];
const IMAGES: [&str; 3] = [".hdslb.com", ".biliimg.com", ".biliapi.net"];
const WWW: &str = "https://www.bilibili.com/";
const LIVE: &str = "https://live.bilibili.com/";
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const FAILED: StatusCode = StatusCode::BAD_GATEWAY;
type Result<T> = std::result::Result<T, StatusCode>;
type Keys = HashMap<[u8; 32], (Instant, [u8; 64])>;

pub struct Proxy {
    http: Client,
    #[cfg(test)]
    upstream: Option<Box<dyn Fn(reqwest::Request) -> reqwest::Response + Send + Sync>>,
    keys: Mutex<Keys>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Payload {
    target: String,
    method: String,
    path: String,
    account: String,
    #[serde(skip)]
    cookie: String,
    body: Option<String>,
    content_type: String,
    wbi: bool,
    binary: bool,
    raw_xml: bool,
    referer: Option<String>,
}

pub fn hostname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn valid_path(path: &str) -> bool {
    let name = path.split('?').next().unwrap_or_default();
    name.starts_with('/')
        && !name.starts_with("//")
        && !name.contains(['@', '\\'])
        && !path.chars().any(char::is_control)
        && !path.contains('#')
        && name.split('/').all(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8()
                .is_ok_and(|s| s != ".." && !s.contains(['/', '\\']) && !s.chars().any(char::is_control))
        })
}

#[derive(Clone, Copy)]
enum Scope {
    Api,
    Media,
    Short,
}

impl Scope {
    fn allowed(self, url: &Url) -> bool {
        let Some(host) = url.host_str() else { return false };
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || !hostname(host)
            || !valid_path(url.path())
        {
            return false;
        }
        match self {
            Self::Api => url.port().is_none() && API.iter().any(|(_, h)| host == *h),
            Self::Short => {
                url.port().is_none()
                    && ["bilibili.com", "b23.tv", "bili2233.cn"]
                        .iter()
                        .any(|h| host == *h || host.ends_with(&format!(".{h}")))
            }
            Self::Media => match url.port() {
                None => CDN.iter().chain(&IMAGES).any(|s| host.ends_with(s)),
                Some(port) => port >= 1024 && CDN.iter().any(|s| host.ends_with(s)),
            },
        }
    }
}

fn resource(path: &str, short: bool) -> Result<Url> {
    let rest = path.strip_prefix('/').ok_or(BAD)?;
    let (authority, sub) = rest.split_once('/').ok_or(BAD)?;
    if !authority
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
        || authority.ends_with(':')
        || !valid_path(&format!("/{sub}"))
    {
        return Err(BAD);
    }
    let url = Url::parse(&format!("https://{rest}")).map_err(|_| BAD)?;
    if short {
        if !matches!(url.host_str(), Some("b23.tv" | "bili2233.cn")) || url.port().is_some() {
            return Err(DENIED);
        }
    } else if !Scope::Media.allowed(&url)
        || authority.contains(':')
            && !CDN
                .iter()
                .any(|suffix| url.host_str().is_some_and(|h| h.ends_with(suffix)))
    {
        return Err(DENIED);
    }
    Ok(url)
}

fn referer(raw: Option<&str>, live: bool) -> String {
    raw.and_then(|s| Url::parse(s).ok())
        .filter(|u| {
            u.port().is_none()
                && u.scheme() == "https"
                && u.password().is_none()
                && u.username().is_empty()
                && u.host_str()
                    .is_some_and(|h| h == "bilibili.com" || h.ends_with(".bilibili.com"))
        })
        .map(String::from)
        .unwrap_or_else(|| if live { LIVE } else { WWW }.into())
}

impl Proxy {
    pub fn new() -> std::result::Result<Self, reqwest::Error> {
        #[expect(deprecated, reason = "Share ring across HTTP and WebSocket clients")]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = Client::builder()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(45))
            .pool_max_idle_per_host(4)
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
            .build()?;
        Ok(Self {
            http,
            keys: Mutex::default(),
            #[cfg(test)]
            upstream: None,
        })
    }

    async fn fetch(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        #[cfg(test)]
        if let Some(upstream) = &self.upstream {
            return Ok(upstream(request.build().map_err(|_| BAD)?));
        }
        request.send().await.map_err(|_| FAILED)
    }

    async fn send(
        &self,
        mut url: Url,
        scope: Scope,
        mut method: Method,
        referer: &str,
        payload: Option<&Payload>,
        range: Option<&axum::http::HeaderValue>,
    ) -> Result<reqwest::Response> {
        let origin = Url::parse(referer).map_err(|_| BAD)?.origin().ascii_serialization();
        let initial = url.origin();
        for _ in 0..=5 {
            if !scope.allowed(&url) {
                return Err(DENIED);
            }
            let mut request = self
                .http
                .request(method.clone(), url.clone())
                .header(header::REFERER, referer)
                .header(header::ORIGIN, &origin);
            if let Some(value) = range {
                request = request.header(header::RANGE, value)
            }
            if let Some(input) = payload {
                if matches!(scope, Scope::Api) && !input.cookie.is_empty() && url.origin() == initial {
                    request = request.header(header::COOKIE, &input.cookie)
                }
                if method == Method::POST
                    && let Some(body) = &input.body
                {
                    if url.origin() != initial {
                        return Err(DENIED);
                    }
                    request = request
                        .header(
                            header::CONTENT_TYPE,
                            if input.content_type == "json" {
                                "application/json; charset=UTF-8"
                            } else {
                                "application/x-www-form-urlencoded; charset=UTF-8"
                            },
                        )
                        .body(body.clone());
                }
            }
            let response = self.fetch(request).await?;
            let status = response.status().as_u16();
            if !matches!(status, 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            if matches!(scope, Scope::Api) && url.host_str() == Some("passport.bilibili.com") {
                return Err(DENIED);
            }
            let target = header(response.headers(), "location");
            if target.is_empty() {
                return Err(FAILED);
            }
            url = url.join(target).map_err(|_| DENIED)?;
            if status == 303 || (matches!(status, 301 | 302) && method == Method::POST) {
                method = Method::GET
            }
        }
        Err(FAILED)
    }

    async fn keys(&self, input: &Payload, refresh: bool) -> Result<[u8; 64]> {
        let id: [u8; 32] = ring::digest::digest(&ring::digest::SHA256, input.cookie.as_bytes())
            .as_ref()
            .try_into()
            .map_err(|_| FAILED)?;
        if !refresh
            && let Some((time, key)) = self.keys.lock().unwrap_or_else(|e| e.into_inner()).get(&id)
            && time.elapsed() < Duration::from_secs(1800)
        {
            return Ok(*key);
        }
        let nav = Url::parse("https://api.bilibili.com/x/web-interface/nav").map_err(|_| FAILED)?;
        let response = self.send(nav, Scope::Api, Method::GET, WWW, Some(input), None).await?;
        let data: Value =
            serde_json::from_slice(&limited(response, 1024 * 1024).await?).map_err(|_| FAILED)?;
        let mut key = [0; 64];
        for (field, chunk) in ["img_url", "sub_url"].into_iter().zip(key.as_chunks_mut::<32>().0) {
            let stem = data["data"]["wbi_img"][field]
                .as_str()
                .and_then(|s| s.rsplit('/').next())
                .and_then(|s| s.split('.').next())
                .filter(|s| s.len() == 32 && s.is_ascii())
                .ok_or(FAILED)?;
            chunk.copy_from_slice(stem.as_bytes());
        }
        let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        if keys.len() >= 64 {
            keys.clear()
        }
        keys.insert(id, (Instant::now(), key));
        Ok(key)
    }

    async fn execute(&self, input: Payload) -> Result<Value> {
        if !valid_path(&input.path) {
            return Err(BAD);
        }
        let method = match input.method.to_ascii_uppercase().as_str() {
            "" | "GET" => Method::GET,
            "HEAD" => Method::HEAD,
            "POST" => Method::POST,
            _ => return Err(BAD),
        };
        let target = if input.target.is_empty() {
            "api"
        } else {
            input.target.as_str()
        };
        let referer = referer(input.referer.as_deref(), target == "live");
        let (url, scope) = match target {
            "shortlink" => {
                let reply = self
                    .send(resource(&input.path, true)?, Scope::Short, Method::GET, WWW, None, None)
                    .await?;
                let body = json!({
                    "code": 0,
                    "message": "0",
                    "data": { "url": reply.url().as_str() }
                });
                return Ok(json!({
                    "ok": true,
                    "status": reply.status().as_u16(),
                    "body": body.to_string()
                }));
            }
            "media" | "subtitle" => (resource(&input.path, false)?, Scope::Media),
            _ => {
                let host = API.iter().find(|(k, _)| *k == target).ok_or(BAD)?.1;
                (
                    Url::parse(&format!("https://{host}{}", input.path)).map_err(|_| BAD)?,
                    Scope::Api,
                )
            }
        };
        let signed = input.wbi && matches!(scope, Scope::Api);
        for refresh in [false, true] {
            let mut endpoint = url.clone();
            if signed {
                let keys = self.keys(&input, refresh).await?;
                let pairs: Vec<_> =
                    url.query_pairs().filter(|(k, _)| k != "wts" && k != "w_rid").collect();
                let query = wire::signed_query(
                    pairs
                        .iter()
                        .map(|(k, v)| (k.as_ref(), v.replace(['!', '\'', '(', ')', '*'], ""))),
                    &keys,
                    now(),
                );
                endpoint.query_pairs_mut().clear().extend_pairs(query);
            }
            let reply = self
                .send(endpoint, scope, method.clone(), &referer, Some(&input), None)
                .await?;
            let status = reply.status().as_u16();
            let bytes = limited(reply, 12 * 1024 * 1024).await?;
            let mut body = if input.binary {
                STANDARD.encode(bytes)
            } else {
                String::from_utf8_lossy(&bytes).into_owned()
            };
            if signed
                && !refresh
                && !input.binary
                && matches!(
                    serde_json::from_str::<Value>(&body)
                        .ok()
                        .and_then(|v| v["code"].as_i64()),
                    Some(-352 | -403)
                )
            {
                continue;
            }
            if !input.binary
                && !input.raw_xml
                && target == "api"
                && url.path() == "/x/v1/dm/list.so"
                && url.query_pairs().any(|(k, v)| k == "format" && v == "json")
                && body.trim_start().starts_with('<')
            {
                body = danmaku(&body)?;
            }
            let ok = status < if input.binary { 400 } else { 500 };
            return Ok(json!({"ok":ok,"status":status,"body":body}));
        }
        Err(FAILED)
    }
}

async fn limited(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
        if chunk.len() > limit - data.len() {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

fn danmaku(xml: &str) -> Result<String> {
    let doc = roxmltree::Document::parse(xml).map_err(|_| FAILED)?;
    let mut items = Vec::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("d")) {
        let Some(p) = node.attribute("p") else { continue };
        let parts: Vec<_> = p.split(',').take(8).collect();
        if parts.len() < 8 {
            continue;
        }
        let number = |i: usize, default: i64| parts[i].parse::<i64>().unwrap_or(default);
        items.push(json!({
            "time": parts[0].parse::<f64>().unwrap_or_default(),
            "mode": number(1, 1),
            "size": number(2, 25),
            "color": number(3, 0xffffff),
            "sentAt": number(4, 0),
            "pool": number(5, 0),
            "senderHash": parts[6],
            "id": parts[7],
            "text": node.text().unwrap_or_default()
        }));
    }
    Ok(json!({"code":0,"message":"0","data":items}).to_string())
}

fn merge_qr_cookies(headers: &HeaderMap, redirect_url: Option<&str>) -> Option<Cookies> {
    let mut merged = BTreeMap::new();
    for value in headers.get_all(header::SET_COOKIE) {
        if let Some((name, value)) = value.to_str().ok()?.split(';').next()?.split_once('=')
            && !value.is_empty()
        {
            merged.insert(name.trim().to_owned(), value.trim().to_owned());
        }
    }
    if let Some(url) = redirect_url.and_then(|raw| Url::parse(raw).ok()) {
        for (key, value) in url.query_pairs() {
            merged.entry(key.into_owned()).or_insert_with(|| value.into_owned());
        }
    }
    let pairs: Vec<_> = merged.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
    Cookies::from_pairs(pairs.iter().map(String::as_str))
}

fn replace_csrf(raw: &mut String, csrf: Option<&str>) -> Result<()> {
    if !raw.contains(WEB_CSRF) {
        return Ok(());
    }
    let mut fields = Vec::new();
    for field in raw.split('&') {
        match field.split_once('=') {
            Some((key @ ("csrf" | "csrf_token" | "biliCSRF"), WEB_CSRF)) => {
                let value = csrf.ok_or(DENIED)?;
                let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
                fields.push(format!("{key}={encoded}"));
            }
            _ => fields.push(field.to_owned()),
        }
    }
    *raw = fields.join("&");
    Ok(())
}

fn success(body: Value) -> Value {
    json!({"ok":true, "status":200, "body":body.to_string()})
}

impl Proxy {
    async fn authorized(&self, pool: sessions::Pool, mut input: Payload) -> Result<Value> {
        if input.target == "session" {
            if input.method != "POST" {
                return Err(BAD);
            }
            let reply = pool
                .change(input.path, input.account, input.body.unwrap_or_default())
                .await?;
            return Ok(success(reply));
        }
        let path = input.path.split('?').next().unwrap_or_default();
        if input.target == "passport" {
            match (input.method.as_str(), path) {
                (
                    "GET",
                    "/x/passport-login/web/qrcode/generate" | "/x/passport-login/web/qrcode/poll",
                ) => {
                    return self.qr(&pool, &input.path).await;
                }
                ("POST", "/login/exit/v2") if !input.account.is_empty() => {
                    input.body = Some(format!("biliCSRF={WEB_CSRF}"));
                    input.content_type = "form".into();
                }
                ("GET", "/x/safecenter/user_login_devices") => {}
                _ => return Err(DENIED),
            }
        }
        let spi = input.target == "api" && path == "/x/frontend/finger/spi";
        if !matches!(input.target.as_str(), "shortlink" | "media" | "subtitle") {
            let (cookie, csrf) = pool.credentials(std::mem::take(&mut input.account)).await?;
            input.cookie = cookie;
            if let Some((endpoint, raw)) = input.path.split_once('?')
                && raw.contains(WEB_CSRF)
            {
                let mut query = raw.to_owned();
                replace_csrf(&mut query, csrf.as_deref())?;
                input.path = format!("{endpoint}?{query}");
            }
            if let Some(body) = input.body.as_mut()
                && input.content_type != "json"
            {
                replace_csrf(body, csrf.as_deref())?;
            }
        }
        let result = self.execute(input).await?;
        if spi
            && let Some(data) = result["body"]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            let data = &data["data"];
            if let Some(id) = data["b_3"].as_str().and_then(Buvid::parse)
                && let Some(guest) =
                    data["b_4"].as_str().and_then(|value| id.with_guest(value, None, now()))
                && let Some(cookie) = account_cookie(None, Some(&guest))
            {
                pool.guest(cookie.to_str().map_err(|_| FAILED)?.to_owned()).await?;
            }
        }
        Ok(result)
    }

    async fn qr(&self, pool: &sessions::Pool, path: &str) -> Result<Value> {
        let mut url = Url::parse("https://passport.bilibili.com/x/passport-login/web/qrcode/generate")
            .map_err(|_| FAILED)?;
        let poll = path.starts_with("/x/passport-login/web/qrcode/poll");
        let key = if poll {
            let key = url::form_urlencoded::parse(path.split_once('?').ok_or(BAD)?.1.as_bytes())
                .find(|(k, _)| k == "qrcode_key")
                .map(|(_, v)| v.into_owned())
                .ok_or(BAD)?;
            let key = pool.challenge_key(key).await?;
            url.set_path("/x/passport-login/web/qrcode/poll");
            url.query_pairs_mut().append_pair("qrcode_key", &key);
            key
        } else {
            String::new()
        };
        let response = self.send(url, Scope::Api, Method::GET, WWW, None, None).await?;
        let headers = response.headers().clone();
        let root: Value =
            serde_json::from_slice(&limited(response, 1024 * 1024).await?).map_err(|_| FAILED)?;
        let code = root["code"].as_i64().ok_or(FAILED)?;
        if code != 0 {
            return Ok(success(json!({"code":code})));
        }
        let data = &root["data"];
        if !poll {
            let challenge = data["qrcode_key"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 512)
                .ok_or(FAILED)?;
            let challenge = pool.challenge(challenge.to_owned()).await?;
            return Ok(success(json!({"code":0,"data":{"url":data["url"],"qrcode_key":challenge}})));
        }
        let code = data["code"].as_i64().ok_or(FAILED)?;
        if code != 0 {
            return Ok(success(json!({"code":0,"data":{"code":code}})));
        }
        let cookies = merge_qr_cookies(&headers, data["url"].as_str()).ok_or(FAILED)?;
        let reply = self
            .execute(Payload {
                path: "/x/web-interface/nav".into(),
                cookie: cookies.encoded(None),
                ..Payload::default()
            })
            .await?;
        let nav: Value =
            serde_json::from_str(reply["body"].as_str().ok_or(FAILED)?).map_err(|_| FAILED)?;
        if nav["code"] != 0 || nav["data"]["isLogin"] != true {
            return Err(FAILED);
        }
        let mid = nav["data"]["mid"].as_u64().and_then(NonZeroU64::new).ok_or(FAILED)?;
        let name = nav["data"]["uname"].as_str().unwrap_or("B站用户").to_owned();
        let account = Account { mid, name, method: LoginMethod::App };
        let grant = pool.confirm(key, Session::new(account, cookies, None)).await?;
        Ok(success(json!({"code":0,"data":{"code":0,"grant":grant}})))
    }
}

pub async fn api(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let pool = match app.sessions.get(peer.ip(), &headers) {
        Ok(pool) => pool,
        Err(status) => return error(status, "网页会话已过期，请刷新页面"),
    };
    let Ok(input) = serde_json::from_slice::<Payload>(&body) else {
        return error(BAD, "无效的代理请求");
    };
    match tokio::time::timeout(Duration::from_secs(60), app.proxy.authorized(pool, input)).await {
        Ok(Ok(reply)) => Json(reply).into_response(),
        Ok(Err(status)) => error(status, "代理请求失败"),
        Err(_) => error(StatusCode::GATEWAY_TIMEOUT, "代理请求超时"),
    }
}

fn split_ref(query: &str) -> (String, bool) {
    let mut live = false;
    let parts = query
        .split('&')
        .filter(|s| {
            if let Some(value) = s.strip_prefix("__ref=") {
                live |= value.eq_ignore_ascii_case("live");
                false
            } else {
                !s.is_empty()
            }
        })
        .collect::<Vec<_>>();
    (parts.join("&"), live)
}

fn rewrite_uri(base: &Url, s: &str, live: bool) -> Option<String> {
    let mut url = base.join(s).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if !Scope::Media.allowed(&url) {
        return None;
    }
    let (mut query, marked) = split_ref(url.query().unwrap_or_default());
    if live || marked {
        if !query.is_empty() {
            query.push('&')
        }
        query.push_str("__ref=live");
    }
    let mut result = format!("/bili-media/{}", &url[Position::BeforeHost..Position::AfterPath]);
    if !query.is_empty() {
        result.push('?');
        result.push_str(&query)
    }
    Some(result)
}

fn playlist(base: &Url, body: &str, live: bool) -> String {
    let mut output = String::new();
    let mut pending = String::new();
    'lines: for line in body.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXTINF:")
            || line.starts_with("#EXT-X-STREAM-INF:")
            || line.starts_with("#EXT-X-BYTERANGE:")
        {
            pending.push_str(line);
            pending.push('\n');
            continue;
        }
        if line.starts_with('#') {
            let mut rest = line;
            let mut tag = String::new();
            while let Some((prefix, value)) = rest.split_once("URI=\"") {
                let Some((uri, tail)) = value.split_once('"') else {
                    continue 'lines;
                };
                let Some(mapped) = rewrite_uri(base, uri, live) else {
                    continue 'lines;
                };
                tag.push_str(prefix);
                tag.push_str("URI=\"");
                tag.push_str(&mapped);
                tag.push('"');
                rest = tail;
            }
            output.push_str(&tag);
            output.push_str(rest);
            output.push('\n');
        } else {
            if let Some(uri) = rewrite_uri(base, line, live) {
                output.push_str(&pending);
                output.push_str(&uri);
                output.push('\n');
            }
            pending.clear();
        }
    }
    output
}

pub async fn media(
    State(app): State<App>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response> {
    let mut url = resource(uri.path().strip_prefix("/bili-media").ok_or(BAD)?, false)?;
    let (query, marked) = split_ref(uri.query().unwrap_or_default());
    url.set_query((!query.is_empty()).then_some(&query));
    let live = marked
        || header(&headers, "x-bili-ref") == "live"
        || ["/live-bvc/", "/live-qn/", "/live-h5/"]
            .iter()
            .any(|s| url.path().contains(s));
    let reply = app
        .proxy
        .send(
            url,
            Scope::Media,
            method.clone(),
            if live { LIVE } else { WWW },
            None,
            headers.get(header::RANGE),
        )
        .await?;
    let status = reply.status();
    let final_url = reply.url().clone();
    let content = header(reply.headers(), "content-type");
    if status == StatusCode::OK
        && method != Method::HEAD
        && (content.to_ascii_lowercase().contains("mpegurl")
            || uri.path().ends_with(".m3u8")
            || final_url.path().ends_with(".m3u8"))
    {
        let data = limited(reply, 4 * 1024 * 1024).await?;
        let mapped = playlist(&final_url, &String::from_utf8_lossy(&data), live);
        if mapped.is_empty() {
            return Err(FAILED);
        }
        return Ok((
            [
                (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            mapped,
        )
            .into_response());
    }
    let mut out = Response::builder().status(status).header(
        header::CACHE_CONTROL,
        if live {
            "no-store"
        } else if app.access.gated() {
            "private, max-age=300"
        } else {
            "public, max-age=300"
        },
    );
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(value) = reply.headers().get(&name) {
            out = out.header(name, value)
        }
    }
    out.body(if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(reply.bytes_stream())
    })
    .map_err(|_| FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn qr_and_logout_keep_credentials_on_server() {
        use app_core::accounts::LoginRequest;
        use storage::accounts::AccountStore;

        let root = tempfile::tempdir().unwrap();
        let database = root.path().join(AccountStore::FILENAME);
        let desktop = AccountStore::open(&database).unwrap();
        let pool = sessions::Pool::new(sessions::Database::Desktop(database))
            .await
            .unwrap();
        let mut proxy = Proxy::new().unwrap();
        proxy.upstream = Some(Box::new(|request| {
            let mut response = axum::http::Response::builder();
            let body = match request.url().path() {
                "/x/passport-login/web/qrcode/generate" => {
                    json!({"code":0,"data":{"url":"https://example.org/scan","qrcode_key":"test-key"}})
                }
                "/x/passport-login/web/qrcode/poll" => {
                    assert_eq!(request.url().query(), Some("qrcode_key=test-key"));
                    response = response.header(header::SET_COOKIE, "SESSDATA=private-id; HttpOnly");
                    json!({"code":0,"data":{"code":0,"url":"https://example.org/?bili_jct=test-csrf","refresh_token":"private-refresh"}})
                }
                "/x/web-interface/nav" => {
                    assert!(header(request.headers(), "cookie").contains("SESSDATA=private-id"));
                    json!({"code":0,"data":{"mid":42,"uname":"Fixture","isLogin":true}})
                }
                "/login/exit/v2" => {
                    assert!(header(request.headers(), "cookie").contains("SESSDATA=private-id"));
                    assert_eq!(request.body().unwrap().as_bytes().unwrap(), b"biliCSRF=test-csrf");
                    json!({"code":0})
                }
                _ => panic!("unexpected endpoint"),
            };
            response.body(body.to_string()).unwrap().into()
        }));
        let qr = |path: &str| Payload {
            method: "GET".into(),
            target: "passport".into(),
            path: format!("/x/passport-login/web/qrcode/{path}"),
            ..Default::default()
        };
        let generated = proxy.authorized(pool.clone(), qr("generate")).await.unwrap();
        let data: Value = serde_json::from_str(generated["body"].as_str().unwrap()).unwrap();
        let challenge = data["data"]["qrcode_key"].as_str().unwrap();
        assert_ne!(challenge, "test-key");
        assert!(
            proxy
                .authorized(pool.clone(), qr("poll?qrcode_key=test-key"))
                .await
                .is_err()
        );
        let poll = || proxy.authorized(pool.clone(), qr(&format!("poll?qrcode_key={challenge}")));
        let reply = poll().await.unwrap();
        for secret in ["private-id", "test-csrf", "private-refresh"] {
            assert!(!reply.to_string().contains(secret));
        }
        assert!(poll().await.is_err());
        let body: Value = serde_json::from_str(reply["body"].as_str().unwrap()).unwrap();
        let reference = body["data"]["grant"]["reference"].as_str().unwrap().to_owned();
        assert!(desktop.accounts().unwrap().is_empty());
        let saved = pool
            .change("/login".into(), reference, serde_json::to_string(&LoginRequest::Add).unwrap())
            .await
            .unwrap();
        assert_eq!(desktop.accounts().unwrap()[0].mid.get(), 42);
        let account = saved["directory"]["accounts"][0]["reference"]
            .as_str()
            .unwrap()
            .to_owned();
        proxy
            .authorized(
                pool.clone(),
                Payload {
                    account: account.clone(),
                    method: "POST".into(),
                    target: "passport".into(),
                    path: "/login/exit/v2".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        pool.change("/forget".into(), account, String::new()).await.unwrap();
        assert!(desktop.accounts().unwrap().is_empty());
    }

    #[tokio::test]
    async fn signing_cache_is_per_account_and_refreshes_once() {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        let mut proxy = Proxy::new().unwrap();
        let loads = Arc::new(AtomicUsize::new(0));
        let seen = loads.clone();
        proxy.upstream = Some(Box::new(move |request| {
            let cookie = header(request.headers(), "cookie");
            let body = if request.url().path() == "/x/web-interface/nav" {
                seen.fetch_add(1, Relaxed);
                let key = if cookie == "user=a" { "a" } else { "b" }.repeat(32);
                json!({"data":{"wbi_img":{"img_url":key, "sub_url":key}}})
            } else {
                assert!(request.url().query_pairs().any(|(k, _)| k == "w_rid"));
                json!({"code": if request.url().path() == "/retry" { -352 } else { 0 }})
            };
            axum::http::Response::new(body.to_string()).into()
        }));
        let payload = |user: &str, path: &str| Payload {
            cookie: user.into(),
            wbi: true,
            path: path.into(),
            ..Payload::default()
        };
        for user in ["user=a", "user=b", "", "user=a"] {
            proxy.execute(payload(user, "/info")).await.unwrap();
        }
        assert_eq!(loads.load(Relaxed), 3);
        let reply = proxy.execute(payload("user=a", "/retry")).await.unwrap();
        assert_eq!(reply["body"], r#"{"code":-352}"#);
        assert_eq!(loads.load(Relaxed), 4);
    }

    #[tokio::test]
    async fn api_redirects_keep_cookies_on_the_initial_origin() {
        let mut proxy = Proxy::new().unwrap();
        proxy.upstream = Some(Box::new(|request| {
            if request.url().host_str() == Some("api.bilibili.com") {
                assert_eq!(header(request.headers(), "cookie"), "user=a");
                return axum::http::Response::builder()
                    .status(302)
                    .header("location", "https://api.live.bilibili.com/next")
                    .body("")
                    .unwrap()
                    .into();
            }
            assert!(!request.headers().contains_key(header::COOKIE));
            axum::http::Response::new(vec![0, 1, 255]).into()
        }));
        let reply = proxy
            .execute(Payload {
                path: "/binary".into(),
                cookie: "user=a".into(),
                binary: true,
                ..Payload::default()
            })
            .await
            .unwrap();
        assert_eq!(reply["body"], "AAH/");
    }

    #[tokio::test]
    async fn live_media_preserves_the_upstream_query_and_maps_relative_segments() {
        use reqwest::ResponseBuilderExt;
        let mut options = Options::parse_from(["web"]);
        options.dist = Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../nsh/web"));
        let mut app = Server::new(&options).unwrap();
        Arc::get_mut(&mut app).unwrap().proxy.upstream = Some(Box::new(|req| {
            assert_eq!(req.url().as_str(), "https://live.bilivideo.com/room/index.m3u8?v=a%2Fb");
            assert_eq!(header(req.headers(), "referer"), LIVE);
            assert_eq!(header(req.headers(), "origin"), "https://live.bilibili.com");
            axum::http::Response::builder()
                .url(req.url().clone())
                .body("#EXTM3U\n#EXTINF:2,\nsegment.ts\n")
                .unwrap()
                .into()
        }));
        let uri = "/bili-media/live.bilivideo.com/room/index.m3u8?v=a%2Fb&__ref=live"
            .parse()
            .unwrap();
        let reply = media(State(app), Method::GET, uri, HeaderMap::new()).await.unwrap();
        assert_eq!(header(reply.headers(), "cache-control"), "no-cache");
        let bytes = axum::body::to_bytes(reply.into_body(), 4096).await.unwrap();
        assert!(bytes.ends_with(b"/bili-media/live.bilivideo.com/room/segment.ts?__ref=live\n"));
    }

    #[test]
    fn media_and_short_links_use_distinct_hosts() {
        assert!(resource("/b23.tv/abc", true).is_ok());
        assert!(resource("/b23.tv/abc", false).is_err());
        assert!(resource("/live.bilivideo.com:8443/stream", false).is_ok());
        assert!(resource("/i0.hdslb.com:8443/image", false).is_err());
        assert!(resource("/i0.hdslb.com:443/image", false).is_err());
        assert!(resource("/cdn.bilivideo.com:443/stream", false).is_ok());
        assert!(resource("/cdn.bilivideo.com.example.org/video", false).is_err());
        assert!(!valid_path("/x/%2e%2e/foo"));
    }

    #[test]
    fn invalid_playlist_entries_do_not_discard_valid_segments() {
        let base = Url::parse("https://live.bilivideo.com/list.m3u8").unwrap();
        let body = r##"#EXTM3U
#EXT-X-MAP:URI="init.m4s"
#EXT-X-KEY:METHOD=AES-128,URI="https://example.org/key"
#EXTINF:1,
https://example.org/1.ts
#EXTINF:2,
2.ts
"##;
        let result = playlist(&base, body, false);
        assert!(result.contains("URI=\"/bili-media/live.bilivideo.com/init.m4s\""));
        assert!(result.ends_with("#EXTINF:2,\n/bili-media/live.bilivideo.com/2.ts\n"));
        assert!(!result.contains("example.org"));
        assert!(!result.contains("#EXTINF:1,"));
    }

    #[test]
    fn live_playlist_preserves_signed_queries_and_rewrites_keys() {
        let base = Url::parse("https://live.bilivideo.com/path/list.m3u8").unwrap();
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n#EXTINF:2,\nseg.ts?v=a%2Fb\n#EXTINF:3,\nhttps://example.org/video\n";
        let mapped = playlist(&base, text, true);
        assert!(mapped.contains("URI=\"/bili-media/live.bilivideo.com/path/key?__ref=live\""));
        assert!(
            mapped.ends_with(
                "#EXTINF:2,\n/bili-media/live.bilivideo.com/path/seg.ts?v=a%2Fb&__ref=live\n"
            )
        );
        assert_eq!(split_ref("v=a%2Fb&__ref=live"), ("v=a%2Fb".into(), true));
    }

    #[test]
    fn danmaku_preserves_ids_and_xml_text() {
        let body =
            danmaku(r#"<i><d p="1.5,1,25,255,10,0,hash,1234567890123456789">a&amp;b</d></i>"#).unwrap();
        let reply: Value = serde_json::from_str(&body).unwrap();
        let item = &reply["data"][0];
        assert_eq!(item["id"], "1234567890123456789");
        assert_eq!(item["time"], 1.5);
        assert_eq!(item["text"], "a&b");
        assert!(danmaku("<bad>").is_err());
    }
}
