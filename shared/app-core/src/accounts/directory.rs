use super::{Account, Identity, LoginAssignment, LoginOutcome, LoginRequest, Purpose, Session};
use std::num::NonZeroU64;

#[derive(Default)]
pub struct AccountDirectory {
    sessions: Vec<Session>,
    selected: [Identity; Purpose::ALL.len()],
}

impl AccountDirectory {
    pub fn restore(sessions: Vec<Session>, selected: [Identity; Purpose::ALL.len()]) -> Self {
        let mut directory = Self::default();
        for session in sessions {
            directory.save(session);
        }
        directory.selected = selected.map(|id| match id {
            Identity::Saved(mid) if directory.session(mid).is_none() => Identity::Guest,
            _ => id,
        });
        directory
    }

    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn session(&self, mid: NonZeroU64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.account().mid == mid)
    }

    pub fn accounts(&self) -> Vec<Account> {
        self.sessions.iter().map(|s| s.account().clone()).collect()
    }

    pub fn selected(&self, purpose: Purpose) -> Identity {
        self.selected[purpose.index()]
    }

    pub fn snapshot(&self) -> (Vec<Account>, [Identity; Purpose::ALL.len()]) {
        (self.accounts(), self.selected)
    }

    pub fn select_identity(
        &mut self,
        purpose: Option<Purpose>,
        identity: Identity,
    ) -> Result<Vec<Purpose>, String> {
        let changed = Purpose::changes(purpose, identity, |item| Ok(self.selected(item)))?;
        self.assign(&changed, identity)?;
        Ok(changed)
    }

    fn assign(&mut self, purposes: &[Purpose], identity: Identity) -> Result<(), String> {
        if let Identity::Saved(mid) = identity
            && self.session(mid).is_none()
        {
            return Err("所选账号未在本机保存。".into());
        }
        for purpose in purposes {
            self.selected[purpose.index()] = identity;
        }
        Ok(())
    }

    pub fn preview_login(&self, request: LoginRequest) -> Result<LoginAssignment, String> {
        request.resolve(|p| Ok(self.selected(p)), || Ok(self.sessions.is_empty()))
    }

    pub fn login(&mut self, request: LoginRequest, session: &Session) -> Result<LoginOutcome, String> {
        request.validate(session, |mid| Ok(self.session(mid).is_some()))?;
        let assignment = self.preview_login(request)?;
        self.save(session.clone());
        self.assign(assignment.purposes(), Identity::Saved(session.account().mid))?;
        Ok(LoginOutcome {
            bound_guest_history: assignment.binds_guest_history(),
        })
    }

    fn save(&mut self, session: Session) {
        if let Some(existing) = self
            .sessions
            .iter_mut()
            .find(|s| s.account().mid == session.account().mid)
        {
            *existing = session;
        } else {
            self.sessions.push(session);
        }
    }

    pub fn forget(&mut self, mid: NonZeroU64) -> bool {
        let Some(index) = self.sessions.iter().position(|s| s.account().mid == mid) else {
            return false;
        };
        self.sessions.remove(index);
        for selected in &mut self.selected {
            if *selected == Identity::Saved(mid) {
                *selected = Identity::Guest;
            }
        }
        true
    }

    pub fn forget_session(&mut self, session: &Session) -> bool {
        let mid = session.account().mid;
        self.session(mid)
            .is_some_and(|saved| saved.cookies() == session.cookies())
            && self.forget(mid)
    }
}
