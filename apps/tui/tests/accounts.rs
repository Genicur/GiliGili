#![cfg(not(any(target_os = "android", target_os = "ios", target_os = "tvos")))]

use app_core::{
    Application,
    accounts::{Account, Accounts, Cookies, Identity, LoginMethod, LoginRequest, Purpose, Session},
};
use storage::{accounts::AccountStore, backup::MobileWebDav, cache::Cache, offline::LocalFiles};
use ui_model::accounts::AccountMonitor;
use std::{fs, num::NonZeroU64};

#[test]
fn terminal_shares_desktop_accounts_but_keeps_its_own_data() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let desktop = root.path().join("giligili");
    let terminal = root.path().join("giligili-tui");
    let cache = root.path().join("cache/giligili-tui");
    fs::create_dir_all(&desktop)?;
    let gui = AccountStore::open(desktop.join(AccountStore::FILENAME))?;
    let mid = NonZeroU64::MIN;
    let session = Session::new(
        Account {
            mid,
            name: "Test".into(),
            method: LoginMethod::Cookie,
        },
        Cookies::parse("SESSDATA=fixture").ok_or("invalid test login")?,
        None,
    );
    gui.login(LoginRequest::Add, &session)?;
    gui.switch(Purpose::History, Identity::Guest)?;
    mobile_client::set_roots(terminal.clone(), cache.clone())?;
    let app = Application::new(
        adapter::connect(
            &Default::default(),
            Cache::open_or_memory(0),
            adapter::MediaBudget::Compact,
            env!("CARGO_PKG_VERSION"),
        ),
        storage::Repositories,
        MobileWebDav,
        LocalFiles,
    );
    let tui = app.accounts()?;
    let mut monitor = AccountMonitor::default();
    assert!(!monitor.poll(&app)?);
    assert_eq!(tui.selected(Purpose::Main)?, Identity::Saved(mid));
    assert_eq!(tui.selected(Purpose::History)?, Identity::Guest);
    assert!(tui.session(mid)?.is_some());
    assert_eq!(app.playback_account().map_err(|_| "playback account")?.uid, Some(mid));
    tui.select_identity(Some(Purpose::Playback), Identity::Guest)?;
    assert_eq!(gui.selected(Purpose::Playback)?, Identity::Guest);
    assert_eq!(app.playback_account().map_err(|_| "playback account")?.uid, None);
    assert!(monitor.poll(&app)?);
    assert!(!monitor.poll(&app)?);
    gui.switch(Purpose::History, Identity::Saved(mid))?;
    assert!(monitor.poll(&app)?);
    assert_eq!(
        monitor.current().map(|s| s.selected(Purpose::History)),
        Some(Identity::Saved(mid))
    );
    storage::settings::save(&42)?;
    assert!(terminal.join("giligili/settings").exists());
    assert!(storage::offline::media_root()?.starts_with(&terminal));
    assert!(storage::cache_dir()?.starts_with(cache));
    assert!(!terminal.join("giligili/data").join(AccountStore::FILENAME).exists());
    mobile_client::maintenance::clear_all_data(&app).map_err(|_| "reset failed")?;
    assert!(gui.session(mid)?.is_some());
    assert!(tui.forget(mid)?);
    assert_eq!(gui.selected(Purpose::Main)?, Identity::Guest);
    assert!(gui.session(mid)?.is_none());
    tui.login(LoginRequest::Add, &session)?;
    assert_eq!(gui.selected(Purpose::Main)?, Identity::Saved(mid));
    assert!(gui.forget(mid)?);
    assert!(monitor.poll(&app)?);
    assert!(monitor.current().is_some_and(|s| s.accounts.is_empty()));
    tui.login(LoginRequest::Add, &session)?;
    drop(tui);
    drop(app);
    assert!(storage::reset::run_pending()?);
    assert!(!terminal.join("giligili/settings").exists());
    assert!(gui.session(mid)?.is_some());
    Ok(())
}
