use std::{num::NonZeroU64, sync::OnceLock};

pub use crate::accounts::StoreError;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    Cookie(NonZeroU64),
    AccessKey(NonZeroU64),
    WebDav,
}

impl Credential {
    pub fn context(self) -> (String, &'static str) {
        match self {
            Self::Cookie(mid) => (mid.to_string(), "cookie"),
            Self::AccessKey(mid) => (mid.to_string(), "access_key"),
            Self::WebDav => ("settings".into(), "webdav"),
        }
    }

    pub(crate) fn encrypt(self, value: &str) -> Result<String, StoreError> {
        cipher()?
            .encrypt(self, value)
            .map_err(|_| StoreError::CredentialProtection)
    }

    pub(crate) fn decrypt(self, value: &str) -> Result<String, StoreError> {
        cipher()?
            .decrypt(self, value)
            .map_err(|_| StoreError::CredentialProtection)
    }
}

pub trait CredentialCipher: Send + Sync {
    fn encrypt(&self, credential: Credential, value: &str) -> Result<String, StoreError>;
    fn decrypt(&self, credential: Credential, value: &str) -> Result<String, StoreError>;
}

static CIPHER: OnceLock<Box<dyn CredentialCipher>> = OnceLock::new();

pub fn install_credential_cipher(cipher: Box<dyn CredentialCipher>) -> Result<(), StoreError> {
    CIPHER.set(cipher).map_err(|_| StoreError::CredentialProtection)
}

fn cipher() -> Result<&'static dyn CredentialCipher, StoreError> {
    CIPHER.get().map(Box::as_ref).ok_or(StoreError::CredentialProtection)
}
