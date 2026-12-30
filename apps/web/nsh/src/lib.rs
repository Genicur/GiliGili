pub mod executor;
pub mod live;
mod live_sessions;
mod live_ws;
pub mod store;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use app_core::{Application, Repositories};
use giligili_demo::{DEFAULT_MEDIA_BASE_URL, DemoBackend, DemoConfig};
use nsh_client::{Client, NoopDiagnostics, Runtime, catalog::Home, preferences::Preferences};
use nsh_core::element::{Appearance, Root};
use serde_json::Value;

use crate::{
    executor::WebFiberExecutor,
    live::build_live_application_with_guest_ready,
    store::BrowserLocalStore,
};

pub use giligili_demo;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn __nsh_random_fill(ptr: *mut u8, len: usize) -> i32;
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(
    ptr: *mut u8,
    len: usize,
) -> Result<(), getrandom::Error> {
    if unsafe { __nsh_random_fill(ptr, len) } == 0 {
        Ok(())
    } else {
        Err(getrandom::Error::UNSUPPORTED)
    }
}

struct AppRepositories(Application);

impl Repositories for AppRepositories {
    fn accounts(&self) -> Result<Box<dyn app_core::accounts::Accounts>, String> {
        self.0.accounts()
    }

    fn history(&self) -> Result<Box<dyn app_core::history::History>, String> {
        self.0.history()
    }
}

fn string_param<'a>(params: &'a Value, keys: &[&str], fallback: &'a str) -> &'a str {
    for key in keys {
        if let Some(val) = params.get(*key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    fallback
}

fn bool_param(params: &Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(val) = params.get(*key) {
            if let Some(flag) = val.as_bool() {
                return Some(flag);
            }
            if let Some(text) = val.as_str() {
                match text.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "yes" => return Some(true),
                    "0" | "false" | "no" => return Some(false),
                    _ => {}
                }
            }
        }
    }
    None
}

fn parse_initial_home(route: &str) -> Option<Home> {
    let path = route
        .trim()
        .split('#')
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default()
        .trim_matches('/');
    match path.to_ascii_lowercase().as_str() {
        "home" | "recommended" => Some(Home::Recommended),
        "popular" => Some(Home::Popular),
        "ranking" => Some(Home::Ranking),
        "weekly" => Some(Home::Weekly),
        "classics" => Some(Home::Classics),
        "anime" => Some(Home::Anime),
        "film" => Some(Home::Film),
        _ => None,
    }
}

pub fn build_web_client(params: &Value) -> Result<Client, String> {
    let mode = string_param(params, &["mode"], "demo");
    let is_live = mode.eq_ignore_ascii_case("live");
    let is_tv = bool_param(params, &["tv"]).unwrap_or(false);
    let scope = string_param(
        params,
        &["storage_scope", "storageScope"],
        if is_live { "live" } else { "demo" },
    );
    let store = Arc::new(BrowserLocalStore::new(scope));

    let guest_ready = Arc::new(AtomicBool::new(!is_live));

    let app = if is_live {
        let api_base = string_param(params, &["api_base_url", "apiBaseUrl"], "/bili-api");
        let media_base = string_param(params, &["media_base_url", "mediaBaseUrl"], "/bili-media");
        nsh_client::catalog::set_trusted_image_base(Some(media_base));
        build_live_application_with_guest_ready(
            api_base.to_owned(),
            media_base.to_owned(),
            store.clone(),
            guest_ready.clone(),
        )
    } else {
        let media_base =
            string_param(params, &["media_base_url", "mediaBaseUrl"], DEFAULT_MEDIA_BASE_URL);
        nsh_client::catalog::set_trusted_image_base(Some(media_base));
        let signed_in = bool_param(params, &["signed_in", "signedIn"]).unwrap_or(true);
        DemoBackend::new(DemoConfig::new(media_base).with_signed_in(signed_in)).application()
    };

    let repos = AppRepositories(app.clone());
    let mut preferences = Preferences::load_with(store.as_ref(), &repos).unwrap_or_default();
    if let Some(theme) = params.get("theme").and_then(Value::as_str) {
        use nsh_client::preferences::appearance::AppearanceMode;
        match theme.trim().to_ascii_lowercase().as_str() {
            "light" => preferences.appearance.mode = AppearanceMode::Light,
            "dark" => preferences.appearance.mode = AppearanceMode::Dark,
            "system" => preferences.appearance.mode = AppearanceMode::System,
            _ => {}
        }
    } else if is_tv {
        preferences.appearance.mode = nsh_client::preferences::appearance::AppearanceMode::Dark;
    }
    let initial_route = string_param(params, &["initial_route", "initialRoute"], "");
    if let Some(home) = parse_initial_home(initial_route) {
        preferences.navigation.home_start = home;
    }

    if !is_live || executor::is_guest_initialized(&app) {
        guest_ready.store(true, Ordering::Release);
    }
    let fiber_executor = Arc::new(WebFiberExecutor::with_guest_ready(app.clone(), guest_ready));
    Ok(Client::new(Runtime {
        executor: fiber_executor,
        app,
        preferences,
        store,
        downloads: None,
        exporter: None,
        diagnostics: Arc::new(NoopDiagnostics),
        updater: None,
    }))
}

pub fn web_root() -> Root {
    ui_nsh::set_bootstrap(|req| Box::pin(async move { build_web_client(&req.params) }));
    let mut host_channels: Vec<&str> = ui_nsh::host::WEB_HOST_CHANNELS.to_vec();
    host_channels.extend(["giligili.idbPut", "giligili.idbDelete"]);
    let capabilities = serde_json::json!({
        "host": host_channels,
        "picker": true,
        "clipboard": true,
        "openUrl": {"schemes": ["https", "http"]},
        "network": {"hosts": ["*"]}
    });
    Root::of::<ui_nsh::App>()
        .app_id("io.github.giligili.web")
        .links(ui_nsh::incoming_links())
        .appearance(Appearance::Dark)
        .capabilities_json(&capabilities.to_string())
}

#[cfg(target_arch = "wasm32")]
nsh_platform_web::rust_app!(vec![nsh_base::registry_of([])], web_root());

#[cfg(not(target_arch = "wasm32"))]
use nsh_base as _;
