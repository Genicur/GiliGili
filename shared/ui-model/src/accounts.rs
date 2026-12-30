use app_core::accounts::{Account, Accounts, Identity, Purpose};

pub const GUEST_MODE: &str = "游客模式";

pub fn removal_message(logout: bool, desktop: bool) -> &'static str {
    match (logout, desktop) {
        (true, true) => {
            "将注销 B 站会话，并从本机桌面版、终端版和网页版移除该账号。相关用途将切换到游客模式。"
        }
        (false, true) => "将从本机桌面版、终端版和网页版移除该账号。相关用途将切换到游客模式。",
        (true, false) => "将注销 B 站会话并删除本机登录信息。相关用途将切换到游客模式。",
        (false, false) => "将删除本机登录信息。相关用途将切换到游客模式。",
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SavedAccounts {
    pub accounts: Vec<Account>,
    pub assignments: [Identity; Purpose::ALL.len()],
}

impl SavedAccounts {
    pub fn read(store: &dyn Accounts) -> Result<Self, String> {
        let (accounts, assignments) = store.snapshot()?;
        Ok(Self { accounts, assignments })
    }

    pub fn selected(&self, purpose: Purpose) -> Identity {
        self.assignments[purpose.index()]
    }

    pub fn switch_choices(&self) -> Vec<(Identity, String, bool)> {
        let main = self.selected(Purpose::Main);
        let unified = self.assignments().all(|(_, identity)| identity == main);
        self.accounts
            .iter()
            .map(|account| (Identity::Saved(account.mid), account.name.clone()))
            .chain([(Identity::Guest, GUEST_MODE.to_owned())])
            .map(|(id, name)| (id, name, unified && main == id))
            .collect()
    }

    pub fn selected_account(&self, purpose: Purpose) -> Option<&Account> {
        let Identity::Saved(uid) = self.selected(purpose) else {
            return None;
        };
        self.accounts.iter().find(|account| account.mid == uid)
    }

    pub fn assignments(&self) -> impl Iterator<Item = (Purpose, Identity)> + '_ {
        Purpose::ALL
            .into_iter()
            .map(|purpose| (purpose, self.selected(purpose)))
    }

    pub fn history_sync_hint(&self) -> Option<String> {
        let history = self.selected(Purpose::History);
        match history {
            Identity::Guest => Some("游客模式下暂停同步".into()),
            _ if history == self.selected(Purpose::Main) => None,
            Identity::Saved(_) => Some(format!("同步至 {}", self.label(history))),
        }
    }

    pub fn scenario_summary(&self) -> String {
        let main = self.selected(Purpose::Main);
        if main == Identity::Guest {
            return "尚未设置主账号".into();
        }
        let mut overrides = self.assignments().filter(|(_, id)| *id != main);
        let Some((purpose, id)) = overrides.next() else {
            return "全部跟随主账号".into();
        };
        let count = 1 + overrides.count();
        if count > 1 {
            return format!("{count} 个场景未跟随主账号");
        }
        let label = match purpose {
            Purpose::Playback => "取流",
            _ => purpose.label(),
        };
        match id {
            Identity::Guest => format!("{label}使用{GUEST_MODE}"),
            Identity::Saved(_) => format!("{label}使用 {}", self.label(id)),
        }
    }

    pub fn label(&self, identity: Identity) -> String {
        match identity {
            Identity::Guest => GUEST_MODE.into(),
            Identity::Saved(uid) => self
                .accounts
                .iter()
                .find(|account| account.mid == uid)
                .map_or_else(|| format!("UID {uid}"), |account| account.name.clone()),
        }
    }
}

#[derive(Default)]
pub struct AccountMonitor {
    revision: Option<std::time::SystemTime>,
    previous: Option<SavedAccounts>,
}

impl AccountMonitor {
    pub const INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

    pub fn new(previous: Option<SavedAccounts>) -> Self {
        Self { previous, revision: None }
    }

    pub fn poll(&mut self, app: &app_core::Application) -> Result<bool, String> {
        let revision = app.account_revision();
        if revision.is_none() || revision == self.revision {
            return Ok(false);
        }
        let current = SavedAccounts::read(app.accounts()?.as_ref())?;
        self.revision = revision;
        let Some(previous) = self.previous.replace(current.clone()) else {
            return Ok(false);
        };
        if previous == current {
            return Ok(false);
        }
        for account in previous.accounts {
            if !current.accounts.iter().any(|saved| account.mid == saved.mid) {
                app.snapshots().remove_account(account.mid);
            }
        }
        Ok(true)
    }

    pub fn current(&self) -> Option<&SavedAccounts> {
        self.previous.as_ref()
    }
}
