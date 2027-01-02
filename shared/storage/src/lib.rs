pub mod accounts;
pub mod backup;
pub mod cache;
pub mod cli;
#[cfg(any(
    target_os = "android",
    target_os = "ios",
    target_os = "tvos",
    feature = "test-roots"
))]
pub mod credentials;
pub mod error_log;
pub mod history;
pub mod offline;
mod paths;
pub use paths::cache_dir;
#[cfg(windows)]
pub use paths::COMPONENT_PORTABLE_ROOT;
#[cfg(feature = "test-roots")]
pub use paths::reset_roots_for_test;
pub use paths::set_roots;
#[cfg(not(any(target_os = "android", target_os = "ios", target_os = "tvos")))]
pub use paths::{set_terminal_roots, terminal_directories};
pub mod reset;
pub mod settings;
pub mod snapshots;
pub mod uninstall;

pub fn component_dir() -> Result<std::path::PathBuf, String> {
    Ok(paths::data_root()?.join("components"))
}

pub fn web_accounts_dir() -> Result<std::path::PathBuf, String> {
    Ok(paths::data_root()?.join("web").join("accounts"))
}

pub struct Repositories;

impl app_core::Repositories for Repositories {
    fn accounts(&self) -> Result<Box<dyn app_core::accounts::Accounts>, String> {
        accounts::account_repository()
    }

    fn account_revision(&self) -> Option<std::time::SystemTime> {
        let path = paths::accounts_root().ok()?.join(accounts::AccountStore::FILENAME);
        match std::fs::metadata(path) {
            Ok(metadata) => metadata.modified().ok(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(std::time::UNIX_EPOCH),
            Err(_) => None,
        }
    }

    fn playback_reader(&self) -> Result<Box<dyn app_core::history::PlaybackHistory>, String> {
        let path = paths::data_dir()?.join(history::HistoryStore::FILENAME);
        history::HistoryStore::open_read_only(path)
            .map(|store| Box::new(store) as _)
            .map_err(|error| error.to_string())
    }

    fn history(&self) -> Result<Box<dyn app_core::history::History>, String> {
        let path = paths::data_dir()?.join(history::HistoryStore::FILENAME);
        history::HistoryStore::open(path)
            .map(|store| Box::new(store) as _)
            .map_err(|error| error.to_string())
    }
}
