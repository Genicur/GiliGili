use std::{
    io::{self, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use app_core::accounts::auth::{
    AuthError,
    native::{CaptchaChallenge, CaptchaProof},
};
use serde::Deserialize;

const TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REQUEST: usize = 16 * 1024;

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

#[derive(Deserialize)]
struct ProofWire {
    #[serde(rename = "geetest_challenge")]
    challenge: Option<String>,
    #[serde(rename = "geetest_validate")]
    validate: Option<String>,
    #[serde(rename = "geetest_seccode")]
    seccode: Option<String>,
}

pub(super) fn solve(challenge: &CaptchaChallenge) -> Result<Option<CaptchaProof>, AuthError> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| AuthError::RiskControl)?;
    let port = listener.local_addr().map_err(|_| AuthError::RiskControl)?.port();
    listener.set_nonblocking(true).map_err(|_| AuthError::RiskControl)?;
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let page = format!("/{nonce}/");
    let proof_path = format!("{page}proof");
    let url = format!("http://127.0.0.1:{port}{page}");
    open_browser(&url).map_err(|_| AuthError::RiskControl)?;
    let html = page_html(challenge);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if Instant::now() >= deadline {
            return Ok(None);
        }
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(40));
                continue;
            }
            Err(_) => return Err(AuthError::RiskControl),
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let Some(request) = read_request(&mut stream) else {
            continue;
        };
        if request.method == "GET" && request.path == page {
            respond(&mut stream, "200 OK", "text/html; charset=utf-8", html.as_bytes());
            continue;
        }
        if request.method != "POST" || request.path != proof_path {
            respond(&mut stream, "404 Not Found", "text/plain; charset=utf-8", b"not found");
            continue;
        }
        let proof = serde_json::from_slice::<ProofWire>(&request.body)
            .ok()
            .and_then(|wire| challenge.solve(wire.challenge?, wire.validate?, wire.seccode?).ok());
        match proof {
            Some(proof) => {
                respond(&mut stream, "200 OK", "text/plain; charset=utf-8", b"ok");
                return Ok(Some(proof));
            }
            None => {
                respond(&mut stream, "400 Bad Request", "text/plain; charset=utf-8", b"invalid");
                return Ok(None);
            }
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 2048];
    loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if bytes.len() > MAX_REQUEST {
            return None;
        }
        let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let head = std::str::from_utf8(&bytes[..end]).ok()?;
        let mut lines = head.split("\r\n");
        let mut parts = lines.next()?.split_whitespace();
        let method = parts.next()?.to_owned();
        let path = parts.next()?.to_owned();
        let mut length = 0usize;
        for line in lines {
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().ok()?;
            }
        }
        if length > MAX_REQUEST {
            return None;
        }
        let total = end.checked_add(4)?.checked_add(length)?;
        while bytes.len() < total {
            let read = stream.read(&mut buffer).ok()?;
            if read == 0 {
                return None;
            }
            bytes.extend_from_slice(&buffer[..read]);
            if bytes.len() > MAX_REQUEST {
                return None;
            }
        }
        return Some(Request { method, path, body: bytes[end + 4..total].to_vec() });
    }
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|_| stream.write_all(body))
        .and_then(|_| stream.flush());
}

fn page_html(challenge: &CaptchaChallenge) -> String {
    const PAGE: &str = r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' https://*.geetest.com; connect-src 'self' https://*.geetest.com; style-src 'unsafe-inline' https://*.geetest.com; img-src data: blob: https://*.geetest.com; font-src https://*.geetest.com; frame-src https://*.geetest.com; base-uri 'none'; form-action 'none'">
<title>Bilibili 安全验证</title>
<style>body{margin:0;display:grid;place-items:center;min-height:100vh;font:16px system-ui;background:white;color:#292929}main{display:grid;gap:20px;justify-items:center}#status{max-width:28rem;text-align:center}</style>
<main><div id="status">请完成安全验证</div><div id="captcha"></div></main>
<script>
const statusText = document.getElementById("status");
async function finish(body) {
  let ok = false;
  try {
    const response = await fetch("proof", {method: "POST", headers: {"Content-Type": "application/json"}, body: JSON.stringify(body)});
    ok = response.ok;
  } catch (error) {}
  statusText.textContent = ok ? "验证完成，可关闭此页面并返回 GiliGili。" : "验证未完成，请关闭此页面并在 GiliGili 重试。";
}
const fail = () => finish({error: "failed"});
const timer = setTimeout(fail, 280000);
</script>
<script src="https://static.geetest.com/static/js/gt.0.5.0.js" onerror="fail()"></script>
<script>
initGeetest({gt:"__GT__",challenge:"__CHALLENGE__",offline:false,new_captcha:true,product:"bind",https:true,protocol:"https://"}, captcha => {
  captcha.onReady(() => {clearTimeout(timer);captcha.verify();});
  captcha.onSuccess(() => {clearTimeout(timer);finish(captcha.getValidate());});
  captcha.onError(fail);
  captcha.onClose(fail);
});
</script>
</html>"#;
    PAGE.replace("__GT__", challenge.gt())
        .replace("__CHALLENGE__", challenge.challenge())
}

#[cfg(target_os = "windows")]
fn open_browser(url: &str) -> io::Result<()> {
    Command::new("rundll32")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(target_os = "macos")]
fn open_browser(url: &str) -> io::Result<()> {
    Command::new("open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_browser(url: &str) -> io::Result<()> {
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(not(any(unix, target_os = "windows")))]
fn open_browser(_: &str) -> io::Result<()> {
    Err(io::Error::new(ErrorKind::Unsupported, "browser captcha is unavailable"))
}
