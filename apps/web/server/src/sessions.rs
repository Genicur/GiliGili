use super::*;
use std::{collections::HashMap, net::IpAddr, sync::Mutex, time::Instant};
use app_core::accounts::{Accounts, Identity, LoginRequest, Purpose, Session};
use axum::extract::ConnectInfo;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use serde_json::Value;
use storage::accounts::AccountStore;

const IDLE: Duration = Duration::from_secs(12 * 3600);
const UNAUTHORIZED: StatusCode = StatusCode::UNAUTHORIZED;
const FAILED: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;
const CONFLICT: StatusCode = StatusCode::CONFLICT;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
type Result<T> = std::result::Result<T, StatusCode>;

fn token() -> Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| FAILED)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

struct Launch {
    ticket: String,
    address: SocketAddr,
    expires: Instant,
    database: PathBuf,
}

struct Browser {
    address: Option<SocketAddr>,
    last_use: Instant,
    pool: Pool,
}

#[derive(Clone)]
pub struct Pool(Arc<Mutex<Directory>>);

struct Challenge {
    reference: String,
    key: String,
    expires: Instant,
}

pub(super) enum Database {
    Desktop(PathBuf),
    Guest(PathBuf),
    Independent(PathBuf),
}

struct Directory {
    db: AccountStore,
    source: Database,
    references: HashMap<String, Session>,
    revision: u64,
    data_version: i64,
    qr: Option<Challenge>,
    pending: Option<(String, Session, Instant)>,
    guest: String,
}

impl Directory {
    fn snapshot(&mut self) -> Result<Value> {
        let version = self.db.data_version().map_err(|_| FAILED)?;
        let (accounts, selected) = self.db.snapshot().map_err(|_| FAILED)?;
        let mut entries = Vec::new();
        let mut references = HashMap::new();
        for account in accounts {
            let Some(session) = self.db.session(account.mid).map_err(|_| FAILED)? else {
                continue;
            };
            let reference = match self
                .references
                .iter()
                .find(|(_, s)| s.account().mid == account.mid && s.cookies() == session.cookies())
            {
                Some((key, _)) => key.clone(),
                None => token()?,
            };
            entries.push(json!({"account":account,"reference":reference}));
            references.insert(reference, session);
        }
        self.references = references;
        let purposes = Purpose::ALL
            .into_iter()
            .zip(selected)
            .map(|(purpose, identity)| {
                (
                    purpose,
                    match identity {
                        Identity::Saved(mid) => Some(mid.get()),
                        Identity::Guest => None,
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        self.data_version = version;
        self.revision += 1;
        let shared = matches!(self.source, Database::Desktop(_));
        Ok(json!({"revision":self.revision,"accounts":entries,"purposes":purposes,"shared":shared}))
    }

    fn change(&mut self, path: &str, reference: &str, body: &str) -> Result<Value> {
        #[derive(Deserialize)]
        struct Selection {
            purpose: Option<Purpose>,
            identity: Identity,
        }
        let result = match path {
            "/snapshot" => {
                let revision: u64 = serde_json::from_str(body).map_err(|_| BAD)?;
                if revision == self.revision
                    && self.data_version == self.db.data_version().map_err(|_| FAILED)?
                {
                    return Ok(json!({"directory":null, "result":null}));
                }
                Value::Null
            }
            "/select" => {
                let selection: Selection = serde_json::from_str(body).map_err(|_| BAD)?;
                json!(
                    self.db
                        .select_identity(selection.purpose, selection.identity)
                        .map_err(|_| CONFLICT)?
                )
            }
            "/login" => {
                let request: LoginRequest = serde_json::from_str(body).map_err(|_| BAD)?;
                let (key, session, expiry) = self.pending.as_ref().ok_or(CONFLICT)?;
                if key != reference || Instant::now() >= *expiry {
                    return Err(CONFLICT);
                }
                if let Database::Guest(path) = &self.source {
                    request.validate_session(&self.db, session).map_err(|_| CONFLICT)?;
                    self.db.preview_login(request).map_err(|_| CONFLICT)?;
                    let mut directory = std::fs::DirBuilder::new();
                    directory.recursive(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::DirBuilderExt;
                        directory.mode(0o700);
                    }
                    directory.create(path.parent().ok_or(FAILED)?).map_err(|_| FAILED)?;
                    self.db = AccountStore::open(path).map_err(|_| FAILED)?;
                    self.source = Database::Independent(path.clone());
                }
                let outcome = self.db.login(request, session).map_err(|_| CONFLICT)?;
                self.pending = None;
                json!(outcome.bound_guest_history)
            }
            "/forget" => {
                let removed = match self.references.get(reference) {
                    Some(session) => self.db.forget_session(session).map_err(|_| FAILED)?,
                    None => false,
                };
                if removed
                    && let Database::Independent(path) = &self.source
                    && self.db.accounts().map_err(|_| FAILED)?.is_empty()
                {
                    self.db = AccountStore::in_memory().map_err(|_| FAILED)?;
                    if let Err(error) = std::fs::remove_file(path) {
                        eprintln!("无法清理已清空的网页账号库（{}）", error.kind());
                    }
                    self.source = Database::Guest(path.clone());
                }
                json!(removed)
            }
            _ => return Err(BAD),
        };
        Ok(json!({"directory":self.snapshot()?,"result":result}))
    }
}

impl Pool {
    pub(super) async fn new(database: Database) -> Result<Self> {
        tokio::task::spawn_blocking(move || {
            let db = match &database {
                Database::Desktop(path) | Database::Independent(path) => AccountStore::open(path),
                Database::Guest(_) => AccountStore::in_memory(),
            }
            .map_err(|_| FAILED)?;
            Ok(Self(Arc::new(Mutex::new(Directory {
                db,
                source: database,
                references: HashMap::new(),
                revision: 0,
                data_version: 0,
                qr: None,
                pending: None,
                guest: String::new(),
            }))))
        })
        .await
        .map_err(|_| FAILED)?
    }

    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Directory) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let pool = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = pool.lock().map_err(|_| FAILED)?;
            operation(&mut state)
        })
        .await
        .map_err(|_| FAILED)?
    }

    pub async fn change(&self, path: String, reference: String, body: String) -> Result<Value> {
        self.run(move |state| state.change(&path, &reference, &body)).await
    }

    pub async fn credentials(&self, reference: String) -> Result<(String, Option<String>)> {
        self.run(move |state| {
            if reference.is_empty() {
                return Ok((state.guest.clone(), None));
            }
            let previous = state.references.get(&reference).ok_or(CONFLICT)?;
            let mid = previous.account().mid;
            let session = state
                .db
                .session(mid)
                .map_err(|_| FAILED)?
                .filter(|s| s.cookies() == previous.cookies())
                .ok_or(CONFLICT)?;
            let buvid = state.db.buvid(Identity::Saved(mid)).map_err(|_| FAILED)?;
            Ok((session.cookies().encoded(buvid.as_ref()), session.csrf().map(str::to_owned)))
        })
        .await
    }

    pub async fn live_buvid(&self, reference: String, claimed_uid: u64) -> Result<Option<String>> {
        self.run(move |state| {
            let previous = state.references.get(&reference).ok_or(UNAUTHORIZED)?;
            let mid = previous.account().mid;
            if claimed_uid != mid.get() {
                return Err(StatusCode::FORBIDDEN);
            }
            let session = state
                .db
                .session(mid)
                .map_err(|_| FAILED)?
                .filter(|s| s.cookies() == previous.cookies())
                .ok_or(UNAUTHORIZED)?;
            let buvid = state
                .db
                .buvid(Identity::Saved(mid))
                .map_err(|_| FAILED)?
                .map(|b| b.as_str().to_owned())
                .or_else(|| session.cookies().get("buvid3").map(str::to_owned));
            Ok(buvid)
        })
        .await
    }

    #[cfg(test)]
    pub(crate) async fn save_buvid_for_test(
        &self,
        identity: Identity,
        buvid: app_core::accounts::Buvid,
    ) {
        self.run(move |state| state.db.set_buvid(identity, Some(&buvid)).map_err(|_| FAILED))
            .await
            .unwrap();
    }

    pub async fn guest(&self, value: String) -> Result<()> {
        self.run(move |s| {
            s.guest = value;
            Ok(())
        })
        .await
    }

    pub async fn challenge(&self, key: String) -> Result<String> {
        self.run(move |s| {
            let reference = token()?;
            s.qr = Some(Challenge {
                reference: reference.clone(),
                key,
                expires: Instant::now() + Duration::from_secs(180),
            });
            s.pending = None;
            Ok(reference)
        })
        .await
    }

    pub async fn challenge_key(&self, reference: String) -> Result<String> {
        self.run(move |s| {
            s.qr.as_ref()
                .filter(|qr| qr.reference == reference && Instant::now() < qr.expires)
                .map(|qr| qr.key.clone())
                .ok_or(CONFLICT)
        })
        .await
    }

    pub async fn confirm(&self, key: String, session: Session) -> Result<Value> {
        self.run(move |s| {
            if !s
                .qr
                .as_ref()
                .is_some_and(|qr| qr.key == key && Instant::now() < qr.expires)
            {
                return Err(CONFLICT);
            }
            let reference = token()?;
            let info = json!({"account":session.account(),"reference":reference});
            s.qr = None;
            s.pending = Some((reference, session, Instant::now() + Duration::from_secs(120)));
            Ok(info)
        })
        .await
    }
}

pub struct Sessions {
    root: PathBuf,
    launch: Mutex<Option<Launch>>,
    browsers: Mutex<HashMap<String, Browser>>,
}

fn local(address: SocketAddr, peer: IpAddr, headers: &HeaderMap) -> bool {
    address.ip().is_loopback()
        && peer.to_canonical().is_loopback()
        && header(headers, "host") == address.to_string()
        && header(headers, "origin") == format!("http://{address}")
        && !["forwarded", "x-forwarded-for", "x-forwarded-host", "x-forwarded-proto"]
            .iter()
            .any(|key| headers.contains_key(*key))
}

impl Sessions {
    pub fn from_environment() -> std::result::Result<Self, Box<dyn std::error::Error>> {
        #[cfg(windows)]
        if let Some(root) = env::var_os(storage::COMPONENT_PORTABLE_ROOT).map(PathBuf::from) {
            storage::set_roots(root.clone(), root.join("cache"))?;
        }
        let accounts = match env::var_os("GILIGILI_WEB_DATA_DIR").filter(|path| !path.is_empty()) {
            Some(path) => PathBuf::from(path).join("accounts"),
            None => storage::web_accounts_dir()?,
        };
        Ok(Self::new(accounts))
    }

    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            launch: Mutex::default(),
            browsers: Mutex::default(),
        }
    }

    pub fn start(
        &self,
        options: &Options,
        address: SocketAddr,
        url: &mut Url,
    ) -> std::result::Result<(), String> {
        if !address.ip().is_loopback()
            || options.lan
            || options.no_open
            || options.allow_public
            || options.trust_proxy
            || options.allowed_origin.is_some()
            || options.dist.is_some()
            || options.demo_media.is_some()
        {
            return Ok(());
        }
        let ticket = token().map_err(|_| "无法生成启动授权")?;
        url.set_fragment(Some(&format!("gili-launch={ticket}")));
        *self.launch.lock().map_err(|_| "启动授权失败")? = Some(Launch {
            ticket,
            address,
            expires: Instant::now() + Duration::from_secs(120),
            database: AccountStore::local_path()?,
        });
        Ok(())
    }

    pub fn get(&self, peer: IpAddr, headers: &HeaderMap) -> Result<Pool> {
        self.get_by_token(header(headers, "x-gili-session"), peer, headers)
    }

    pub fn get_by_token(&self, session: &str, peer: IpAddr, headers: &HeaderMap) -> Result<Pool> {
        let mut browsers = self.browsers.lock().map_err(|_| FAILED)?;
        browsers.retain(|_, b| b.last_use.elapsed() < IDLE);
        let b = browsers.get_mut(session).ok_or(UNAUTHORIZED)?;
        if b.address.is_some_and(|addr| !local(addr, peer, headers)) {
            return Err(StatusCode::FORBIDDEN);
        }
        b.last_use = Instant::now();
        Ok(b.pool.clone())
    }

    fn independent_path(&self, key: &str) -> PathBuf {
        let hash = digest::digest(&digest::SHA256, key.as_bytes());
        self.root.join(URL_SAFE_NO_PAD.encode(hash)).with_extension("sqlite3")
    }

    async fn independent(&self, previous: &str) -> Result<(String, Database)> {
        if previous.len() == 43 && URL_SAFE_NO_PAD.decode(previous).is_ok() {
            let path = self.independent_path(previous);
            if tokio::fs::try_exists(&path).await.map_err(|_| FAILED)? {
                return Ok((previous.to_owned(), Database::Independent(path)));
            }
        }
        let key = token()?;
        let path = self.independent_path(&key);
        Ok((key, Database::Guest(path)))
    }

    async fn create(&self, ticket: String, peer: IpAddr, headers: &HeaderMap) -> Result<(String, Pool)> {
        let launch = if ticket.is_empty() {
            None
        } else {
            let mut slot = self.launch.lock().map_err(|_| FAILED)?;
            let grant = slot.as_ref().ok_or(UNAUTHORIZED)?;
            if grant.ticket != ticket
                || Instant::now() >= grant.expires
                || !local(grant.address, peer, headers)
            {
                return Err(UNAUTHORIZED);
            }
            slot.take()
        };
        let address = launch.as_ref().map(|l| l.address);
        let (key, database) = if let Some(launch) = launch {
            (token()?, Database::Desktop(launch.database))
        } else {
            self.independent(header(headers, "x-gili-session")).await?
        };
        let pool = Pool::new(database).await?;
        let mut browsers = self.browsers.lock().map_err(|_| FAILED)?;
        browsers.retain(|_, b| b.last_use.elapsed() < IDLE);
        if let Some(existing) = browsers.get(&key) {
            return Ok((key, existing.pool.clone()));
        }
        if browsers.len() >= 128 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        browsers.insert(
            key.clone(),
            Browser {
                address,
                last_use: Instant::now(),
                pool: pool.clone(),
            },
        );
        Ok((key, pool))
    }
}

#[derive(Deserialize)]
pub struct Start {
    #[serde(default)]
    ticket: String,
}

pub async fn open(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<Start>,
) -> Result<Json<Value>> {
    let sessions = &app.sessions;
    let (key, pool) = if request.ticket.is_empty()
        && let Ok(pool) = sessions.get(peer.ip(), &headers)
    {
        (header(&headers, "x-gili-session").to_owned(), pool)
    } else {
        sessions.create(request.ticket, peer.ip(), &headers).await?
    };
    let directory = pool.run(Directory::snapshot).await?;
    Ok(Json(json!({"session":key,"directory":directory})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::accounts::{Account, LoginMethod, Cookies};
    use axum::http::HeaderValue;
    use std::num::NonZeroU64;

    fn fixture(id: u64, marker: &str) -> Session {
        Session::new(
            Account {
                mid: NonZeroU64::new(id).unwrap(),
                name: format!("Account {id}"),
                method: LoginMethod::Cookie,
            },
            Cookies::parse(&format!("SESSDATA={marker}; bili_jct=test-csrf")).unwrap(),
            Some("private-key".into()),
        )
    }

    #[cfg(windows)]
    #[test]
    fn portable_browser_uses_the_same_account_store_as_the_desktop() {
        let Some(root) = env::var_os("GILI_TEST_WEB_ROOT") else {
            let dir = tempfile::tempdir().unwrap();
            let status = Command::new(env::current_exe().unwrap())
                .env("GILI_TEST_WEB_ROOT", dir.path())
                .env_remove("GILIGILI_WEB_DATA_DIR")
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(storage::COMPONENT_PORTABLE_ROOT, dir.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        };
        let root = PathBuf::from(root);
        let sessions = Sessions::from_environment().unwrap();
        let options = Options::parse_from(["web"]);
        let addr = "127.0.0.1:8787".parse().unwrap();
        let mut url = Url::parse("http://127.0.0.1:8787/").unwrap();
        sessions.start(&options, addr, &mut url).unwrap();
        let launch = sessions.launch.lock().unwrap();
        assert_eq!(launch.as_ref().unwrap().database, root.join("data/accounts.sqlite3"));
        assert_eq!(sessions.root, root.join("data/web/accounts"));
    }

    #[tokio::test]
    async fn one_launch_authorizes_one_browser_and_synchronizes_with_the_desktop() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join(AccountStore::FILENAME);
        let desktop = AccountStore::open(&database).unwrap();
        let first = fixture(1, "one-secret");
        let second = fixture(2, "two-secret");
        desktop.login(LoginRequest::Add, &first).unwrap();
        desktop.login(LoginRequest::Add, &second).unwrap();
        let sessions = Sessions::new(root.path().join("web"));
        let addr: SocketAddr = "127.0.0.1:8787".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("127.0.0.1:8787"));
        headers.insert("origin", HeaderValue::from_static("http://127.0.0.1:8787"));
        *sessions.launch.lock().unwrap() = Some(Launch {
            ticket: "local".into(),
            address: addr,
            expires: Instant::now() + Duration::from_secs(60),
            database,
        });
        assert!(
            sessions
                .create("local".into(), "192.168.0.2".parse().unwrap(), &headers)
                .await
                .is_err()
        );
        let (key, pool) = sessions.create("local".into(), addr.ip(), &headers).await.unwrap();
        assert!(sessions.create("local".into(), addr.ip(), &headers).await.is_err());
        headers.insert("x-gili-session", key.parse().unwrap());
        assert!(sessions.get(addr.ip(), &headers).is_ok());
        assert!(sessions.get("192.168.0.2".parse().unwrap(), &headers).is_err());
        let directory = pool.run(Directory::snapshot).await.unwrap();
        assert_eq!(directory["purposes"]["main"], 1);
        assert_eq!(directory["accounts"].as_array().unwrap().len(), 2);
        for secret in ["one-secret", "two-secret", "private-key", "test-csrf"] {
            assert!(!directory.to_string().contains(secret));
        }
        let reference = directory["accounts"][1]["reference"].as_str().unwrap().to_owned();
        let (_, independent) = sessions.create(String::new(), addr.ip(), &headers).await.unwrap();
        assert!(independent.credentials(reference.clone()).await.is_err());
        assert_eq!(independent.run(Directory::snapshot).await.unwrap()["accounts"], json!([]));
        let selection = json!({"purpose":"main","identity":Identity::Saved(second.account().mid)});
        pool.change("/select".into(), String::new(), selection.to_string())
            .await
            .unwrap();
        assert_eq!(
            desktop.selected(Purpose::Playback).unwrap(),
            Identity::Saved(second.account().mid)
        );
        let revision = pool.run(|s| Ok(s.revision.to_string())).await.unwrap();
        let poll = || pool.change("/snapshot".into(), String::new(), revision.clone());
        assert!(poll().await.unwrap()["directory"].is_null());
        desktop
            .select_identity(Some(Purpose::History), Identity::Guest)
            .unwrap();
        let change = poll().await.unwrap();
        assert!(change["directory"]["revision"].as_u64().is_some());
        assert!(change["directory"]["purposes"]["history"].is_null());
        desktop
            .login(LoginRequest::Refresh(second.account().mid), &fixture(2, "renewed"))
            .unwrap();
        assert!(pool.credentials(reference.clone()).await.is_err());
        let old = pool.change("/forget".into(), reference, String::new()).await.unwrap();
        assert_eq!(old["result"], false);
        let current = old["directory"]["accounts"][1]["reference"]
            .as_str()
            .unwrap()
            .to_owned();
        let reply = pool
            .change("/forget".into(), current.clone(), String::new())
            .await
            .unwrap();
        assert_eq!(reply["result"], true);
        assert!(pool.credentials(current).await.is_err());
        assert!(desktop.session(second.account().mid).unwrap().is_none());
        assert_eq!(desktop.selected(Purpose::Main).unwrap(), Identity::Guest);
        let remaining = reply["directory"]["accounts"][0]["reference"]
            .as_str()
            .unwrap()
            .to_owned();
        desktop.forget(first.account().mid).unwrap();
        assert!(pool.credentials(remaining).await.is_err());
    }

    #[tokio::test]
    async fn independent_login_survives_restart_and_forgetting_survives_another() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("web");
        let restart = || Sessions::new(dir.clone());
        let ip = IpAddr::from([192, 168, 0, 2]);
        let mut headers = HeaderMap::new();
        let server = restart();
        let (key, pool) = server.create(String::new(), ip, &headers).await.unwrap();
        assert!(!dir.exists());
        pool.challenge("scan".into()).await.unwrap();
        let grant = pool.confirm("scan".into(), fixture(42, "secret")).await.unwrap();
        assert!(!dir.exists());
        let login = pool
            .change(
                "/login".into(),
                grant["reference"].as_str().unwrap().into(),
                serde_json::to_string(&LoginRequest::Add).unwrap(),
            )
            .await
            .unwrap();
        let old = login["directory"]["accounts"][0]["reference"]
            .as_str()
            .unwrap()
            .to_owned();
        pool.change(
            "/select".into(),
            String::new(),
            json!({"purpose":"history","identity":Identity::Guest}).to_string(),
        )
        .await
        .unwrap();
        drop(pool);
        drop(server);

        let server = restart();
        let (_, other) = server.create(String::new(), ip, &headers).await.unwrap();
        assert_eq!(other.run(Directory::snapshot).await.unwrap()["accounts"], json!([]));
        headers.insert("x-gili-session", key.parse().unwrap());
        let (restored, pool) = server.create(String::new(), ip, &headers).await.unwrap();
        assert!(key == restored);
        let directory = pool.run(Directory::snapshot).await.unwrap();
        assert_eq!(directory["shared"], false);
        assert_eq!(directory["purposes"]["main"], 42);
        assert!(directory["purposes"]["history"].is_null());
        assert!(!directory.to_string().contains("secret"));
        assert!(pool.credentials(old).await.is_err());
        let reference = directory["accounts"][0]["reference"].as_str().unwrap().to_owned();
        assert!(
            pool.credentials(reference.clone())
                .await
                .unwrap()
                .0
                .contains("SESSDATA=secret")
        );
        assert!(other.credentials(reference.clone()).await.is_err());
        let result = pool.change("/forget".into(), reference, String::new()).await.unwrap();
        assert_eq!(result["result"], true);
        assert!(!server.independent_path(&key).exists());
        drop(pool);
        drop(server);

        let (_, pool) = restart().create(String::new(), ip, &headers).await.unwrap();
        assert_eq!(pool.run(Directory::snapshot).await.unwrap()["accounts"], json!([]));
    }

    #[test]
    fn nonlocal_and_custom_servers_do_not_offer_desktop_access() {
        for args in [
            &["--lan"][..],
            &["--no-open"],
            &["--trust-proxy"],
            &["--dist", "/app/dist"],
            &["--allow-public"],
        ] {
            let options = Options::parse_from(["web"].into_iter().chain(args.iter().copied()));
            let mut url = Url::parse("http://127.0.0.1:8787/").unwrap();
            Sessions::new(PathBuf::new())
                .start(&options, "127.0.0.1:8787".parse().unwrap(), &mut url)
                .unwrap();
            assert!(url.fragment().is_none());
        }
    }
}
