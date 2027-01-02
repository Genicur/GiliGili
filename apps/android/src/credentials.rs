use std::sync::Mutex;

use nsh::{
    jni::{
        JNIEnv,
        objects::{GlobalRef, JClass, JObject, JString, JValue},
    },
    with_env,
};
use storage::credentials::{Credential, CredentialCipher, StoreError, install_credential_cipher};

static INSTALLED: Mutex<bool> = Mutex::new(false);

struct AndroidCipher {
    class: GlobalRef,
}

impl AndroidCipher {
    fn transform(
        &self,
        credential: Credential,
        value: &str,
        encrypt: bool,
    ) -> Result<String, StoreError> {
        let _scope =
            mobile_client::maintenance::enter_diagnostic_scope("android_jni::credential_cipher");
        with_env(|env| {
            let result = (|| {
                let (owner, field) = credential.context();
                let owner = env.new_string(owner)?;
                let field = env.new_string(field)?;
                let value = env.new_string(value)?;
                let class: &JClass<'_> = self.class.as_obj().into();
                let output = env.call_static_method(
                    class,
                    if encrypt { "encrypt" } else { "decrypt" },
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(owner.as_ref()), JValue::Object(field.as_ref()), JValue::Object(value.as_ref())],
                )?.l()?;
                let output = JString::from(output);
                let text: String = env.get_string(&output)?.into();
                Ok(text)
            })();
            if env.exception_check()? {
                env.exception_clear()?;
                return Err(nsh::jni::errors::Error::JavaException);
            }
            result
        })
        .map_err(|_| {
            mobile_client::maintenance::record_error(
                "Android 凭据保护调用失败",
                if encrypt { "encrypt" } else { "decrypt" },
            );
            StoreError::CredentialProtection
        })
    }
}

impl CredentialCipher for AndroidCipher {
    fn encrypt(&self, credential: Credential, value: &str) -> Result<String, StoreError> {
        self.transform(credential, value, true)
    }

    fn decrypt(&self, credential: Credential, value: &str) -> Result<String, StoreError> {
        self.transform(credential, value, false)
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_giligili_CredentialStore_install(
    mut env: JNIEnv<'_>,
    class: JClass<'_>,
) {
    let _scope =
        mobile_client::maintenance::enter_diagnostic_scope("android_jni::credential_install");
    let result = (|| {
        let mut installed = INSTALLED.lock().map_err(|_| "lock_poisoned")?;
        if *installed {
            return Ok(());
        }
        let class = env
            .new_global_ref(JObject::from(class))
            .map_err(|_| "global_ref")?;
        install_credential_cipher(Box::new(AndroidCipher { class })).map_err(|_| "install")?;
        *installed = true;
        Ok::<(), &'static str>(())
    })();
    if let Err(reason) = result {
        mobile_client::maintenance::record_error("Android 凭据保护初始化失败", reason);
        let _ = env.exception_clear();
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            "Credential protection unavailable",
        );
    }
}

#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_giligili_DeviceTest_syntheticRoundTrip(
    env: JNIEnv<'_>,
    class: JClass<'_>,
) -> nsh::jni::sys::jboolean {
    let result = (|| {
        let class = env.new_global_ref(JObject::from(class)).map_err(|_| ())?;
        let cipher = AndroidCipher { class };
        std::thread::spawn(move || {
            let mid = std::num::NonZeroU64::new(7).ok_or(())?;
            let data = "synthetic credential for JNI integration";
            let encrypted = cipher
                .encrypt(Credential::Cookie(mid), data)
                .map_err(|_| ())?;
            if encrypted == data || !encrypted.starts_with("g1:") {
                return Err(());
            }
            let restored = cipher
                .decrypt(Credential::Cookie(mid), &encrypted)
                .map_err(|_| ())?;
            if restored != data
                || cipher
                    .decrypt(Credential::AccessKey(mid), &encrypted)
                    .is_ok()
            {
                return Err(());
            }
            let saved = cipher.encrypt(Credential::WebDav, data).map_err(|_| ())?;
            if cipher.decrypt(Credential::WebDav, &saved).map_err(|_| ())? != data
                || cipher.decrypt(Credential::Cookie(mid), &saved).is_ok()
            {
                return Err(());
            }
            Ok::<(), ()>(())
        })
        .join()
        .map_err(|_| ())?
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    u8::from(result.is_ok())
}
