use std::{
    ffi::{CStr, CString, c_char, c_void},
    sync::OnceLock,
};
use storage::credentials::{Credential, CredentialCipher, StoreError, install_credential_cipher};

pub fn install() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| install_credential_cipher(Box::new(AppleCipher)).is_ok())
}

struct AppleCipher;

fn transform(seal: bool, credential: Credential, value: &str) -> Result<String, StoreError> {
    unsafe extern "C" {
        fn giligili_credential(
            seal: bool,
            context: *const c_char,
            value: *const c_char,
        ) -> *mut c_char;
        fn free(ptr: *mut c_void);
    }
    let (owner, field) = credential.context();
    let context = CString::new(format!("{owner}:{field}")).map_err(|_| StoreError::InvalidData)?;
    let input = CString::new(value).map_err(|_| StoreError::InvalidData)?;
    let result = unsafe { giligili_credential(seal, context.as_ptr(), input.as_ptr()) };
    if result.is_null() {
        return Err(StoreError::CredentialProtection);
    }
    let output = unsafe { CStr::from_ptr(result) }
        .to_str()
        .map(str::to_owned);
    unsafe { free(result.cast()) };
    output.map_err(|_| StoreError::InvalidData)
}

impl CredentialCipher for AppleCipher {
    fn encrypt(&self, credential: Credential, value: &str) -> Result<String, StoreError> {
        transform(true, credential, value)
    }

    fn decrypt(&self, credential: Credential, value: &str) -> Result<String, StoreError> {
        transform(false, credential, value)
    }
}
