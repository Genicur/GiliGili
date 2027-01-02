use std::{
    collections::VecDeque,
    num::NonZeroU64,
    time::{Duration, UNIX_EPOCH},
};

use app_core::{
    RequestError,
    live_events::{
        DanmakuMedal, DanmakuReport, DanmakuSender, Events, LiveDanmaku, LiveEvent, SuperChat,
    },
};
use async_channel::{Receiver, Sender};
use http::HeaderValue;
use serde::Serialize;
use serde_json::Value;
use url::{Host, Url};

use crate::live::{call_bili_json_opts, parse_u64_field};

const SEEN_DANMAKU_IDS: usize = 256;
#[cfg(target_arch = "wasm32")]
const MIN_RETRY_DELAY_MS: u32 = 2_000;
#[cfg(target_arch = "wasm32")]
const MAX_RETRY_DELAY_MS: u32 = 30_000;
#[cfg(target_arch = "wasm32")]
const WATCHDOG_INTERVAL_MS: u32 = 2_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct DanmuHost {
    pub host: String,
    pub wss_port: u16,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Clone, Debug)]
pub(crate) struct DanmuJoinInfo {
    pub room_id: NonZeroU64,
    pub uid: u64,
    pub token: String,
    pub hosts: Vec<DanmuHost>,
    pub buvid: String,
    pub session: Option<String>,
    pub account: Option<String>,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WsServerMessage {
    Connected,
    Popularity(u64),
    Event(LiveEvent),
    Error { code: Option<i64>, message: String },
    Ignored,
}

pub(crate) struct DanmakuDedup {
    seen: VecDeque<String>,
    cap: usize,
}

impl DanmakuDedup {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            seen: VecDeque::with_capacity(cap),
            cap: cap.max(1),
        }
    }

    pub(crate) fn accept(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id.filter(|s| !s.is_empty()) else {
            return true;
        };
        if self.seen.iter().any(|existing| existing == id) {
            return false;
        }
        if self.seen.len() == self.cap {
            self.seen.pop_front();
        }
        self.seen.push_back(id.to_owned());
        true
    }
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn positive_u64(value: &Value) -> Option<NonZeroU64> {
    parse_u64_field(value).and_then(NonZeroU64::new)
}

fn picture_url(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let parsed = Url::parse(&candidate).ok()?;
    (parsed.scheme() == "https" && parsed.port().is_none() && app_core::bili_image_host(&parsed))
        .then_some(parsed)
}

fn emote_url(value: &Value) -> Option<Url> {
    ["url", "emoticon_url", "gif_url"]
        .into_iter()
        .filter_map(|key| value.get(key).and_then(Value::as_str))
        .find_map(picture_url)
}

pub(crate) fn extract_buvid3_from_cookie(cookie: Option<&HeaderValue>) -> String {
    let Some(raw) = cookie.and_then(|c| c.to_str().ok()) else {
        return String::new();
    };
    for part in raw.split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k.trim() == "buvid3"
        {
            return v.trim().to_owned();
        }
    }
    String::new()
}

pub(crate) fn extract_account_reference_from_cookie(cookie: Option<&HeaderValue>) -> Option<String> {
    let raw = cookie.and_then(|c| c.to_str().ok())?;
    for part in raw.split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k.trim() == "gili_web"
        {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn current_web_session() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        wasm_ws::web_session_token()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

pub(crate) fn parse_danmu_hosts(data: &Value) -> Vec<DanmuHost> {
    let mut out = Vec::new();
    let Some(list) = data.get("host_list").and_then(Value::as_array) else {
        return out;
    };
    for entry in list {
        let Some(host) = entry.get("host").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        let lower = host.to_ascii_lowercase();
        let Ok(Host::Domain(_)) = Host::parse(&lower) else {
            continue;
        };
        if !(lower.ends_with(".chat.bilibili.com") || lower.ends_with(".live.bilibili.com")) {
            continue;
        }
        let port = entry
            .get("wss_port")
            .or_else(|| entry.get("port"))
            .and_then(parse_u64_field)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|&p| p == 443 || p >= 1024)
            .unwrap_or(443);
        if !out.iter().any(|h: &DanmuHost| h.host == lower && h.wss_port == port) {
            out.push(DanmuHost { host: lower, wss_port: port });
            if out.len() >= 16 {
                break;
            }
        }
    }
    out
}

pub(crate) fn parse_history_danmaku(item: &Value) -> Option<LiveDanmaku> {
    let text = item.get("text")?.as_str()?.to_owned();
    let sender = positive_u64(&item["uid"]).map(|uid| DanmakuSender {
        uid,
        name: nonempty(&item["nickname"]).unwrap_or_default().to_owned(),
    });
    let medal = match &item["medal"] {
        Value::Array(parts) => Some(DanmakuMedal {
            name: nonempty(parts.get(1)?)?.to_owned(),
            level: parse_u64_field(parts.first()?)?,
            lit: parts
                .get(11)
                .is_some_and(|v| parse_u64_field(v) == Some(1) || v.as_bool() == Some(true)),
        }),
        Value::Object(_) => Some(DanmakuMedal {
            name: nonempty(&item["medal"]["name"])?.to_owned(),
            level: parse_u64_field(&item["medal"]["level"])?,
            lit: parse_u64_field(&item["medal"]["is_light"]) == Some(1)
                || item["medal"]["is_light"].as_bool() == Some(true),
        }),
        _ => None,
    };
    let id = nonempty(&item["id_str"]).map(str::to_owned);
    let check = &item["check_info"];
    let report = sender.as_ref().and_then(|_| {
        Some(DanmakuReport {
            id: id.clone()?,
            signature: nonempty(&check["ct"])?.to_owned(),
            timestamp: positive_u64(&check["ts"])?.get(),
            kind: parse_u64_field(&item["dm_type"]).unwrap_or(0),
        })
    });
    let reply_to = positive_u64(&item["reply_mid"]).map(|uid| DanmakuSender {
        uid,
        name: nonempty(&item["reply_uname"]).unwrap_or_default().to_owned(),
    });
    let image = emote_url(&item["emoticon"]);
    let emotes = item["emots"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(label, value)| {
            (!label.is_empty()).then_some(())?;
            Some((label.clone(), emote_url(value)?))
        })
        .collect::<Vec<_>>();
    if text.trim().is_empty() && image.is_none() {
        return None;
    }
    Some(LiveDanmaku {
        text,
        sender,
        medal,
        image,
        emotes,
        id,
        reply_to,
        report,
    })
}

pub(crate) fn parse_super_chat(data: &Value) -> Option<SuperChat> {
    let id = positive_u64(&data["id"])?;
    let end_time = parse_u64_field(&data["end_time"])?;
    let price = parse_u64_field(&data["price"])
        .and_then(|p| u32::try_from(p).ok())
        .unwrap_or(0);
    let message = data.get("message")?.as_str()?.to_owned();
    let author = nonempty(&data["user_info"]["uname"]).unwrap_or("用户").to_owned();
    let expires_at = UNIX_EPOCH.checked_add(Duration::from_secs(end_time))?;
    Some(SuperChat { id, author, message, price, expires_at })
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn parse_danmu_msg(info: &[Value]) -> Option<LiveDanmaku> {
    let text = info.get(1)?.as_str()?.to_owned();
    let header = info.first().unwrap_or(&Value::Null);
    let body = &header[15];
    let user = &body["user"];
    let legacy_user = info.get(2).unwrap_or(&Value::Null);
    let uid = positive_u64(&user["uid"]);
    let legacy_uid = positive_u64(&legacy_user[0]);
    let sender = uid.or(legacy_uid).map(|uid| {
        let legacy_name = (legacy_uid == Some(uid)).then(|| nonempty(&legacy_user[1])).flatten();
        DanmakuSender {
            uid,
            name: nonempty(&user["base"]["name"])
                .or(legacy_name)
                .unwrap_or_default()
                .to_owned(),
        }
    });
    let medal = (|| {
        let medal = &user["medal"];
        Some(DanmakuMedal {
            name: nonempty(&medal["name"])?.to_owned(),
            level: parse_u64_field(&medal["level"])?,
            lit: parse_u64_field(&medal["is_light"]) == Some(1)
                || medal["is_light"].as_bool() == Some(true),
        })
    })()
    .or_else(|| {
        let legacy = info.get(3)?;
        Some(DanmakuMedal {
            name: nonempty(&legacy[1])?.to_owned(),
            level: parse_u64_field(&legacy[0])?,
            lit: false,
        })
    });
    let extra = match &body["extra"] {
        Value::String(raw) => serde_json::from_str::<Value>(raw).unwrap_or(Value::Null),
        Value::Object(_) => body["extra"].clone(),
        _ => Value::Null,
    };
    let check = info.get(9).unwrap_or(&Value::Null);
    let id = nonempty(&extra["id_str"]).map(str::to_owned);
    let report = sender.as_ref().and_then(|_| {
        Some(DanmakuReport {
            id: id.clone()?,
            signature: nonempty(&check["ct"])?.to_owned(),
            timestamp: positive_u64(&check["ts"])?.get(),
            kind: parse_u64_field(&extra["dm_type"])?,
        })
    });
    let reply_to = positive_u64(&extra["reply_mid"]).map(|uid| DanmakuSender {
        uid,
        name: nonempty(&extra["reply_uname"]).unwrap_or_default().to_owned(),
    });
    let image = emote_url(&header[13]);
    let emotes = extra["emots"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(label, value)| {
            (!label.is_empty()).then_some(())?;
            Some((label.clone(), emote_url(value)?))
        })
        .collect::<Vec<_>>();
    if text.trim().is_empty() && image.is_none() {
        return None;
    }
    Some(LiveDanmaku {
        text,
        sender,
        medal,
        image,
        emotes,
        id,
        reply_to,
        report,
    })
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn notice_danmaku(text: String, sender: Option<DanmakuSender>, id: Option<String>) -> LiveEvent {
    LiveEvent::Danmaku(Box::new(LiveDanmaku {
        text,
        sender,
        medal: None,
        image: None,
        emotes: Vec::new(),
        id,
        reply_to: None,
        report: None,
    }))
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn parse_bili_event_payload(payload: &Value) -> Option<LiveEvent> {
    let raw_cmd = payload.get("cmd")?.as_str()?;
    let cmd = raw_cmd.split(':').next()?;
    match cmd {
        "DANMU_MSG" => {
            let info = payload.get("info")?.as_array()?;
            parse_danmu_msg(info).map(Box::new).map(LiveEvent::Danmaku)
        }
        "SUPER_CHAT_MESSAGE" | "SUPER_CHAT_MESSAGE_JPN" => {
            parse_super_chat(payload.get("data")?).map(LiveEvent::SuperChat)
        }
        "SEND_GIFT" => {
            let data = payload.get("data")?;
            let gift = nonempty(&data["giftName"]).or_else(|| nonempty(&data["gift_name"]))?;
            let action = nonempty(&data["action"]).unwrap_or("投喂");
            let num = parse_u64_field(&data["num"]).unwrap_or(1).max(1);
            let sender = positive_u64(&data["uid"]).map(|uid| DanmakuSender {
                uid,
                name: nonempty(&data["uname"]).unwrap_or("用户").to_owned(),
            });
            let id = nonempty(&data["tid"])
                .or_else(|| nonempty(&data["batch_combo_id"]))
                .map(|s| format!("gift:{s}"));
            Some(notice_danmaku(format!("{action} {gift} × {num}"), sender, id))
        }
        "COMBO_SEND" => {
            let data = payload.get("data")?;
            let gift = nonempty(&data["gift_name"]).or_else(|| nonempty(&data["giftName"]))?;
            let action = nonempty(&data["action"]).unwrap_or("投喂");
            let num = parse_u64_field(&data["combo_num"])
                .or_else(|| parse_u64_field(&data["total_num"]))
                .unwrap_or(1)
                .max(1);
            let sender = positive_u64(&data["uid"]).map(|uid| DanmakuSender {
                uid,
                name: nonempty(&data["uname"]).unwrap_or("用户").to_owned(),
            });
            let id = nonempty(&data["batch_combo_id"]).map(|s| format!("combo:{s}:{num}"));
            Some(notice_danmaku(format!("{action} {gift} × {num}"), sender, id))
        }
        "GUARD_BUY" => {
            let data = payload.get("data")?;
            let gift = nonempty(&data["gift_name"]).unwrap_or("大航海");
            let num = parse_u64_field(&data["num"]).unwrap_or(1);
            let sender = positive_u64(&data["uid"]).map(|uid| DanmakuSender {
                uid,
                name: nonempty(&data["username"])
                    .or_else(|| nonempty(&data["uname"]))
                    .unwrap_or("用户")
                    .to_owned(),
            });
            let text = if num > 1 {
                format!("开通了 {gift} × {num}")
            } else {
                format!("开通了 {gift}")
            };
            Some(notice_danmaku(text, sender, None))
        }
        "INTERACT_WORD" => {
            let data = payload.get("data")?;
            let msg_type = parse_u64_field(&data["msg_type"]).unwrap_or(1);
            let action = match msg_type {
                1 => "进入直播间",
                2 => "关注了主播",
                3 => "分享了直播间",
                4 => "特别关注了主播",
                5 => "与主播互关了",
                _ => return None,
            };
            let sender = positive_u64(&data["uid"]).map(|uid| DanmakuSender {
                uid,
                name: nonempty(&data["uname"]).unwrap_or("用户").to_owned(),
            });
            Some(notice_danmaku(action.to_owned(), sender, None))
        }
        "WATCHED_CHANGE" => {
            let data = payload.get("data")?;
            let text = nonempty(&data["text_large"])
                .map(str::to_owned)
                .or_else(|| parse_u64_field(&data["num"]).map(|n| format!("{n} 人看过")))?;
            Some(notice_danmaku(text, None, None))
        }
        "ONLINE_RANK_COUNT" => {
            let data = payload.get("data")?;
            let count = parse_u64_field(&data["count"])?;
            (count > 0).then(|| notice_danmaku(format!("高能观众 {count} 人"), None, None))
        }
        "LIVE" => Some(notice_danmaku(String::from("直播已开始"), None, None)),
        "PREPARING" => Some(notice_danmaku(String::from("主播已下播"), None, None)),
        "ROOM_CHANGE" => {
            let data = payload.get("data")?;
            let title = nonempty(&data["title"])?;
            Some(notice_danmaku(format!("直播间标题更新：{title}"), None, None))
        }
        _ => None,
    }
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn parse_ws_server_message(raw: &str) -> WsServerMessage {
    let Ok(msg) = serde_json::from_str::<Value>(raw) else {
        return WsServerMessage::Ignored;
    };
    match msg.get("type").and_then(Value::as_str) {
        Some("connected") => WsServerMessage::Connected,
        Some("popularity") => msg
            .get("count")
            .and_then(parse_u64_field)
            .map_or(WsServerMessage::Ignored, WsServerMessage::Popularity),
        Some("event") => msg
            .get("payload")
            .and_then(parse_bili_event_payload)
            .map_or(WsServerMessage::Ignored, WsServerMessage::Event),
        Some("error") => WsServerMessage::Error {
            code: msg.get("code").and_then(Value::as_i64),
            message: msg
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("直播弹幕连接出错")
                .to_owned(),
        },
        _ => WsServerMessage::Ignored,
    }
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn build_join_payload(info: &DanmuJoinInfo) -> String {
    let mut payload = serde_json::json!({
        "type": "join",
        "roomId": info.room_id.get(),
        "uid": info.uid,
        "token": info.token,
        "hosts": info.hosts,
        "buvid": info.buvid,
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(session) = info.session.as_deref().filter(|s| !s.is_empty()) {
            obj.insert(String::from("session"), Value::String(session.to_owned()));
        }
        if let Some(account) = info.account.as_deref().filter(|s| !s.is_empty()) {
            obj.insert(String::from("account"), Value::String(account.to_owned()));
        }
    }
    payload.to_string()
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn resolve_ws_url(page_href: &str) -> Option<String> {
    let mut parsed = Url::parse(page_href).ok()?;
    let ws_scheme = match parsed.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return None,
    };
    parsed.set_scheme(ws_scheme).ok()?;
    parsed.set_path("/bili-live/ws");
    parsed.set_query(None);
    parsed.set_fragment(None);
    Some(parsed.to_string())
}

fn fetch_initial_history(
    api_base: &str,
    room: NonZeroU64,
    cookie: Option<&HeaderValue>,
    sender: &Sender<Events>,
    dedup: &mut DanmakuDedup,
) {
    let referer = format!("https://live.bilibili.com/{room}");
    let history_path = format!("/xlive/web-room/v1/dM/gethistory?roomid={room}&room_type=0");
    if let Ok(data) = call_bili_json_opts(
        api_base,
        "live",
        "GET",
        &history_path,
        cookie,
        None,
        false,
        false,
        Some(&referer),
    ) && let Some(rows) = data.get("room").and_then(Value::as_array)
    {
        for raw in rows {
            let Some(message) = parse_history_danmaku(raw) else {
                continue;
            };
            if !dedup.accept(message.id.as_deref()) {
                continue;
            }
            if sender
                .try_send(Ok(LiveEvent::HistoryDanmaku(Box::new(message))))
                .is_err()
            {
                break;
            }
        }
    }

    let sc_path = format!("/av/v1/SuperChat/getMessageList?room_id={room}");
    let sc_data = call_bili_json_opts(
        api_base,
        "live",
        "GET",
        &sc_path,
        cookie,
        None,
        false,
        false,
        Some(&referer),
    )
    .or_else(|_| {
        let fallback_path = format!("/xlive/av/v1/SuperChat/getMessageList?room_id={room}");
        call_bili_json_opts(
            api_base,
            "live",
            "GET",
            &fallback_path,
            cookie,
            None,
            false,
            false,
            Some(&referer),
        )
    });
    if let Ok(data) = sc_data
        && let Some(list) = data.get("list").and_then(Value::as_array)
    {
        let now = media_core::time::system_now();
        for item in list {
            if let Some(chat) = parse_super_chat(item)
                && chat.expires_at > now
                && sender.try_send(Ok(LiveEvent::SuperChat(chat))).is_err()
            {
                break;
            }
        }
    }
}

fn build_danmu_join_info(
    room: NonZeroU64,
    user: Option<NonZeroU64>,
    token: String,
    hosts: Vec<DanmuHost>,
    cookie: Option<&HeaderValue>,
    session: Option<String>,
) -> DanmuJoinInfo {
    let account = extract_account_reference_from_cookie(cookie);
    let buvid = if account.is_some() {
        String::new()
    } else {
        extract_buvid3_from_cookie(cookie)
    };
    let session = account.as_ref().and(session);
    DanmuJoinInfo {
        room_id: room,
        uid: user.map_or(0, NonZeroU64::get),
        token,
        hosts,
        buvid,
        session,
        account,
    }
}

fn fetch_danmu_join_info(
    api_base: &str,
    room: NonZeroU64,
    user: Option<NonZeroU64>,
    cookie: Option<&HeaderValue>,
) -> Result<DanmuJoinInfo, RequestError> {
    let referer = format!("https://live.bilibili.com/{room}");
    let path = format!("/xlive/web-room/v1/index/getDanmuInfo?id={room}&type=0&web_location=444.8");
    let data =
        call_bili_json_opts(api_base, "live", "GET", &path, cookie, None, true, false, Some(&referer))?;
    let token = data.get("token").and_then(Value::as_str).unwrap_or("").to_owned();
    let hosts = parse_danmu_hosts(&data);
    if hosts.is_empty() {
        return Err(RequestError::Retryable(String::from("未获取到可用的直播弹幕服务器地址。")));
    }
    Ok(build_danmu_join_info(room, user, token, hosts, cookie, current_web_session()))
}

pub(crate) fn start_live_events(
    api_base: String,
    room: NonZeroU64,
    user: Option<NonZeroU64>,
    cookie: Option<HeaderValue>,
) -> Receiver<Events> {
    let (sender, receiver) = async_channel::bounded(128);
    let mut dedup = DanmakuDedup::new(SEEN_DANMAKU_IDS);
    fetch_initial_history(&api_base, room, cookie.as_ref(), &sender, &mut dedup);
    if sender.is_closed() {
        return receiver;
    }

    match fetch_danmu_join_info(&api_base, room, user, cookie.as_ref()) {
        Ok(join_info) => {
            #[cfg(target_arch = "wasm32")]
            wasm_ws::spawn_ws_session(join_info, sender, dedup);
            #[cfg(not(target_arch = "wasm32"))]
            {
                let _ = (join_info, dedup);
            }
        }
        Err(err) => {
            let _ = sender.try_send(Err(err));
        }
    }

    receiver
}

#[cfg(target_arch = "wasm32")]
mod wasm_ws {
    use std::{cell::RefCell, rc::Rc};

    use app_core::{
        RequestError,
        live_events::{Events, LiveEvent},
    };
    use async_channel::Sender;
    use wasm_bindgen::prelude::*;

    use super::{
        DanmakuDedup, DanmuJoinInfo, MAX_RETRY_DELAY_MS, MIN_RETRY_DELAY_MS, WATCHDOG_INTERVAL_MS,
        WsServerMessage, build_join_payload, parse_ws_server_message, resolve_ws_url,
    };

    #[wasm_bindgen]
    extern "C" {
        type JsWebSocket;
        type JsMessageEvent;

        #[wasm_bindgen(constructor, js_class = "WebSocket", catch)]
        fn new(url: &str) -> Result<JsWebSocket, JsValue>;

        #[wasm_bindgen(method, structural, js_class = "WebSocket", catch)]
        fn send(this: &JsWebSocket, data: &str) -> Result<(), JsValue>;

        #[wasm_bindgen(method, structural, js_class = "WebSocket", catch)]
        fn close(this: &JsWebSocket) -> Result<(), JsValue>;

        #[wasm_bindgen(method, structural, setter, js_class = "WebSocket", js_name = "onopen")]
        fn set_onopen(this: &JsWebSocket, cb: &JsValue);

        #[wasm_bindgen(method, structural, setter, js_class = "WebSocket", js_name = "onmessage")]
        fn set_onmessage(this: &JsWebSocket, cb: &JsValue);

        #[wasm_bindgen(method, structural, setter, js_class = "WebSocket", js_name = "onerror")]
        fn set_onerror(this: &JsWebSocket, cb: &JsValue);

        #[wasm_bindgen(method, structural, setter, js_class = "WebSocket", js_name = "onclose")]
        fn set_onclose(this: &JsWebSocket, cb: &JsValue);

        #[wasm_bindgen(method, structural, getter, js_class = "MessageEvent")]
        fn data(this: &JsMessageEvent) -> JsValue;

        #[wasm_bindgen(js_namespace = ["globalThis", "location"], js_name = "toString", catch)]
        fn location_href() -> Result<String, JsValue>;

        #[wasm_bindgen(js_namespace = ["globalThis", "sessionStorage"], js_name = "getItem", catch)]
        fn session_storage_get_item(key: &str) -> Result<Option<String>, JsValue>;

        #[wasm_bindgen(js_name = "setTimeout")]
        fn set_timeout(cb: &JsValue, ms: u32) -> i32;

        #[wasm_bindgen(js_name = "clearTimeout")]
        fn clear_timeout(id: i32);

        #[wasm_bindgen(js_name = "setInterval")]
        fn set_interval(cb: &JsValue, ms: u32) -> i32;

        #[wasm_bindgen(js_name = "clearInterval")]
        fn clear_interval(id: i32);
    }

    struct WsSession {
        ws_url: String,
        join_payload: String,
        sender: Sender<Events>,
        dedup: DanmakuDedup,
        last_system_notice: Option<String>,
        retry_delay_ms: u32,
        stopped: bool,
        socket: Option<JsWebSocket>,
        on_open: Option<Closure<dyn FnMut()>>,
        on_message: Option<Closure<dyn FnMut(JsMessageEvent)>>,
        on_error: Option<Closure<dyn FnMut()>>,
        on_close: Option<Closure<dyn FnMut()>>,
        reconnect_timer: Option<i32>,
        reconnect_cb: Option<Closure<dyn FnMut()>>,
        watchdog_timer: Option<i32>,
        watchdog_cb: Option<Closure<dyn FnMut()>>,
    }

    impl WsSession {
        fn detach_socket(&mut self) {
            if let Some(ws) = self.socket.take() {
                ws.set_onopen(&JsValue::NULL);
                ws.set_onmessage(&JsValue::NULL);
                ws.set_onerror(&JsValue::NULL);
                ws.set_onclose(&JsValue::NULL);
                let _ = ws.close();
            }
            self.on_open = None;
            self.on_message = None;
            self.on_error = None;
            self.on_close = None;
        }

        fn clear_timers(&mut self) {
            if let Some(id) = self.reconnect_timer.take() {
                clear_timeout(id);
            }
            self.reconnect_cb = None;
            if let Some(id) = self.watchdog_timer.take() {
                clear_interval(id);
            }
            self.watchdog_cb = None;
        }

        fn shutdown(&mut self) {
            if self.stopped {
                return;
            }
            self.stopped = true;
            self.detach_socket();
            self.clear_timers();
        }
    }

    fn connect(session: &Rc<RefCell<WsSession>>) {
        let (ws_url, join_payload) = {
            let mut st = session.borrow_mut();
            if st.stopped || st.sender.is_closed() {
                st.shutdown();
                return;
            }
            st.detach_socket();
            if let Some(id) = st.reconnect_timer.take() {
                clear_timeout(id);
            }
            st.reconnect_cb = None;
            (st.ws_url.clone(), st.join_payload.clone())
        };

        let ws = match JsWebSocket::new(&ws_url) {
            Ok(ws) => ws,
            Err(_) => {
                schedule_reconnect(session, true);
                return;
            }
        };

        let s_open = session.clone();
        let on_open: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            let send_err = {
                let st = s_open.borrow();
                if st.stopped || st.sender.is_closed() {
                    true
                } else if let Some(ref sock) = st.socket {
                    sock.send(&join_payload).is_err()
                } else {
                    true
                }
            };
            if send_err {
                let closed = s_open.borrow().sender.is_closed();
                if closed {
                    s_open.borrow_mut().shutdown();
                } else {
                    schedule_reconnect(&s_open, true);
                }
            }
        });

        let s_msg = session.clone();
        let on_message: Closure<dyn FnMut(JsMessageEvent)> =
            Closure::own_aborting(move |event: JsMessageEvent| {
                let Some(text) = event.data().as_string() else {
                    return;
                };
                let parsed = parse_ws_server_message(&text);
                let mut st = s_msg.borrow_mut();
                if st.stopped || st.sender.is_closed() {
                    st.shutdown();
                    return;
                }
                match parsed {
                    WsServerMessage::Connected => {
                        st.retry_delay_ms = MIN_RETRY_DELAY_MS;
                        if st.sender.try_send(Ok(LiveEvent::Connected)).is_err() && st.sender.is_closed()
                        {
                            st.shutdown();
                        }
                    }
                    WsServerMessage::Popularity(_) | WsServerMessage::Ignored => {}
                    WsServerMessage::Error { message, .. } => {
                        let _ = st.sender.try_send(Err(RequestError::Retryable(message)));
                    }
                    WsServerMessage::Event(event) => {
                        let accept = match &event {
                            LiveEvent::Danmaku(dm) | LiveEvent::HistoryDanmaku(dm) => {
                                if !st.dedup.accept(dm.id.as_deref()) {
                                    false
                                } else if dm.sender.is_none() {
                                    let duplicate_notice =
                                        st.last_system_notice.as_deref() == Some(dm.text.as_str());
                                    if !duplicate_notice {
                                        st.last_system_notice = Some(dm.text.clone());
                                    }
                                    !duplicate_notice
                                } else {
                                    true
                                }
                            }
                            _ => true,
                        };
                        if accept && st.sender.try_send(Ok(event)).is_err() && st.sender.is_closed() {
                            st.shutdown();
                        }
                    }
                }
            });

        let s_err = session.clone();
        let on_error: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            let closed = s_err.borrow().sender.is_closed();
            if closed {
                s_err.borrow_mut().shutdown();
            }
        });

        let s_close = session.clone();
        let on_close: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            schedule_reconnect(&s_close, true);
        });

        ws.set_onopen(on_open.as_ref());
        ws.set_onmessage(on_message.as_ref());
        ws.set_onerror(on_error.as_ref());
        ws.set_onclose(on_close.as_ref());

        let mut st = session.borrow_mut();
        st.socket = Some(ws);
        st.on_open = Some(on_open);
        st.on_message = Some(on_message);
        st.on_error = Some(on_error);
        st.on_close = Some(on_close);
    }

    fn schedule_reconnect(session: &Rc<RefCell<WsSession>>, notify: bool) {
        let delay = {
            let mut st = session.borrow_mut();
            if st.stopped || st.sender.is_closed() {
                st.shutdown();
                return;
            }
            st.detach_socket();
            if st.reconnect_timer.is_some() {
                return;
            }
            if notify {
                let _ = st.sender.try_send(Err(RequestError::Retryable(String::from(
                    "直播弹幕连接已断开，正在重连。",
                ))));
            }
            let current = st.retry_delay_ms;
            st.retry_delay_ms = current.saturating_mul(2).min(MAX_RETRY_DELAY_MS);
            current
        };

        let s_retry = session.clone();
        let cb: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            {
                let mut st = s_retry.borrow_mut();
                st.reconnect_timer = None;
                st.reconnect_cb = None;
            }
            connect(&s_retry);
        });
        let timer_id = set_timeout(cb.as_ref(), delay);
        let mut st = session.borrow_mut();
        if st.stopped {
            clear_timeout(timer_id);
        } else {
            st.reconnect_timer = Some(timer_id);
            st.reconnect_cb = Some(cb);
        }
    }

    pub(super) fn web_session_token() -> Option<String> {
        session_storage_get_item("gili.web.session")
            .ok()
            .flatten()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    pub(super) fn spawn_ws_session(
        join_info: DanmuJoinInfo,
        sender: Sender<Events>,
        dedup: DanmakuDedup,
    ) {
        let Some(ws_url) = location_href().ok().and_then(|href| resolve_ws_url(&href)) else {
            let _ = sender.try_send(Err(RequestError::Unavailable(String::from(
                "无法解析当前页面的 WebSocket 地址。",
            ))));
            return;
        };
        let join_payload = build_join_payload(&join_info);
        let session = Rc::new(RefCell::new(WsSession {
            ws_url,
            join_payload,
            sender,
            dedup,
            last_system_notice: None,
            retry_delay_ms: MIN_RETRY_DELAY_MS,
            stopped: false,
            socket: None,
            on_open: None,
            on_message: None,
            on_error: None,
            on_close: None,
            reconnect_timer: None,
            reconnect_cb: None,
            watchdog_timer: None,
            watchdog_cb: None,
        }));

        let s_watch = session.clone();
        let watchdog: Closure<dyn FnMut()> = Closure::own_aborting(move || {
            let should_stop = {
                let st = s_watch.borrow();
                st.stopped || st.sender.is_closed()
            };
            if should_stop {
                s_watch.borrow_mut().shutdown();
            }
        });
        let watchdog_id = set_interval(watchdog.as_ref(), WATCHDOG_INTERVAL_MS);
        {
            let mut st = session.borrow_mut();
            st.watchdog_timer = Some(watchdog_id);
            st.watchdog_cb = Some(watchdog);
        }

        connect(&session);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_danmu_msg_with_modern_and_legacy_fields() {
        let mut settings = vec![Value::Null; 16];
        settings[13] = json!({"url": "//i0.hdslb.com/bfs/emote/test.png"});
        settings[15] = json!({
            "user": {
                "uid": 12345,
                "base": {"name": "测试观众"},
                "medal": {"name": "粉丝牌", "level": 18, "is_light": 1}
            },
            "extra": r#"{"id_str":"dm-999","dm_type":1,"reply_mid":88,"reply_uname":"主播"}"#
        });
        let mut info = vec![Value::Null; 10];
        info[0] = Value::Array(settings);
        info[1] = Value::String(String::from("前排打卡"));
        info[2] = json!([12345, "legacy_name"]);
        info[9] = json!({"ts": 1700000000, "ct": "sig-abc"});

        let raw = json!({
            "type": "event",
            "payload": {
                "cmd": "DANMU_MSG:4:0:2:2:2:0",
                "info": info
            }
        })
        .to_string();

        let WsServerMessage::Event(LiveEvent::Danmaku(dm)) = parse_ws_server_message(&raw) else {
            panic!("expected Danmaku event");
        };
        assert_eq!(dm.text, "前排打卡");
        assert_eq!(dm.sender.as_ref().unwrap().uid.get(), 12345);
        assert_eq!(dm.sender.as_ref().unwrap().name, "测试观众");
        assert_eq!(dm.medal.as_ref().unwrap().name, "粉丝牌");
        assert_eq!(dm.medal.as_ref().unwrap().level, 18);
        assert!(dm.medal.as_ref().unwrap().lit);
        assert_eq!(dm.id.as_deref(), Some("dm-999"));
        assert_eq!(dm.reply_to.as_ref().unwrap().uid.get(), 88);
        assert_eq!(dm.report.as_ref().unwrap().signature, "sig-abc");
        assert_eq!(dm.image.as_ref().unwrap().as_str(), "https://i0.hdslb.com/bfs/emote/test.png");
    }

    #[test]
    fn parses_super_chat_send_gift_watched_change_and_room_lifecycle() {
        let sc_raw = json!({
            "type": "event",
            "payload": {
                "cmd": "SUPER_CHAT_MESSAGE",
                "data": {
                    "id": "555",
                    "end_time": 1800000000,
                    "price": 50,
                    "message": "加油！",
                    "user_info": {"uname": "热心观众"}
                }
            }
        })
        .to_string();
        let WsServerMessage::Event(LiveEvent::SuperChat(sc)) = parse_ws_server_message(&sc_raw) else {
            panic!("expected SuperChat event");
        };
        assert_eq!(sc.id.get(), 555);
        assert_eq!(sc.author, "热心观众");
        assert_eq!(sc.price, 50);
        assert_eq!(sc.message, "加油！");

        let gift_raw = json!({
            "type": "event",
            "payload": {
                "cmd": "SEND_GIFT",
                "data": {
                    "uid": 99,
                    "uname": "打赏用户",
                    "action": "投喂",
                    "giftName": "辣条",
                    "num": 3,
                    "tid": "t-1"
                }
            }
        })
        .to_string();
        let WsServerMessage::Event(LiveEvent::Danmaku(gift)) = parse_ws_server_message(&gift_raw) else {
            panic!("expected SEND_GIFT event");
        };
        assert_eq!(gift.text, "投喂 辣条 × 3");
        assert_eq!(gift.sender.as_ref().unwrap().name, "打赏用户");
        assert_eq!(gift.id.as_deref(), Some("gift:t-1"));

        let watched_raw = json!({
            "type": "event",
            "payload": {
                "cmd": "WATCHED_CHANGE",
                "data": {"num": 12345, "text_large": "1.2万人看过"}
            }
        })
        .to_string();
        let WsServerMessage::Event(LiveEvent::Danmaku(watched)) = parse_ws_server_message(&watched_raw)
        else {
            panic!("expected WATCHED_CHANGE event");
        };
        assert_eq!(watched.text, "1.2万人看过");
        assert!(watched.sender.is_none());

        let live_raw = json!({
            "type": "event",
            "payload": {"cmd": "LIVE", "roomid": 100}
        })
        .to_string();
        let WsServerMessage::Event(LiveEvent::Danmaku(live_ev)) = parse_ws_server_message(&live_raw)
        else {
            panic!("expected LIVE event");
        };
        assert_eq!(live_ev.text, "直播已开始");

        let prep_raw = json!({
            "type": "event",
            "payload": {"cmd": "PREPARING", "roomid": 100}
        })
        .to_string();
        let WsServerMessage::Event(LiveEvent::Danmaku(prep_ev)) = parse_ws_server_message(&prep_raw)
        else {
            panic!("expected PREPARING event");
        };
        assert_eq!(prep_ev.text, "主播已下播");

        assert_eq!(parse_ws_server_message(r#"{"type":"connected"}"#), WsServerMessage::Connected);
        assert_eq!(
            parse_ws_server_message(r#"{"type":"popularity","count":4200}"#),
            WsServerMessage::Popularity(4200)
        );
    }

    #[test]
    fn dedup_ring_buffer_evicts_oldest_id_at_capacity() {
        let mut dedup = DanmakuDedup::new(2);
        assert!(dedup.accept(Some("a")));
        assert!(!dedup.accept(Some("a")));
        assert!(dedup.accept(Some("b")));
        assert!(dedup.accept(Some("c")));
        assert!(dedup.accept(Some("a")));
        assert!(dedup.accept(None));
    }

    #[test]
    fn resolves_ws_url_and_filters_danmu_hosts() {
        assert_eq!(
            resolve_ws_url("https://nas.local:8443/live/123?foo=1").as_deref(),
            Some("wss://nas.local:8443/bili-live/ws")
        );
        assert_eq!(
            resolve_ws_url("http://192.168.1.5:8787/").as_deref(),
            Some("ws://192.168.1.5:8787/bili-live/ws")
        );
        let hosts = parse_danmu_hosts(&json!({
            "host_list": [
                {"host": "broadcastlv.chat.bilibili.com", "wss_port": 443},
                {"host": "evil.example.com", "wss_port": 443},
                {"host": "broadcastlv.chat.bilibili.com", "wss_port": 443},
                {"host": "tx-gz-live-comet-01.chat.bilibili.com", "wss_port": 2245}
            ]
        }));
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].host, "broadcastlv.chat.bilibili.com");
        assert_eq!(hosts[0].wss_port, 443);
        assert_eq!(hosts[1].wss_port, 2245);
    }

    #[test]
    fn extracts_account_reference_and_builds_join_payload_for_logged_in_and_guest() {
        let logged_in_cookie = HeaderValue::from_static("gili_web=acct-ref-123");
        assert_eq!(
            extract_account_reference_from_cookie(Some(&logged_in_cookie)).as_deref(),
            Some("acct-ref-123")
        );
        assert_eq!(extract_buvid3_from_cookie(Some(&logged_in_cookie)), "");

        let logged_in_with_guest_buvid =
            HeaderValue::from_static("gili_web=acct-ref-123; buvid3=GUEST-XYZ");
        let logged_in_info = build_danmu_join_info(
            NonZeroU64::new(21452505).unwrap(),
            NonZeroU64::new(1001),
            String::from("tok-1"),
            vec![DanmuHost {
                host: String::from("broadcastlv.chat.bilibili.com"),
                wss_port: 443,
            }],
            Some(&logged_in_with_guest_buvid),
            Some(String::from("sess-token-xyz")),
        );
        assert_eq!(logged_in_info.buvid, "");
        assert_eq!(logged_in_info.session.as_deref(), Some("sess-token-xyz"));
        assert_eq!(logged_in_info.account.as_deref(), Some("acct-ref-123"));

        let logged_in_payload: Value =
            serde_json::from_str(&build_join_payload(&logged_in_info)).unwrap();
        assert_eq!(logged_in_payload["type"], "join");
        assert_eq!(logged_in_payload["uid"], 1001);
        assert_eq!(logged_in_payload["buvid"], "");
        assert_eq!(logged_in_payload["session"], "sess-token-xyz");
        assert_eq!(logged_in_payload["account"], "acct-ref-123");

        let guest_cookie = HeaderValue::from_static("buvid3=GUEST-XYZ; b_nut=1700000000");
        assert_eq!(extract_account_reference_from_cookie(Some(&guest_cookie)), None);
        assert_eq!(extract_buvid3_from_cookie(Some(&guest_cookie)), "GUEST-XYZ");

        let guest_info = build_danmu_join_info(
            NonZeroU64::new(21452505).unwrap(),
            None,
            String::from("tok-2"),
            vec![DanmuHost {
                host: String::from("broadcastlv.chat.bilibili.com"),
                wss_port: 443,
            }],
            Some(&guest_cookie),
            Some(String::from("sess-token-xyz")),
        );
        assert_eq!(guest_info.buvid, "GUEST-XYZ");
        assert!(guest_info.session.is_none());
        assert!(guest_info.account.is_none());

        let guest_payload: Value = serde_json::from_str(&build_join_payload(&guest_info)).unwrap();
        assert_eq!(guest_payload["buvid"], "GUEST-XYZ");
        assert!(guest_payload.get("session").is_none());
        assert!(guest_payload.get("account").is_none());
    }
}
