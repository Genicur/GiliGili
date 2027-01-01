use super::*;
use std::{io::Read, net::IpAddr};
use axum::extract::{
    ConnectInfo,
    ws::{Message, WebSocket, WebSocketUpgrade},
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::time::{timeout, interval, MissedTickBehavior};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message as Upstream},
};

const FRAME_LIMIT: usize = 1024 * 1024;
const DECODE_LIMIT: usize = 4 * 1024 * 1024;
const CONNECT: Duration = Duration::from_secs(8);

#[derive(Deserialize)]
struct Host {
    host: String,
    #[serde(alias = "wss_port")]
    port: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Join {
    #[serde(rename = "type")]
    kind: String,
    room_id: u64,
    #[serde(default)]
    uid: u64,
    token: String,
    #[serde(default)]
    buvid: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    account: String,
    hosts: Vec<Host>,
}

impl Join {
    fn valid(&self) -> bool {
        self.kind == "join"
            && self.room_id > 0
            && self.token.len() <= 4096
            && self.buvid.len() <= 256
            && self.session.len() <= 256
            && self.account.len() <= 256
            && (1..=16).contains(&self.hosts.len())
            && self.hosts.iter().all(|host| {
                proxy::hostname(&host.host)
                    && (host.host.ends_with(".chat.bilibili.com")
                        || host.host.ends_with(".live.bilibili.com"))
                    && matches!(host.port.unwrap_or(443), 443 | 1024..)
            })
    }
}

pub async fn upgrade(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    ws.max_message_size(64 * 1024).on_upgrade(move |mut client| async move {
        if let Err(message) = session(&app, peer.ip(), &headers, &mut client).await {
            let _ = client
                .send(Message::Text(json!({"type":"error","message":message}).to_string().into()))
                .await;
        }
        let _ = client.send(Message::Close(None)).await;
    })
}

async fn resolve_buvid(
    app: &Server,
    peer: IpAddr,
    headers: &HeaderMap,
    join: &Join,
) -> Result<String, &'static str> {
    if join.account.is_empty() {
        return Ok(join.buvid.clone());
    }
    if join.session.is_empty() {
        return Err("无效的会话凭据");
    }
    let pool = app
        .sessions
        .get_by_token(&join.session, peer, headers)
        .map_err(|_| "无效的会话凭据")?;
    let stored = pool
        .live_buvid(join.account.clone(), join.uid)
        .await
        .map_err(|_| "无效的账号会话")?;
    Ok(stored.unwrap_or_default())
}

async fn session(
    app: &Server,
    peer: IpAddr,
    headers: &HeaderMap,
    client: &mut WebSocket,
) -> Result<(), &'static str> {
    let Ok(Some(Ok(Message::Text(text)))) = timeout(CONNECT, client.recv()).await else {
        return Err("缺少直播间信息");
    };
    let join = serde_json::from_str::<Join>(&text)
        .ok()
        .filter(Join::valid)
        .ok_or("无效的直播间参数")?;
    let buvid = resolve_buvid(app, peer, headers, &join).await?;
    let auth = json!({
        "uid": join.uid,
        "roomid": join.room_id,
        "protover": 3,
        "buvid": buvid,
        "platform": "web",
        "type": 2,
        "key": join.token
    });
    let mut socket = None;
    for host in join.hosts {
        let url = format!("wss://{}:{}/sub", host.host, host.port.unwrap_or(443));
        let config = WebSocketConfig::default()
            .max_message_size(Some(FRAME_LIMIT))
            .max_frame_size(Some(FRAME_LIMIT));
        tokio::select! {
            _ = client.recv() => return Ok(()),
            result = timeout(CONNECT, connect_async_with_config(url, Some(config), false)) => {
                if let Ok(Ok((ws, _))) = result {
                    socket = Some(ws);
                    break;
                }
            }
        }
    }
    let mut upstream = socket.ok_or("无法连接直播弹幕服务器")?;
    let disconnected = "直播连接中断";
    upstream
        .send(Upstream::binary(wire::packet(7, 3, auth.to_string().as_bytes())))
        .await
        .map_err(|_| disconnected)?;
    let mut heartbeat = interval(Duration::from_secs(30));
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    heartbeat.tick().await;
    loop {
        tokio::select! {
            msg = client.recv() => {
                if matches!(msg, None | Some(Err(_) | Ok(Message::Close(_)))) {
                    break;
                }
            }
            _ = heartbeat.tick() => {
                let frame = wire::packet(2, 1, b"[object Object]");
                upstream.send(Upstream::binary(frame)).await.map_err(|_| disconnected)?;
            }
            msg = upstream.next() => match msg {
                Some(Ok(Upstream::Binary(data))) => {
                    let mut events = Vec::new();
                    let mut remaining = DECODE_LIMIT;
                    decode(&data, 0, &mut remaining, &mut events).ok_or("弹幕数据包解码失败")?;
                    for event in events {
                        let message = Message::Text(event.to_string().into());
                        client.send(message).await.map_err(|_| disconnected)?;
                    }
                }
                Some(Ok(Upstream::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            }
        }
    }
    Ok(())
}

fn decode(bytes: &[u8], depth: u8, remaining: &mut usize, events: &mut Vec<Value>) -> Option<()> {
    if depth > 4 {
        return None;
    }
    for frame in wire::Packets(bytes) {
        if events.len() >= 4096 {
            return None;
        }
        match frame.operation {
            8 => {
                let code = serde_json::from_slice::<Value>(frame.body)
                    .ok()
                    .and_then(|v| v["code"].as_i64())?;
                events.push(if code == 0 {
                    json!({"type":"connected"})
                } else {
                    json!({"type":"error","code":code,"message":"直播弹幕鉴权失败"})
                });
            }
            3 => events.push(
                json!({"type":"popularity","count":u32::from_be_bytes(*frame.body.first_chunk::<4>()?)}),
            ),
            5 if frame.version <= 1 => {
                if let Ok(payload) = serde_json::from_slice::<Value>(frame.body) {
                    events.push(json!({"type":"event","payload":payload}))
                }
            }
            5 if matches!(frame.version, 2 | 3) => {
                let input: Box<dyn Read + '_> = if frame.version == 2 {
                    Box::new(flate2::read::ZlibDecoder::new(frame.body))
                } else {
                    Box::new(brotli_decompressor::Decompressor::new(frame.body, 4096))
                };
                let mut data = Vec::new();
                input.take(*remaining as u64 + 1).read_to_end(&mut data).ok()?;
                *remaining = remaining.checked_sub(data.len())?;
                decode(&data, depth + 1, remaining, events)?;
            }
            _ => {}
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn decodes_live_batches_in_order() {
        let data = [
            wire::packet(8, 1, br#"{"code":0}"#),
            wire::packet(3, 1, &54321_u32.to_be_bytes()),
            wire::packet(5, 0, br#"{"cmd":"DANMU_MSG"}"#),
            wire::packet(
                5,
                3,
                &[
                    11, 17, 128, 0, 0, 0, 35, 0, 16, 0, 0, 0, 0, 0, 5, 0, 0, 0, 1, 123, 34, 99, 109,
                    100, 34, 58, 34, 83, 69, 78, 68, 95, 71, 73, 70, 84, 34, 125, 3,
                ],
            ),
            wire::packet(8, 1, br#"{"code":-101}"#),
        ]
        .concat();
        let mut events = Vec::new();
        let mut limit = DECODE_LIMIT;
        decode(&data, 0, &mut limit, &mut events).unwrap();
        assert_eq!(events[0]["type"], "connected");
        assert_eq!(events[1]["count"], 54321);
        assert_eq!(events[2]["payload"]["cmd"], "DANMU_MSG");
        assert_eq!(events[3]["payload"]["cmd"], "SEND_GIFT");
        assert_eq!(events[4]["code"], -101);
    }

    #[test]
    fn compressed_frames_share_the_decode_limit() -> std::io::Result<()> {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let frame = wire::packet(5, 0, br#"{"cmd":"DANMU_MSG"}"#);
        encoder.write_all(&frame)?;
        let packet = wire::packet(5, 2, &encoder.finish()?);
        let mut events = Vec::new();
        let mut limit = frame.len();
        assert_eq!(decode(&packet, 0, &mut limit, &mut events), Some(()));
        assert_eq!(events[0]["payload"]["cmd"], "DANMU_MSG");
        assert_eq!(limit, 0);
        assert_eq!(decode(&packet, 0, &mut limit, &mut events), None);
        Ok(())
    }

    fn make_join(uid: u64, buvid: &str, session: &str, account: &str) -> Join {
        Join {
            kind: "join".into(),
            room_id: 21452505,
            uid,
            token: "tok".into(),
            buvid: buvid.into(),
            session: session.into(),
            account: account.into(),
            hosts: vec![Host {
                host: "broadcastlv.chat.bilibili.com".into(),
                port: Some(443),
            }],
        }
    }

    #[tokio::test]
    async fn resolve_buvid_populates_logged_in_buvid_and_rejects_forged_sessions() {
        use app_core::accounts::{Account, Buvid, Cookies, Identity, LoginMethod, LoginRequest, Session};
        use std::num::NonZeroU64;

        let root = tempfile::tempdir().unwrap();
        let options = Options::parse_from(["web"]);
        let server = Arc::new(Server {
            sessions: sessions::Sessions::new(root.path().to_path_buf()),
            access: access::Access::new(&options).unwrap(),
            proxy: proxy::Proxy::new().unwrap(),
            assets: assets::Assets::load(&Options {
                dist: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../nsh/web")),
                ..options
            })
            .unwrap(),
        });
        let peer: SocketAddr = "127.0.0.1:45678".parse().unwrap();
        let headers = HeaderMap::new();
        let opened = sessions::open(
            State(server.clone()),
            ConnectInfo(peer),
            headers.clone(),
            Json(serde_json::from_str("{}").unwrap()),
        )
        .await
        .unwrap()
        .0;
        let session_key = opened["session"].as_str().unwrap().to_owned();
        let pool = server.sessions.get_by_token(&session_key, peer.ip(), &headers).unwrap();

        let mid_with_buvid = NonZeroU64::new(1001).unwrap();
        let session_a = Session::new(
            Account {
                mid: mid_with_buvid,
                name: "UserA".into(),
                method: LoginMethod::Cookie,
            },
            Cookies::parse("SESSDATA=aaa; bili_jct=csrf_a; buvid3=COOKIE-BUVID-A").unwrap(),
            None,
        );
        let _ = pool.challenge("qr-a".into()).await.unwrap();
        let pending_a = pool.confirm("qr-a".into(), session_a).await.unwrap();
        let login_ref_a = pending_a["reference"].as_str().unwrap().to_owned();
        let dir_a = pool
            .change(
                "/login".into(),
                login_ref_a,
                serde_json::to_string(&LoginRequest::Add).unwrap(),
            )
            .await
            .unwrap();
        let account_ref_a = dir_a["directory"]["accounts"][0]["reference"]
            .as_str()
            .unwrap()
            .to_owned();

        let from_cookie = resolve_buvid(
            &server,
            peer.ip(),
            &headers,
            &make_join(1001, "FORGED-GUEST-BUVID", &session_key, &account_ref_a),
        )
        .await
        .unwrap();
        assert_eq!(from_cookie, "COOKIE-BUVID-A");

        pool.save_buvid_for_test(
            Identity::Saved(mid_with_buvid),
            Buvid::parse("BUVID3-REAL-A").unwrap(),
        )
        .await;

        let mid_without_buvid = NonZeroU64::new(1002).unwrap();
        let session_b = Session::new(
            Account {
                mid: mid_without_buvid,
                name: "UserB".into(),
                method: LoginMethod::Cookie,
            },
            Cookies::parse("SESSDATA=bbb; bili_jct=csrf_b").unwrap(),
            None,
        );
        let _ = pool.challenge("qr-b".into()).await.unwrap();
        let pending_b = pool.confirm("qr-b".into(), session_b).await.unwrap();
        let login_ref_b = pending_b["reference"].as_str().unwrap().to_owned();
        let dir_b = pool
            .change(
                "/login".into(),
                login_ref_b,
                serde_json::to_string(&LoginRequest::Add).unwrap(),
            )
            .await
            .unwrap();
        let account_ref_b = dir_b["directory"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["account"]["mid"] == 1002)
            .unwrap()["reference"]
            .as_str()
            .unwrap()
            .to_owned();

        let resolved = resolve_buvid(
            &server,
            peer.ip(),
            &headers,
            &make_join(1001, "FORGED-GUEST-BUVID", &session_key, &account_ref_a),
        )
        .await
        .unwrap();
        assert_eq!(resolved, "BUVID3-REAL-A");

        let no_client_fallback = resolve_buvid(
            &server,
            peer.ip(),
            &headers,
            &make_join(1002, "CLIENT-GUEST-BUVID", &session_key, &account_ref_b),
        )
        .await
        .unwrap();
        assert_eq!(no_client_fallback, "");

        assert!(
            resolve_buvid(
                &server,
                peer.ip(),
                &headers,
                &make_join(0, "", &session_key, &account_ref_a),
            )
            .await
            .is_err()
        );
        assert!(
            resolve_buvid(
                &server,
                peer.ip(),
                &headers,
                &make_join(1002, "", &session_key, &account_ref_a),
            )
            .await
            .is_err()
        );
        assert!(
            resolve_buvid(
                &server,
                peer.ip(),
                &headers,
                &make_join(1001, "", &session_key, "forged-account-ref"),
            )
            .await
            .is_err()
        );
        assert!(
            resolve_buvid(
                &server,
                peer.ip(),
                &headers,
                &make_join(1001, "", "forged-session-key", &account_ref_a),
            )
            .await
            .is_err()
        );
        assert!(
            resolve_buvid(&server, peer.ip(), &headers, &make_join(1001, "", "", &account_ref_a),)
                .await
                .is_err()
        );

        let opened_other = sessions::open(
            State(server.clone()),
            ConnectInfo(peer),
            headers.clone(),
            Json(serde_json::from_str("{}").unwrap()),
        )
        .await
        .unwrap()
        .0;
        let other_session_key = opened_other["session"].as_str().unwrap().to_owned();
        assert!(
            resolve_buvid(
                &server,
                peer.ip(),
                &headers,
                &make_join(1001, "", &other_session_key, &account_ref_a),
            )
            .await
            .is_err()
        );

        let _ = pool
            .change("/forget".into(), account_ref_a.clone(), String::new())
            .await
            .unwrap();
        assert!(
            resolve_buvid(
                &server,
                peer.ip(),
                &headers,
                &make_join(1001, "", &session_key, &account_ref_a),
            )
            .await
            .is_err()
        );

        let guest = resolve_buvid(&server, peer.ip(), &headers, &make_join(0, "GUEST-BUVID3", "", ""))
            .await
            .unwrap();
        assert_eq!(guest, "GUEST-BUVID3");

        let unauthenticated_uid =
            resolve_buvid(&server, peer.ip(), &headers, &make_join(1001, "", "", ""))
                .await
                .unwrap();
        assert_eq!(unauthenticated_uid, "");
    }
}
