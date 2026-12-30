use super::*;
use axum::http::Method;
use reqwest::{Client, redirect::Policy};
use serde_json::Value;

struct Site {
    base: String,
    client: Client,
    task: tokio::task::JoinHandle<()>,
}

impl Site {
    async fn start(flags: &[&str]) -> Self {
        let mut options = Options::parse_from(
            ["web", "--passcode", "family"].into_iter().chain(flags.iter().copied()),
        );
        options.dist = if cfg!(feature = "embedded") {
            None
        } else {
            Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../nsh/web"))
        };
        let server = Server::new(&options).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let service = router(server).into_make_service_with_connect_info::<SocketAddr>();
        let task = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        Self { base, client, task }
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.client.request(method, format!("{}{path}", self.base))
    }

    fn login(&self, passcode: &str) -> reqwest::RequestBuilder {
        self.request(Method::POST, "/_gate/login")
            .header("content-type", "application/json")
            .body(json!({"passcode":passcode,"next":"/history"}).to_string())
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn gate_protects_pages_api_media_and_live_until_login() {
    let site = Site::start(&[]).await;
    let health = site.request(Method::GET, "/healthz").send().await.unwrap();
    let state: Value = serde_json::from_slice(&health.bytes().await.unwrap()).unwrap();
    assert_eq!(state["ok"], true);
    assert_eq!(state["gateEnabled"], true);
    let page = site.request(Method::GET, "/history").send().await.unwrap();
    assert_eq!(page.status(), 302);
    assert!(header(page.headers(), "location").starts_with("/_gate?next="));
    for (method, path) in [
        (Method::GET, "/bili-live/ws"),
        (Method::GET, "/bili-media/i0.hdslb.com/image.jpg"),
        (Method::POST, "/bili-api/session"),
        (Method::POST, "/bili-api/proxy"),
        (Method::GET, "/giligili-nsh.wasm"),
    ] {
        assert_eq!(site.request(method, path).send().await.unwrap().status(), 401);
    }
    let login = site.login("family").send().await.unwrap();
    assert_eq!(login.status(), 200);
    let cookie = header(login.headers(), "set-cookie");
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
    let cookie = cookie.split(';').next().unwrap();
    let get = |path| site.request(Method::GET, path).header("cookie", cookie);
    let spa = get("/video/BV1xx411c7mD").send().await.unwrap();
    assert_eq!(spa.status(), 200);
    assert!(header(spa.headers(), "content-type").starts_with("text/html"));
    assert_eq!(get("/missing.js").send().await.unwrap().status(), 404);
    assert_eq!(get("/bili-media/example.org/video").send().await.unwrap().status(), 403);
    let (path, magic) = if cfg!(feature = "embedded") {
        assert!(state["wasmBytes"].as_u64().unwrap() > 0);
        ("/giligili-nsh.wasm", b"\0asm")
    } else {
        ("/index.html", b"<!do")
    };
    let range = get(path).header("range", "bytes=0-3").send().await.unwrap();
    assert_eq!(range.status(), 206);
    assert_eq!(&range.bytes().await.unwrap()[..], magic);
    let logout = site
        .request(Method::POST, "/_gate/logout")
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    assert!(header(logout.headers(), "set-cookie").contains("Max-Age=0"));
}

#[tokio::test]
async fn independent_browsers_resume_only_their_own_account_store() {
    let site = Site::start(&["--lan"]).await;
    let login = site.login("family").send().await.unwrap();
    let cookie = header(login.headers(), "set-cookie").split(';').next().unwrap();
    let open = |session: &str| {
        site.request(Method::POST, "/bili-api/session")
            .header("cookie", cookie)
            .header("x-gili-session", session)
            .header("content-type", "application/json")
            .body("{}")
    };
    let start = async |key: &str| {
        let reply = open(key).send().await.unwrap();
        assert_eq!(reply.status(), 200);
        let state: Value = serde_json::from_slice(&reply.bytes().await.unwrap()).unwrap();
        assert_eq!(state["directory"]["shared"], false);
        assert_eq!(state["directory"]["accounts"], json!([]));
        state["session"].as_str().unwrap().to_owned()
    };
    let first = start("").await;
    assert_ne!(start("").await, first);
    assert_eq!(start(&first).await, first);
    let proxy = site
        .request(Method::POST, "/bili-api/proxy")
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(proxy.status(), 401);
}

#[tokio::test]
async fn trusted_proxy_applies_lan_policy_and_limits_login_failures_per_client() {
    let site = Site::start(&["--trust-proxy"]).await;
    for path in ["/healthz", "/bili-live/ws"] {
        let reply = site
            .request(Method::GET, path)
            .header("x-forwarded-for", "203.0.113.10")
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), 403);
    }
    for _ in 0..10 {
        assert_eq!(site.login("incorrect").send().await.unwrap().status(), 401);
    }
    assert_eq!(site.login("family").send().await.unwrap().status(), 429);
    let login = site
        .login("family")
        .header("x-forwarded-for", "192.168.1.2")
        .header("x-forwarded-proto", "https")
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    assert!(header(login.headers(), "set-cookie").contains("; Secure"));
}

#[tokio::test]
async fn only_explicit_origin_is_allowed_and_forwarded_headers_are_ignored_by_default() {
    let site = Site::start(&["--allowed-origin", "https://home.example"]).await;
    let preflight = |origin| {
        site.request(Method::OPTIONS, "/bili-api/proxy")
            .header("origin", origin)
            .header("x-forwarded-for", "203.0.113.10")
    };
    let allowed = preflight("https://home.example").send().await.unwrap();
    assert_eq!(allowed.status(), 204);
    assert_eq!(
        header(allowed.headers(), "access-control-allow-origin"),
        "https://home.example"
    );
    let refused = preflight("https://other.example").send().await.unwrap();
    assert_eq!(refused.status(), 403);
    assert!(!refused.headers().contains_key("access-control-allow-origin"));
}

#[tokio::test]
async fn live_socket_accepts_the_gate_cookie_and_validates_room_parameters() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };

    let site = Site::start(&[]).await;
    let login = site.login("family").send().await.unwrap();
    let cookie = header(login.headers(), "set-cookie").split(';').next().unwrap();
    let url = format!("{}/bili-live/ws", site.base.replace("http://", "ws://"));
    let mut request = url.into_client_request().unwrap();
    request.headers_mut().insert("cookie", cookie.parse().unwrap());
    let (mut client, _) = connect_async(request).await.unwrap();
    let join = json!({"type":"join","roomId":42,"token":"","hosts":[]});
    client.send(Message::text(join.to_string())).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(3), client.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: Value = serde_json::from_str(event.to_text().unwrap()).unwrap();
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["message"], "无效的直播间参数");
}
