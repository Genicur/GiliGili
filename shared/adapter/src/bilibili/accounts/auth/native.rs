use std::num::NonZeroU64;

use base64::{Engine, engine::general_purpose::STANDARD};
use md5::{Digest, Md5};
use reqwest::{blocking::Response, header};
use rsa::{PublicKey, pkcs8::DecodePublicKey, traits::PublicKeyParts};
use serde::Deserialize;
use serde_json::value::RawValue;
use url::{Url, form_urlencoded};
use uuid::Uuid;

use app_core::accounts::auth::native::{
    Attempt, CaptchaChallenge, CaptchaProof, NativeLogin, PasswordCredentials, PhoneChallenge,
    PhoneVerification, SmsCode, SmsRequest, Step, Ticket,
};
use super::{
    Api, AuthError, Session, app_device, auth_envelope, checked_response, decode_app_login, https_url,
    phone_passport_headers, platform_error, read_data, PHONE_BUILD, PHONE_MOBI_APP, PHONE_STATISTICS,
};
use crate::bilibili::signing::sign_phone_app_query;

const PASSPORT: &str = "https://passport.bilibili.com";
const PHONE_CHECK: &str = "loginTelCheck";

impl NativeLogin for Api {
    fn solve_captcha(&self, challenge: &CaptchaChallenge) -> Result<Option<CaptchaProof>, AuthError> {
        super::browser_captcha::solve(challenge)
    }

    fn start(&self, attempt: Attempt, proof: Option<CaptchaProof>) -> Result<Step, AuthError> {
        match attempt {
            Attempt::Password(credentials) => self.password_login(credentials, proof.as_ref()),
            Attempt::Sms(request) => self.send_sms(request, proof.as_ref()),
            Attempt::Confirm(phone) => match proof {
                None => Ok(Step::Captcha(self.register_phone_captcha()?, Attempt::Confirm(phone))),
                Some(proof) => self
                    .send_password_login_code(phone, &proof)
                    .map(|ticket| Step::Sent(Ticket::Confirm(ticket))),
            },
        }
    }

    fn verify(&self, ticket: &Ticket, code: &SmsCode) -> Result<Session, AuthError> {
        match ticket {
            Ticket::Confirm(ticket) => self.verify_password_login_code(ticket, code),
            Ticket::Sms { request, key } => {
                let login_key: WebKey = self.passport_get("/x/passport-login/web/key", &[])?;
                if !valid_token(&login_key.hash) {
                    return Err(AuthError::InvalidResponse);
                }
                let device = encrypt_device(&login_key.key)?;
                let fields = login_fields(&app_device().buvid)
                    .into_iter()
                    .chain([("cid", request.country()), ("tel", request.number())])
                    .chain(device.fields())
                    .chain([
                        ("captcha_key", key.as_str()),
                        ("code", code.as_str()),
                        ("from_pv", "main.my-information.my-login.0.click"),
                        ("from_url", "bilibili%3A%2F%2Fuser_center%2Fmine"),
                    ]);
                let mut response = self.passport_post("/x/passport-login/login/sms", fields, None)?;
                let envelope = auth_envelope(&mut response)?;
                self.finish_app_login(envelope.code, envelope.data.as_deref())
            }
        }
    }
}

fn passport_fields(buvid: &str) -> Vec<(&'static str, &str)> {
    vec![
        ("build", PHONE_BUILD),
        ("buvid", buvid),
        ("disable_rcmd", "0"),
        ("local_id", buvid),
        ("mobi_app", PHONE_MOBI_APP),
        ("platform", "android"),
    ]
}

fn login_fields(buvid: &str) -> Vec<(&'static str, &str)> {
    passport_fields(buvid)
        .into_iter()
        .chain([
            ("c_locale", "zh_CN"),
            ("channel", "master"),
            ("s_locale", "zh_CN"),
            ("statistics", PHONE_STATISTICS),
        ])
        .collect()
}

struct DeviceFields {
    id: &'static str,
    token: String,
}

impl DeviceFields {
    fn fields(&self) -> [(&'static str, &str); 6] {
        [
            ("bili_local_id", self.id),
            ("device", "phone"),
            ("device_id", self.id),
            ("device_name", "android"),
            ("device_platform", "Android15android"),
            ("dt", &self.token),
        ]
    }
}

fn encrypt_device(public_key: &str) -> Result<DeviceFields, AuthError> {
    let key = PublicKey::from_public_key_pem(public_key).map_err(|_| AuthError::InvalidResponse)?;
    let random = Uuid::new_v4();
    let token: String = random.as_bytes()[..16]
        .iter()
        .map(|byte| b"0123456789abcdefghijklmnopqrstuvwxyz"[usize::from(*byte % 36)] as char)
        .collect();
    let token = encrypt(&key, &token)?;
    let token = form_urlencoded::byte_serialize(token.as_bytes()).collect();
    Ok(DeviceFields { id: &app_device().id, token })
}

impl Api {
    fn send_sms(&self, request: SmsRequest, captcha: Option<&CaptchaProof>) -> Result<Step, AuthError> {
        let device = app_device();
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| AuthError::InvalidResponse)?
            .as_millis();
        let session = format!("{:x}", Md5::digest(format!("{}{millis}", device.buvid)));
        let fields = login_fields(&device.buvid).into_iter().chain([
            ("cid", request.country()),
            ("tel", request.number()),
            ("login_session_id", session.as_str()),
        ]);
        let mut response = self.passport_post(
            "/x/passport-login/sms/send",
            fields.chain(captcha.into_iter().flat_map(captcha_fields)),
            None,
        )?;
        let envelope = auth_envelope(&mut response)?;
        match envelope.code {
            0 | -105 => self.sms_step(request, envelope.code, envelope.data.as_deref()),
            code => Err(platform_error(code)),
        }
    }

    fn sms_step(
        &self,
        request: SmsRequest,
        code: i32,
        data: Option<&RawValue>,
    ) -> Result<Step, AuthError> {
        let value = data.and_then(|data| serde_json::from_str::<serde_json::Value>(data.get()).ok());
        if let Some(challenge) = value.as_ref().map(captcha_from_value).transpose()?.flatten() {
            return Ok(Step::Captcha(challenge, Attempt::Sms(request)));
        }
        if code == 0
            && let Some(key) = value
                .as_ref()
                .and_then(|value| value.get("captcha_key"))
                .and_then(serde_json::Value::as_str)
                .filter(|key| valid_token(key))
        {
            return Ok(Step::Sent(Ticket::Sms { request, key: key.to_owned() }));
        }
        self.register_phone_captcha()
            .map(|challenge| Step::Captcha(challenge, Attempt::Sms(request)))
    }

    fn password_login(
        &self,
        credentials: PasswordCredentials,
        captcha: Option<&CaptchaProof>,
    ) -> Result<Step, AuthError> {
        let key: WebKey = self.passport_get("/x/passport-login/web/key", &[])?;
        if !valid_token(&key.hash) {
            return Err(AuthError::InvalidResponse);
        }
        let public_key =
            PublicKey::from_public_key_pem(&key.key).map_err(|_| AuthError::InvalidResponse)?;
        if !(128..=512).contains(&public_key.size()) {
            return Err(AuthError::InvalidResponse);
        }
        if credentials.password().len() + key.hash.len() > public_key.size() - 11 {
            return Err(AuthError::PasswordTooLong);
        }
        let encrypted_password =
            encrypt(&public_key, &format!("{}{}", key.hash, credentials.password()))?;
        let device = encrypt_device(&key.key)?;
        let fields = login_fields(&app_device().buvid)
            .into_iter()
            .chain(device.fields())
            .chain([
                ("from_pv", "main.homepage.avatar-nologin.all.click"),
                ("from_url", "bilibili%3A%2F%2Fpegasus%2Fpromo"),
                ("password", encrypted_password.as_str()),
                ("permission", "ALL"),
                ("username", credentials.account()),
            ]);
        let mut response = self.passport_post(
            "/x/passport-login/oauth2/login",
            fields.chain(captcha.into_iter().flat_map(captcha_fields)),
            None,
        )?;
        let envelope = auth_envelope(&mut response)?;
        match envelope.code {
            0 | -105 => self.password_reply(credentials, envelope.code, envelope.data.as_deref()),
            -629 => Err(AuthError::IncorrectCredentials),
            code => Err(platform_error(code)),
        }
    }

    fn password_reply(
        &self,
        credentials: PasswordCredentials,
        code: i32,
        data: Option<&RawValue>,
    ) -> Result<Step, AuthError> {
        let data = data.ok_or(AuthError::InvalidResponse)?;
        let value: serde_json::Value =
            serde_json::from_str(data.get()).map_err(|_| AuthError::InvalidResponse)?;
        let status = value.get("status").and_then(serde_json::Value::as_i64);
        if code == -105 || (code == 0 && status == Some(1)) {
            let challenge = captcha_from_value(&value)?.ok_or(AuthError::RiskControl)?;
            return Ok(Step::Captcha(challenge, Attempt::Password(credentials)));
        }
        if code != 0 {
            return Err(platform_error(code));
        }
        match status {
            Some(2) => {
                let url = value
                    .get("url")
                    .and_then(serde_json::Value::as_str)
                    .ok_or(AuthError::InvalidResponse)?;
                self.phone_challenge(passport_url(url)?).map(Step::Phone)
            }
            None | Some(0) => {
                let login = decode_app_login(Some(data))?;
                self.verify_app_login(login.token, login.cookies).map(Step::SignedIn)
            }
            Some(_) => Err(AuthError::InvalidResponse),
        }
    }

    fn phone_challenge(&self, url: Url) -> Result<PhoneChallenge, AuthError> {
        if url.path() != "/h5-app/passport/risk/verify" {
            return Err(AuthError::InvalidResponse);
        }
        let [temporary_token, request_id, source] =
            required_query(&url, ["tmp_token", "request_id", "source"])?;
        let status: PhoneInfo =
            self.passport_get("/x/safecenter/user/info", &[("tmp_code", &temporary_token)])?;
        let account = status.account_info;
        if !account.tel_verify {
            return Err(AuthError::PhoneUnavailable);
        }
        let masked_number = account
            .hide_tel
            .filter(|number| {
                (1..=64).contains(&number.len())
                    && number.contains('*')
                    && !number.chars().any(char::is_control)
            })
            .ok_or(AuthError::InvalidResponse)?;
        Ok(PhoneChallenge {
            url,
            temporary_token,
            request_id,
            source,
            masked_number,
            uid: account.mid.ok_or(AuthError::InvalidResponse)?,
        })
    }

    fn register_phone_captcha(&self) -> Result<CaptchaChallenge, AuthError> {
        let response = self
            .transport
            .post(format!("{PASSPORT}/x/safecenter/captcha/pre"))
            .header(header::ACCEPT, "application/json")
            .header(
                header::USER_AGENT,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .send_form([] as [(&str, &str); 0]);
        let data: CaptchaRegistration = read_data(&mut checked_response(response)?)?;
        if data.recaptcha_type.as_deref().is_some_and(|kind| kind != "geetest") {
            return Err(AuthError::RiskControl);
        }
        CaptchaChallenge::parse(data.gee_gt, data.gee_challenge, data.recaptcha_token)
    }

    fn send_password_login_code(
        &self,
        phone: PhoneChallenge,
        captcha: &CaptchaProof,
    ) -> Result<PhoneVerification, AuthError> {
        let fields = [
            ("disable_rcmd", "0"),
            ("sms_type", PHONE_CHECK),
            ("tmp_code", phone.temporary_token.as_str()),
        ];
        let mut response = self.passport_post(
            "/x/safecenter/common/sms/send",
            fields.into_iter().chain(captcha_fields(captcha)),
            Some(&phone.url),
        )?;
        let envelope = auth_envelope(&mut response)?;
        if envelope.code != 0 {
            return Err(platform_error(envelope.code));
        }
        let value: serde_json::Value = envelope
            .data
            .as_deref()
            .and_then(|data| serde_json::from_str(data.get()).ok())
            .ok_or(AuthError::InvalidResponse)?;
        if captcha_from_value(&value)?.is_some() {
            return Err(AuthError::RiskControl);
        }
        let captcha_key = value
            .get("captcha_key")
            .and_then(serde_json::Value::as_str)
            .filter(|key| valid_token(key))
            .ok_or(AuthError::InvalidResponse)?;
        Ok(PhoneVerification { phone, captcha_key: captcha_key.to_owned() })
    }

    fn verify_password_login_code(
        &self,
        verification: &PhoneVerification,
        code: &SmsCode,
    ) -> Result<Session, AuthError> {
        let phone = &verification.phone;
        let data: AuthorizationCode = read_data(&mut self.passport_post(
            "/x/safecenter/login/tel/verify",
            [
                ("type", PHONE_CHECK),
                ("code", code.as_str()),
                ("tmp_code", &phone.temporary_token),
                ("request_id", &phone.request_id),
                ("source", &phone.source),
                ("captcha_key", &verification.captcha_key),
            ],
            Some(&phone.url),
        )?)?;
        if !valid_token(&data.code) {
            return Err(AuthError::InvalidResponse);
        }
        let device = app_device();
        let fields = passport_fields(&device.buvid)
            .into_iter()
            .chain([("code", data.code.as_str()), ("grant_type", "authorization_code")]);
        let mut response = self.passport_post("/x/passport-login/oauth2/access_token", fields, None)?;
        let envelope = auth_envelope(&mut response)?;
        if envelope.code != 0 {
            return Err(platform_error(envelope.code));
        }
        let login = decode_app_login(envelope.data.as_deref())?;
        if login.token.mid != phone.uid {
            return Err(AuthError::AccountChanged);
        }
        self.verify_app_login(login.token, login.cookies)
    }

    fn finish_app_login(&self, code: i32, data: Option<&RawValue>) -> Result<Session, AuthError> {
        if code != 0 {
            return Err(platform_error(code));
        }
        let login = decode_app_login(data)?;
        self.verify_app_login(login.token, login.cookies)
    }

    fn passport_get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, AuthError> {
        let request = self
            .transport
            .get(format!("{PASSPORT}{path}"))
            .no_redirect()
            .independent()
            .no_retry()
            .query_pairs(query.iter().copied());
        let response = phone_passport_headers(request).call();
        read_data(&mut checked_response(response)?)
    }

    fn passport_post<'a>(
        &self,
        path: &str,
        fields: impl IntoIterator<Item = (&'static str, &'a str)>,
        referer: Option<&Url>,
    ) -> Result<Response, AuthError> {
        let params = sign_phone_app_query(fields).map_err(|_| AuthError::InvalidResponse)?;
        let mut request = phone_passport_headers(self.transport.post(format!("{PASSPORT}{path}")));
        if let Some(referer) = referer {
            let mut referer = header::HeaderValue::from_str(referer.as_str())
                .map_err(|_| AuthError::InvalidResponse)?;
            referer.set_sensitive(true);
            request = request.header(header::REFERER, referer);
        }
        checked_response(request.send_form(params))
    }
}

fn encrypt(key: &PublicKey, value: &str) -> Result<String, AuthError> {
    key.pkcs1v15_encrypt(value.as_bytes())
        .map(|bytes| STANDARD.encode(bytes))
        .map_err(|_| AuthError::InvalidResponse)
}

fn captcha_fields(captcha: &CaptchaProof) -> [(&'static str, &str); 4] {
    [
        ("gee_challenge", captcha.challenge()),
        ("gee_seccode", captcha.seccode()),
        ("gee_validate", captcha.validate()),
        ("recaptcha_token", captcha.token()),
    ]
}

fn passport_url(value: &str) -> Result<Url, AuthError> {
    https_url(value)
        .filter(|url| {
            url.host_str() == Some("passport.bilibili.com")
                && url.port().is_none()
                && url.fragment().is_none()
        })
        .ok_or(AuthError::InvalidResponse)
}

fn required_query<const N: usize>(url: &Url, keys: [&str; N]) -> Result<[String; N], AuthError> {
    let mut fields = [const { None }; N];
    for (key, value) in url.query_pairs() {
        if let Some(index) = keys.iter().position(|name| *name == key) {
            if fields[index].is_some() || !valid_token(&value) {
                return Err(AuthError::InvalidResponse);
            }
            fields[index] = Some(value.into_owned());
        }
    }
    if fields.iter().any(Option::is_none) {
        return Err(AuthError::InvalidResponse);
    }
    Ok(fields.map(Option::unwrap_or_default))
}

fn valid_token(value: &str) -> bool {
    (1..=1024).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic())
}

#[derive(Deserialize)]
struct WebKey {
    hash: String,
    key: String,
}

fn captcha_from_value(value: &serde_json::Value) -> Result<Option<CaptchaChallenge>, AuthError> {
    for key in ["url", "recaptcha_url"] {
        if let Some(url) = value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|url| !url.is_empty())
        {
            return captcha_from_url(url).map(Some);
        }
    }
    let field = |key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
    let (Some(gt), Some(challenge), Some(token)) =
        (field("gee_gt"), field("gee_challenge"), field("recaptcha_token"))
    else {
        return Ok(None);
    };
    CaptchaChallenge::parse(gt, challenge, token).map(Some)
}

fn captcha_from_url(value: &str) -> Result<CaptchaChallenge, AuthError> {
    let url = https_url(value)
        .filter(|url| {
            matches!(url.host_str(), Some("passport.bilibili.com" | "www.bilibili.com"))
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or(AuthError::InvalidResponse)?;
    let [gt, challenge, token] = required_query(&url, ["gee_gt", "gee_challenge", "recaptcha_token"])?;
    CaptchaChallenge::parse(gt, challenge, token)
}

#[derive(Deserialize)]
struct PhoneInfo {
    account_info: PhoneAccount,
}

#[derive(Deserialize)]
struct PhoneAccount {
    hide_tel: Option<String>,
    tel_verify: bool,
    mid: Option<NonZeroU64>,
}

#[derive(Deserialize)]
struct CaptchaRegistration {
    gee_gt: String,
    gee_challenge: String,
    recaptcha_token: String,
    recaptcha_type: Option<String>,
}

#[derive(Deserialize)]
struct AuthorizationCode {
    code: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captcha_decoding_accepts_url_and_inline_challenge_fields() {
        let url: serde_json::Value = serde_json::from_str(
            r#"{"recaptcha_url":"https://passport.bilibili.com/verify?gee_gt=g&gee_challenge=c&recaptcha_token=t","captcha_key":""}"#,
        )
        .unwrap();
        let captcha = captcha_from_value(&url).unwrap().unwrap();
        assert_eq!(captcha.gt(), "g");
        let inline: serde_json::Value = serde_json::from_str(
            r#"{"gee_gt":"g","gee_challenge":"c","recaptcha_token":"t","captcha_key":""}"#,
        )
        .unwrap();
        assert_eq!(captcha_from_value(&inline).unwrap().unwrap().gt(), "g");
        let key: serde_json::Value =
            serde_json::from_str(r#"{"captcha_key":"example","recaptcha_url":""}"#).unwrap();
        assert!(captcha_from_value(&key).unwrap().is_none());
    }

    #[test]
    fn native_login_accepts_cookie_envelopes_and_checks_identity_shape() {
        for body in [
            r#"{"token_info":{"mid":"42","access_token":"test"},"cookie_info":[{"name":"SESSDATA","value":"test"}]}"#,
            r#"{"token_info":{"mid":42,"access_token":"test"},"cookie_info":{"cookies":[{"name":"SESSDATA","value":"test"}]}}"#,
            r#"{"mid":42,"access_token":"test","cookie_info":[{"name":"SESSDATA","value":"test"}]}"#,
        ] {
            let raw: Box<RawValue> = serde_json::from_str(body).unwrap();
            let reply = decode_app_login(Some(&raw)).unwrap();
            assert_eq!(reply.token.mid.get(), 42);
            assert_eq!(reply.cookies.cookies.len(), 1);
            let invalid: Box<RawValue> = serde_json::from_str(&body.replace("42", "0")).unwrap();
            assert!(decode_app_login(Some(&invalid)).is_err());
        }
    }

    #[test]
    fn challenge_rejects_untrusted_or_duplicate_parameters() {
        for url in [
            "https://example.test/?gee_gt=g&gee_challenge=c&recaptcha_token=t",
            "https://passport.bilibili.com/?gee_gt=g&gee_challenge=c&recaptcha_token=t&gee_gt=d",
            "https://passport.bilibili.com/?gee_gt=g&gee_challenge=%22&recaptcha_token=t",
        ] {
            assert!(captcha_from_url(url).is_err());
        }
    }
}
