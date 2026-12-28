use std::num::NonZeroU64;

use app_core::accounts::{
    Account, Identity,
    auth::authorize::{DeviceAuthError, DeviceLoginScene},
};

pub const TITLE: &str = "扫码授权";
pub const VERIFY: &str = "请用哔哩哔哩 App 扫码验证";
pub const INVALID: &str = "未识别到哔哩哔哩登录二维码";
pub const SHORT_LOGIN: &str = "仅登录 24 小时";

pub fn default_account(accounts: &[Account], main: Identity) -> Option<NonZeroU64> {
    accounts
        .iter()
        .find(|account| Identity::Saved(account.mid) == main)
        .or_else(|| accounts.first())
        .map(|account| account.mid)
}

pub fn title(scene: &DeviceLoginScene) -> String {
    if scene.requires_phone_verification {
        return VERIFY.into();
    }
    let target = scene
        .app_title
        .as_deref()
        .unwrap_or_else(|| scene.target.device_label());
    format!("允许登录{target}吗？")
}

pub fn location(scene: &DeviceLoginScene) -> Option<String> {
    if scene.location_diff {
        return Some(match &scene.location {
            Some(place) => format!("异地登录 · {place}。非本人操作请取消。"),
            None => "异地登录，非本人操作请取消。".into(),
        });
    }
    scene.location.as_ref().map(|place| format!("登录地点 · {place}"))
}

pub fn confirm_label(remote: bool, short: bool, submitting: bool) -> &'static str {
    match (submitting, remote, short) {
        (true, _, _) => "正在授权…",
        (_, true, _) => "仍允许登录",
        (_, _, true) => "允许登录 24 小时",
        _ => "允许登录",
    }
}

pub fn error(error: DeviceAuthError) -> String {
    match error {
        DeviceAuthError::Expired => "二维码已过期，请刷新后重试".into(),
        DeviceAuthError::InvalidQr => INVALID.into(),
        DeviceAuthError::RequiresPhoneVerification => VERIFY.into(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::accounts::{LoginMethod, auth::authorize::DeviceLoginTarget};

    #[test]
    fn prefers_the_main_account_and_falls_back_to_a_saved_one() {
        let account = |mid| Account {
            mid, name: "同名".into(), method: LoginMethod::App
        };
        let first = NonZeroU64::MIN;
        let second = NonZeroU64::new(2).unwrap();
        let accounts = [account(first), account(second)];
        assert_eq!(default_account(&accounts, Identity::Saved(second)), Some(second));
        assert_eq!(default_account(&accounts[..1], Identity::Saved(second)), Some(first));
        assert_eq!(default_account(&accounts, Identity::Guest), Some(first));
        assert_eq!(default_account(&[], Identity::Guest), None);
    }

    #[test]
    fn missing_location_does_not_hide_a_remote_login_warning() -> Result<(), &'static str> {
        let mut scene = DeviceLoginScene {
            target: DeviceLoginTarget::parse("https://passport.bilibili.com/h5-app/passport/login/scan-pad?auth_code=test&mobi_app=android_tv_yst").ok_or("target")?,
            app_title: None, location: None, location_diff: false, checked: false,
            requires_phone_verification: false, supports_transient: false, environments: vec![],
        };
        assert_eq!(title(&scene), "允许登录云视听小电视吗？");
        assert_eq!(location(&scene), None);
        scene.location_diff = true;
        assert!(location(&scene).is_some_and(|text| text.contains("异地登录")));
        scene.requires_phone_verification = true;
        assert_eq!(title(&scene), VERIFY);
        Ok(())
    }
}
