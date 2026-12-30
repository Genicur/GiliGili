mod access;
mod live;
mod proxy;
mod assets;
mod sessions;
#[cfg(test)]
mod tests;
#[path = "../../../../shared/adapter/src/bilibili/wire.rs"]
mod wire;

use std::{
    env,
    net::SocketAddr,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use axum::{
    Router,
    extract::{State, DefaultBodyLimit},
    response::{IntoResponse, Response},
    routing::{get, post},
    middleware, Json,
    http::{StatusCode, HeaderMap},
};
use clap::{Parser, builder::BoolishValueParser};
use serde_json::json;
use url::Url;

#[derive(Parser)]
struct Options {
    #[arg(long, env = "HOST", default_value = "127.0.0.1")]
    host: String,
    #[arg(long)]
    lan: bool,
    #[arg(long, env = "PORT", default_value = "8787", value_parser = clap::value_parser!(u16).range(1..))]
    port: u16,
    #[arg(long, env = "NSH_DIST_DIR")]
    dist: Option<PathBuf>,
    #[arg(long, env = "DEMO_MEDIA_DIR")]
    demo_media: Option<PathBuf>,
    #[arg(long, env = "GILIGILI_PASSCODE", hide_env_values = true)]
    passcode: Option<String>,
    #[arg(
        long, env = "ALLOW_PUBLIC", value_parser = BoolishValueParser::new(),
        num_args = 0..=1, require_equals = true, default_missing_value = "true",
        default_value = "false", action = clap::ArgAction::Set
    )]
    allow_public: bool,
    #[arg(
        long, env = "TRUST_PROXY", value_parser = BoolishValueParser::new(),
        num_args = 0..=1, require_equals = true, default_missing_value = "true",
        default_value = "false", action = clap::ArgAction::Set
    )]
    trust_proxy: bool,
    #[arg(long, env = "ALLOWED_ORIGIN")]
    allowed_origin: Option<String>,
    #[arg(long)]
    no_open: bool,
    #[cfg(not(feature = "embedded"))]
    #[arg(long)]
    build: bool,
    #[arg(last = true)]
    target: Option<String>,
}

struct Server {
    sessions: sessions::Sessions,
    access: access::Access,
    proxy: proxy::Proxy,
    assets: assets::Assets,
}
type App = Arc<Server>;

impl Server {
    fn new(options: &Options) -> Result<App, Box<dyn std::error::Error>> {
        let accounts = match env::var_os("GILIGILI_WEB_DATA_DIR").filter(|path| !path.is_empty()) {
            Some(path) => PathBuf::from(path).join("accounts"),
            None => storage::web_accounts_dir()?,
        };
        Ok(Arc::new(Self {
            sessions: sessions::Sessions::new(accounts),
            access: access::Access::new(options)?,
            assets: assets::Assets::load(options)?,
            proxy: proxy::Proxy::new()?,
        }))
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

fn error(status: StatusCode, message: &str) -> Response {
    (
        status,
        Json(json!({"ok":false,"status":status.as_u16(),"body":"","error":message})),
    )
        .into_response()
}

async fn health(State(app): State<App>) -> Json<serde_json::Value> {
    Json(json!({"ok":true, "wasmBytes":app.assets.wasm_bytes, "gateEnabled":app.access.gated()}))
}

fn router(server: App) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route("/_gate", get(access::page))
        .route("/_gate/login", post(access::login).layer(DefaultBodyLimit::max(16 * 1024)))
        .route("/_gate/logout", post(access::logout))
        .route("/bili-api/session", post(sessions::open).layer(DefaultBodyLimit::max(1024)))
        .route("/bili-api/proxy", post(proxy::api))
        .route("/bili-media/{*path}", get(proxy::media))
        .route("/bili-live/ws", get(live::upgrade))
        .fallback(assets::serve)
        .layer(middleware::from_fn_with_state(server.clone(), access::guard))
        .with_state(server)
}

fn open(url: Url) {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        })
    };
    tokio::task::spawn_blocking(move || {
        if !command
            .arg(url.as_str())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            eprintln!("无法自动打开浏览器，请手动访问上方地址。");
        }
    });
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::IsTerminal;
    let mut options = Options::parse();
    if options.lan {
        options.host = "0.0.0.0".into();
    }
    let server = Server::new(&options)?;
    let listener = tokio::net::TcpListener::bind((options.host.as_str(), options.port)).await?;
    let mut address = listener.local_addr()?;
    if address.ip().is_unspecified() {
        if let Ok(interfaces) = if_addrs::get_if_addrs() {
            for interface in interfaces {
                let ip = interface.ip();
                if !ip.is_loopback() && ip.is_ipv4() && access::lan(ip) {
                    println!("局域网访问  http://{ip}:{}/", address.port());
                }
            }
        }
        address.set_ip(if address.is_ipv4() {
            std::net::Ipv4Addr::LOCALHOST.into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let mut url = Url::parse(&format!("http://{address}/"))?;
    println!("GiliGili Web  {url}");
    println!(
        "访问范围  {}    口令  {}",
        if options.allow_public {
            "允许公网 IP"
        } else {
            "局域网及本机"
        },
        if server.access.gated() {
            "已启用"
        } else {
            "未启用"
        }
    );
    if let Some(target) = &options.target {
        url.set_path("/open");
        url.query_pairs_mut().append_pair("url", target);
    }
    if !options.no_open && env::var("GILIGILI_WEB_OPEN").as_deref() == Ok("1") {
        server.sessions.start(&options, listener.local_addr()?, &mut url)?;
        open(url);
    } else if url.query().is_some() && std::io::stdout().is_terminal() {
        println!("打开目标  {url}");
    }
    axum::serve(listener, router(server).into_make_service_with_connect_info::<SocketAddr>()).await?;
    Ok(())
}
