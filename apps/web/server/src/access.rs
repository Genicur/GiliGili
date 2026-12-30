use super::*;
use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::Instant};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, Request},
    http::{Method, HeaderValue, Uri},
    middleware::Next,
    response::{Html, Redirect},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;

const TTL: u64 = 30 * 86400;
const NAME: &str = "giligili_gate";
pub struct Access {
    public: bool,
    trust: bool,
    origin: Option<String>,
    key: Option<hmac::Key>,
    failures: Mutex<HashMap<IpAddr, (Instant, u8)>>,
}

pub fn lan(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || matches!(v.octets(), [100, 64..=127, _, _])
        }
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    }
}

fn gate_key(passcode: &str) -> hmac::Key {
    let seed = hmac::Key::new(hmac::HMAC_SHA256, b"giligili-nsh-web-gate-v1");
    hmac::Key::new(hmac::HMAC_SHA256, hmac::sign(&seed, passcode.as_bytes()).as_ref())
}

impl Access {
    pub fn new(opts: &Options) -> Result<Self, &'static str> {
        let token = opts
            .passcode
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| env::var("GILIGILI_WEB_TOKEN").ok());
        let key = token.as_deref().filter(|s| !s.is_empty()).map(gate_key);
        let origin = opts
            .allowed_origin
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| {
                Url::parse(s)
                    .ok()
                    .filter(|url| {
                        matches!(url.scheme(), "http" | "https")
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.path() == "/"
                            && url.query().is_none()
                            && url.fragment().is_none()
                    })
                    .map(|url| url.origin().ascii_serialization())
                    .ok_or("无效的跨域来源")
            })
            .transpose()?;
        Ok(Self {
            public: opts.allow_public,
            trust: opts.trust_proxy,
            origin,
            key,
            failures: Mutex::default(),
        })
    }

    pub fn gated(&self) -> bool {
        self.key.is_some()
    }

    fn client(&self, peer: SocketAddr, h: &HeaderMap) -> IpAddr {
        if self.trust
            && let Some(ip) = header(h, "x-forwarded-for")
                .split(',')
                .next()
                .and_then(|s| s.trim().parse().ok())
        {
            return ip;
        }
        peer.ip()
    }
    fn secure(&self, h: &HeaderMap) -> &'static str {
        if self.trust && header(h, "x-forwarded-proto").split(',').next() == Some("https") {
            "; Secure"
        } else {
            ""
        }
    }
    fn authorized(&self, h: &HeaderMap) -> bool {
        let Some(key) = &self.key else { return true };
        let Some(token) = header(h, "cookie")
            .split(';')
            .find_map(|s| s.trim().strip_prefix("giligili_gate="))
        else {
            return false;
        };
        let Some((payload, sig)) = token.rsplit_once('.') else {
            return false;
        };
        let Some(exp) = payload
            .strip_prefix("v1.")
            .and_then(|s| s.split_once('.'))
            .and_then(|(v, _)| v.parse::<u64>().ok())
        else {
            return false;
        };
        exp > now()
            && URL_SAFE_NO_PAD
                .decode(sig)
                .is_ok_and(|bytes| hmac::verify(key, payload.as_bytes(), &bytes).is_ok())
    }
}

fn same_origin(h: &HeaderMap) -> bool {
    if header(h, "sec-fetch-site") == "cross-site" {
        return false;
    }
    let Some(value) = h.get("origin") else { return true };
    let Some(origin) = value.to_str().ok().and_then(|s| Url::parse(s).ok()) else {
        return false;
    };
    matches!(origin.scheme(), "http" | "https")
        && Url::parse(&format!("{}://{}", origin.scheme(), header(h, "host")))
            .is_ok_and(|host| host.origin() == origin.origin())
}

pub async fn guard(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let access = &app.access;
    let headers = req.headers();
    if !access.public && !lan(access.client(peer, headers)) {
        return error(StatusCode::FORBIDDEN, "仅允许局域网访问");
    }
    let origin = headers
        .get("origin")
        .filter(|v| access.origin.as_deref().is_some_and(|s| s == *v))
        .cloned();
    let path = req.uri().path();
    let browser_route =
        super::assets::spa(path) && !header(headers, "accept").contains("application/json");
    let mut response = if origin.is_none() && !same_origin(headers) {
        error(StatusCode::FORBIDDEN, "不允许的跨站请求")
    } else if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else if !matches!(path, "/healthz" | "/_gate" | "/_gate/login") && !access.authorized(headers) {
        if matches!(*req.method(), Method::GET | Method::HEAD) && browser_route {
            let next = percent_encoding::utf8_percent_encode(
                req.uri().path_and_query().map_or("/", |v| v.as_str()),
                percent_encoding::NON_ALPHANUMERIC,
            );
            (StatusCode::FOUND, [("location", format!("/_gate?next={next}"))]).into_response()
        } else {
            error(StatusCode::UNAUTHORIZED, "未通过访问口令验证")
        }
    } else {
        next.run(req).await
    };
    let headers = response.headers_mut();
    headers
        .entry("cache-control")
        .or_insert(HeaderValue::from_static("no-store"));
    headers.append("vary", HeaderValue::from_static("Origin"));
    if let Some(origin) = origin {
        headers.insert("access-control-allow-origin", origin);
        headers.insert("access-control-allow-credentials", HeaderValue::from_static("true"));
        headers.insert(
            "access-control-allow-methods",
            HeaderValue::from_static("GET, HEAD, POST, OPTIONS"),
        );
        headers.insert(
            "access-control-allow-headers",
            HeaderValue::from_static("Content-Type, Range, X-Bili-Ref, X-Gili-Session"),
        );
        headers.insert(
            "access-control-expose-headers",
            HeaderValue::from_static("Content-Length, Content-Range, Accept-Ranges"),
        );
    }
    response
}

fn safe_next(path: &str) -> &str {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.starts_with("/_gate")
        || path.contains('\\')
        || path.bytes().any(|b| !b.is_ascii_graphic())
        || path.parse::<Uri>().is_err()
    {
        "/"
    } else {
        path
    }
}
fn form(next: &str, err: &str) -> Html<String> {
    let escaped = safe_next(next)
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Html(
        include_str!("gate.html")
            .replace("${errHtml}", err)
            .replace("${safeNext}", &escaped),
    )
}

pub async fn page(uri: Uri) -> Html<String> {
    let next = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "next")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    form(&next, "")
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Login {
    passcode: String,
    next: String,
}

pub async fn login(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    let access = &app.access;
    let Some(key) = &access.key else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let ip = access.client(peer, &h);
    let json = header(&h, "content-type").contains("application/json");
    let input = if json {
        let Ok(data) = serde_json::from_slice::<Login>(&body) else {
            return error(StatusCode::BAD_REQUEST, "无效的登录请求");
        };
        data
    } else {
        let mut data = Login::default();
        for (k, v) in url::form_urlencoded::parse(&body) {
            match k.as_ref() {
                "passcode" => data.passcode = v.into_owned(),
                "next" => data.next = v.into_owned(),
                _ => {}
            }
        }
        data
    };
    let next = safe_next(&input.next);
    let mut failures = access.failures.lock().unwrap_or_else(|e| e.into_inner());
    failures.retain(|_, (start, _)| start.elapsed() < Duration::from_secs(300));
    if failures.get(&ip).is_some_and(|(_, n)| *n >= 10)
        || failures.len() >= 1024 && !failures.contains_key(&ip)
    {
        return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "300")], "请稍后重试").into_response();
    }
    let candidate = gate_key(&input.passcode);
    if hmac::verify(key, b"login", hmac::sign(&candidate, b"login").as_ref()).is_err() {
        failures.entry(ip).or_insert((Instant::now(), 0)).1 += 1;
        return if json {
            error(StatusCode::UNAUTHORIZED, "访问口令错误")
        } else {
            (
                StatusCode::UNAUTHORIZED,
                form(next, "<p class=\"err\" role=\"alert\">访问口令错误，请重试</p>"),
            )
                .into_response()
        };
    }
    failures.remove(&ip);
    drop(failures);
    let mut nonce = [0u8; 12];
    if SystemRandom::new().fill(&mut nonce).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let payload = format!("v1.{}.{}", now() + TTL, URL_SAFE_NO_PAD.encode(nonce));
    let signature = URL_SAFE_NO_PAD.encode(hmac::sign(key, payload.as_bytes()));
    let cookie = format!(
        "{NAME}={payload}.{signature}; HttpOnly; SameSite=Strict; Path=/; Max-Age={TTL}{}",
        access.secure(&h)
    );
    let response = if json {
        Json(json!({"ok":true,"next":next})).into_response()
    } else {
        Redirect::to(next).into_response()
    };
    ([("set-cookie", cookie)], response).into_response()
}

pub async fn logout(State(app): State<App>, h: HeaderMap) -> Response {
    (
        [(
            "set-cookie",
            format!(
                "{NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0{}",
                app.access.secure(&h)
            ),
        )],
        Json(json!({"ok":true})),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_access_covers_local_ipv4_ipv6_and_mapped_addresses() {
        for ip in [
            "127.0.0.1",
            "172.16.0.1",
            "100.127.255.254",
            "::ffff:192.168.1.1",
            "fd00::1",
            "fe80::1",
            "::1",
        ] {
            assert!(lan(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "172.32.0.1",
            "100.128.0.1",
            "203.0.113.1",
            "::ffff:203.0.113.1",
            "2001:db8::1",
        ] {
            assert!(!lan(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn gate_preserves_local_navigation() {
        assert_eq!(safe_next("/open?url=BV123"), "/open?url=BV123");
        assert_eq!(safe_next("//example.org"), "/");
        assert_eq!(safe_next("/_gate/login"), "/");
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("localhost:8787"));
        headers.insert("origin", HeaderValue::from_static("http://localhost:8787"));
        assert!(same_origin(&headers));
        headers.insert("origin", HeaderValue::from_static("http://localhost:9090"));
        assert!(!same_origin(&headers));
    }
}
