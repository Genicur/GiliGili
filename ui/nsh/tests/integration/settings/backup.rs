use crate::common::*;
use mobile_client::{
    backup,
    credentials::{Credential, CredentialCipher, StoreError, install_credential_cipher},
    preferences::Preferences,
};
use nsh_core::{ImageData, picker::PickedFile};
use nsh_testing::Headless;
use std::{sync::Mutex, time::Duration};

struct TestCipher(Mutex<Vec<String>>);

impl CredentialCipher for TestCipher {
    fn encrypt(&self, key: Credential, value: &str) -> Result<String, StoreError> {
        if key != Credential::WebDav || value.contains("unwritable") {
            return Err(StoreError::CredentialProtection);
        }
        let mut values = self
            .0
            .lock()
            .map_err(|_| StoreError::CredentialProtection)?;
        let token = values.len().to_string();
        values.push(value.into());
        Ok(token)
    }

    fn decrypt(&self, key: Credential, token: &str) -> Result<String, StoreError> {
        if key != Credential::WebDav {
            return Err(StoreError::CredentialProtection);
        }
        let index: usize = token.parse().map_err(|_| StoreError::InvalidData)?;
        self.0
            .lock()
            .map_err(|_| StoreError::CredentialProtection)?
            .get(index)
            .cloned()
            .ok_or(StoreError::InvalidData)
    }
}

fn file(text: String) -> PickedFile {
    PickedFile::new(
        "settings.json",
        "application/json",
        ImageData::new(text.into_bytes()),
    )
}

#[test]
fn tablet_backup_validates_files_and_confirms_changes() -> Result<(), String> {
    let (_root, mut ui) = guest_with_device(false, false, false, true, Some(800))?;
    ui.answer_picks_myself();
    ui.wait_for("id:rail-settings")?;
    ui.press("id:rail-settings")?;
    ui.wait_for("id:settings-cat-4")?;
    ui.press("id:settings-cat-4")?;
    ui.press("id:settings-backup")?;
    ui.wait_for("id:backup-settings")?;
    ui.press("id:settings-import")?;
    ui.answer_pick(Vec::new())?;
    ui.press("id:settings-import")?;
    ui.answer_pick(vec![file("{}".into())])?;
    ui.wait_for("text:请选择兼容的 GiliGili 移动端设置备份。")?;
    let next = Preferences {
        skip_seconds: 15,
        ..Default::default()
    };
    let text = backup::export(&next).map_err(|_| "backup")?;
    for accept in [false, true] {
        ui.press("id:settings-import")?;
        ui.answer_pick(vec![file(text.clone())])?;
        ui.wait_for("id:settings-confirm-restore")?;
        if accept {
            key(&mut ui, "right")?;
        }
        key(&mut ui, "ok")?;
        if accept {
            ui.wait_for("text:已恢复")?;
        }
        let saved = mobile_client::load_preferences().map_err(|_| "load")?;
        assert_eq!(saved.skip_seconds, if accept { 15 } else { 10 });
    }
    assert!(ui.screen().id("id:settings-webdav-address").is_err());
    key(&mut ui, "back")?;
    ui.press("id:settings-reset")?;
    ui.wait_for("id:settings-confirm-reset")?;
    key(&mut ui, "left")?;
    wait_selected(&mut ui, "id:settings-reset-backup")?;
    key(&mut ui, "ok")?;
    ui.wait_for("id:backup-settings")?;
    ui.wait_for("id:settings-export")?;
    key(&mut ui, "back")?;
    ui.press("id:settings-reset")?;
    ui.wait_for("id:settings-confirm-reset")?;
    key(&mut ui, "ok")?;
    assert!(ui.screen().id("id:settings-confirm-reset").is_err());
    assert_eq!(
        mobile_client::load_preferences()
            .map_err(|_| "cancel reset")?
            .skip_seconds,
        15
    );
    ui.press("id:settings-reset")?;
    ui.wait_for("id:settings-confirm-reset")?;
    key(&mut ui, "right")?;
    key(&mut ui, "ok")?;
    ui.wait_for("text:已重置")?;
    assert_eq!(
        mobile_client::load_preferences()
            .map_err(|_| "reset")?
            .skip_seconds,
        10
    );
    Ok(())
}

fn open_webdav(ui: &mut Headless) -> Result<(), String> {
    ui.wait_for("id:rail-settings")?;
    ui.press("id:rail-settings")?;
    ui.wait_for("id:settings-cat-4")?;
    ui.press("id:settings-cat-4")?;
    ui.wait_for("id:settings-webdav")?;
    ui.press("id:settings-webdav")?;
    ui.wait_until("WebDAV ready", Duration::from_secs(5), |s| {
        s.enabled("id:settings-webdav-address >> text:未配置") == Ok(true)
    })?;
    Ok(())
}

#[test]
fn webdav_without_secure_storage_only_keeps_fields_in_the_open_page() -> Result<(), String> {
    let (root, mut ui) = guest_with_device(false, false, false, false, Some(800))?;
    open_webdav(&mut ui)?;
    ui.press("id:settings-webdav-address")?;
    let id = "id:settings-webdav-address-input";
    ui.type_text(id, "https://example.org")?;
    ui.submit(id)?;
    ui.wait_for("id:settings-webdav-address >> text:已填写")?;
    key(&mut ui, "back")?;
    ui.press("id:settings-webdav")?;
    ui.wait_for("id:settings-webdav-address >> text:未配置")?;
    assert!(!root.files().join("giligili/settings/webdav.enc").exists());
    Ok(())
}

#[test]
fn webdav_restores_secure_fields_and_clears_obsolete_credentials() -> Result<(), String> {
    let (root, mut ui) = guest_with_device(false, false, false, true, Some(800))?;
    install_credential_cipher(Box::new(TestCipher(Mutex::default()))).map_err(|e| e.to_string())?;
    open_webdav(&mut ui)?;
    ui.press("id:settings-webdav-address")?;
    let id = "id:settings-webdav-address-input";
    ui.type_text(id, "https://user:pw@example.org")?;
    ui.submit(id)?;
    ui.wait_for("text:请在独立的用户名和密码栏中填写凭据。")?;
    ui.clear(id)?;
    ui.type_text(id, "https://example.org")?;
    ui.submit(id)?;
    ui.wait_for("id:settings-webdav-address >> text:已填写")?;
    ui.press("id:settings-webdav-user")?;
    let id = "id:settings-webdav-user-input";
    ui.type_text(id, "test-user")?;
    ui.submit(id)?;
    ui.wait_for("id:settings-webdav-user >> text:已填写")?;
    ui.press("id:settings-webdav-password")?;
    let id = "id:settings-webdav-password-input";
    ui.type_text(id, "temporary")?;
    ui.submit(id)?;
    ui.wait_for("id:settings-webdav-password >> text:已填写")?;
    assert!(!ui.shows("temporary"));
    let settings = root.files().join("giligili/settings");
    let encrypted = settings.join("webdav.enc");
    let saved = std::fs::read_to_string(&encrypted).map_err(|e| e.to_string())?;
    let ordinary = std::fs::read_to_string(settings.join("settings.json")).unwrap_or_default();
    let exported = backup::export(&mobile_client::load_preferences().map_err(|_| "load")?)
        .map_err(|_| "export")?;
    for secret in ["example.org", "temporary", "test-user"] {
        assert!(
            !saved.contains(secret) && !ordinary.contains(secret) && !exported.contains(secret)
        );
    }
    ui.press("id:settings-webdav-password")?;
    ui.type_text(id, "unwritable")?;
    ui.submit(id)?;
    ui.wait_for("text:无法更新本机 WebDAV 配置，请重试。")?;
    assert_eq!(
        std::fs::read_to_string(&encrypted).map_err(|e| e.to_string())?,
        saved
    );
    key(&mut ui, "back")?;
    ui.press("id:settings-webdav-upload")?;
    ui.wait_for("id:settings-confirm-upload")?;
    key(&mut ui, "back")?;
    key(&mut ui, "back")?;
    ui.press("id:settings-webdav")?;
    ui.wait_for("id:settings-webdav-address >> text:已填写")?;
    ui.wait_for("id:settings-webdav-password >> text:已填写")?;
    ui.wait_for("id:settings-webdav-user >> text:已填写")?;
    assert!(!ui.shows("temporary"));
    ui.press("id:settings-webdav-user")?;
    let id = "id:settings-webdav-user-input";
    ui.clear(id)?;
    ui.type_text(id, "different-user")?;
    ui.submit(id)?;
    ui.wait_for("id:settings-webdav-password >> text:可选")?;
    ui.press("id:settings-webdav-address")?;
    let id = "id:settings-webdav-address-input";
    ui.clear(id)?;
    ui.type_text(id, "https://other.example.org")?;
    ui.submit(id)?;
    ui.wait_for("id:settings-webdav-user >> text:可选")?;
    key(&mut ui, "back")?;
    ui.press("id:settings-webdav")?;
    ui.wait_for("id:settings-webdav-address >> text:已填写")?;
    ui.wait_for("id:settings-webdav-user >> text:可选")?;
    ui.press("id:settings-webdav-address")?;
    ui.clear(id)?;
    ui.submit(id)?;
    ui.wait_for("id:settings-webdav-address >> text:未配置")?;
    assert!(!encrypted.exists());
    ui.wait_for("id:settings-webdav-user >> text:可选")?;
    ui.wait_for("id:settings-webdav-password >> text:可选")?;
    Ok(())
}
