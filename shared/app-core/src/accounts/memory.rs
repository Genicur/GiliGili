use super::{
    Account, AccountDirectory, AccountReader, Accounts, Buvid, Identity, LoginAssignment, LoginOutcome,
    LoginRequest, Purpose, Session,
};
use std::{
    num::NonZeroU64,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct MemoryState {
    directory: AccountDirectory,
    buvids: Vec<(Identity, Buvid)>,
}

#[derive(Clone, Default)]
pub struct MemoryAccounts {
    state: Arc<Mutex<MemoryState>>,
}

impl MemoryAccounts {
    pub fn new(directory: AccountDirectory, buvids: Vec<(Identity, Buvid)>) -> Self {
        Self {
            state: Arc::new(Mutex::new(MemoryState { directory, buvids })),
        }
    }

    fn with_state<T>(&self, f: impl FnOnce(&mut MemoryState) -> Result<T, String>) -> Result<T, String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }
}

impl AccountReader for MemoryAccounts {
    fn selected(&self, purpose: Purpose) -> Result<Identity, String> {
        self.with_state(|s| Ok(s.directory.selected(purpose)))
    }

    fn session(&self, mid: NonZeroU64) -> Result<Option<Session>, String> {
        self.with_state(|s| Ok(s.directory.session(mid).cloned()))
    }

    fn buvid(&self, identity: Identity) -> Result<Option<Buvid>, String> {
        self.with_state(|s| Ok(s.buvids.iter().find_map(|(id, b)| (*id == identity).then(|| b.clone()))))
    }
}

impl Accounts for MemoryAccounts {
    fn accounts(&self) -> Result<Vec<Account>, String> {
        self.with_state(|s| Ok(s.directory.accounts()))
    }

    fn snapshot(&self) -> Result<(Vec<Account>, [Identity; Purpose::ALL.len()]), String> {
        self.with_state(|s| Ok(s.directory.snapshot()))
    }

    fn select_identity(
        &self,
        purpose: Option<Purpose>,
        identity: Identity,
    ) -> Result<Vec<Purpose>, String> {
        self.with_state(|s| s.directory.select_identity(purpose, identity))
    }

    fn preview_login(&self, request: LoginRequest) -> Result<LoginAssignment, String> {
        self.with_state(|s| s.directory.preview_login(request))
    }

    fn login(&self, request: LoginRequest, session: &Session) -> Result<LoginOutcome, String> {
        self.with_state(|s| {
            let outcome = s.directory.login(request, session)?;
            let saved_id = Identity::Saved(session.account().mid);
            if !s.buvids.iter().any(|(id, _)| *id == saved_id)
                && let Some(guest_buvid) = s
                    .buvids
                    .iter()
                    .find_map(|(id, b)| (*id == Identity::Guest).then(|| b.clone()))
            {
                s.buvids.push((saved_id, guest_buvid));
            }
            Ok(outcome)
        })
    }

    fn forget(&self, mid: NonZeroU64) -> Result<bool, String> {
        self.with_state(|s| {
            let removed = s.directory.forget(mid);
            s.buvids.retain(|(id, _)| *id != Identity::Saved(mid));
            Ok(removed)
        })
    }

    fn forget_session(&self, session: &Session) -> Result<bool, String> {
        self.with_state(|s| {
            let removed = s.directory.forget_session(session);
            if removed {
                s.buvids.retain(|(id, _)| *id != Identity::Saved(session.account().mid));
            }
            Ok(removed)
        })
    }

    fn initialize_guest(&self, previous: Option<&Buvid>, next: &Buvid) -> Result<bool, String> {
        self.with_state(|s| {
            let current = s.buvids.iter().find(|(id, _)| *id == Identity::Guest);
            if current.map(|(_, value)| value) != previous {
                return Ok(false);
            }
            s.buvids.retain(|(id, _)| *id != Identity::Guest);
            s.buvids.push((Identity::Guest, next.clone()));
            Ok(true)
        })
    }

    fn set_buvid(&self, identity: Identity, value: Option<&Buvid>) -> Result<(), String> {
        self.with_state(|s| {
            s.buvids.retain(|(id, _)| *id != identity);
            if let Some(v) = value {
                s.buvids.push((identity, v.clone()));
            }
            Ok(())
        })
    }
}
