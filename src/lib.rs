// Only the board's ESP-IDF glue (board.rs) calls C.
#![cfg_attr(not(target_os = "espidf"), forbid(unsafe_code))]
#![cfg_attr(target_os = "espidf", deny(unsafe_code))]
pub mod auth;
/// The Angular manager, gzip-compressed (`make bundle-web`).
#[cfg(feature = "bundled-web")]
pub mod bundle {
    use miniframework::web::Asset;
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
    pub fn assets() -> &'static [Asset] {
        ASSETS
    }
}
#[cfg(target_os = "espidf")]
#[allow(unsafe_code)]
pub mod board;
pub mod manager;
pub mod origins;
pub mod protocol;
pub mod publishing;
pub mod router;
mod shoji;
pub const SHOJI_LINKS: &[(&str, &str)] = &[
    ("shoji", "/manage/shoji"),
    ("shoji-files", "/manage/shoji/v1"),
];
pub(crate) const SHOJI_LOGIN: &str = "/api/v1/shoji/login";
pub mod store;
#[cfg(not(target_os = "espidf"))]
pub mod transport;
pub mod zip;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use miniframework::fetch::Fetch;
#[cfg(not(target_os = "espidf"))]
use miniframework::{Config, Site};
use miniframework::{Cors, Reply, Request, Service};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use store::Store;
use url::Url;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error {
    pub status: u16,
    pub message: String,
}
impl Error {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        eprintln!("storage/network error: {e}");
        Self::new(500, "internal storage or network error")
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.status, self.message)
    }
}
impl std::error::Error for Error {}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_secs()
}
pub fn random() -> io::Result<String> {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
pub fn digest(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

/// Sizes that depend on the machine. The desktop profile is the reference;
/// board profiles shrink what must fit in RAM, NVS and flash.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Largest single document (uploads stream to flash, so not a RAM bound).
    pub max_document: usize,
    /// Documents per account (the in-memory index holds every one).
    pub max_documents_per_account: usize,
    /// Documents across the household (NVS capacity on a board).
    pub max_documents_total: usize,
    /// Quota of a newly created account, in bytes.
    pub default_quota: u64,
    pub max_accounts: usize,
    /// Previous versions kept per account, and for how long.
    pub history_count: usize,
    pub history_seconds: u64,
    /// PBKDF2-SHA256 cost for new passwords (existing ones keep theirs).
    pub password_iterations: u32,
}
impl Limits {
    pub const fn desktop() -> Self {
        Self {
            max_document: 1024 * 1024,
            max_documents_per_account: 4096,
            max_documents_total: usize::MAX,
            default_quota: 16 * 1024 * 1024,
            max_accounts: 64,
            history_count: 20,
            history_seconds: 30 * 86400,
            password_iterations: auth::ITERATIONS,
        }
    }
    /// ESP32-S3 N16R8 (8 MiB PSRAM, ~9 MiB FAT, 1 MiB NVS records).
    pub const fn esp32s3_n16r8() -> Self {
        Self {
            max_document: 2 * 1024 * 1024,
            max_documents_per_account: 1024,
            max_documents_total: 3000,
            default_quota: 2 * 1024 * 1024,
            max_accounts: 8,
            history_count: 5,
            history_seconds: 7 * 86400,
            // Software SHA-256 at 240 MHz; sign-in time to be measured (make board-check).
            password_iterations: 60_000,
        }
    }
    /// A board without PSRAM (ESP32-C3/C6 class): a few people's settings.
    pub const fn small_board() -> Self {
        Self {
            max_document: 256 * 1024,
            max_documents_per_account: 128,
            max_documents_total: 400,
            default_quota: 256 * 1024,
            max_accounts: 4,
            history_count: 2,
            history_seconds: 86400,
            password_iterations: 30_000,
        }
    }
    pub fn store_options(&self) -> store::StoreOptions {
        store::StoreOptions {
            history_count: self.history_count,
            history_seconds: self.history_seconds,
        }
    }
}

pub struct Settings {
    pub storage_origin: Url,
    pub notes_origin: Url,
    pub author_origin: Url,
    pub legacy_origin: Option<Url>,
    pub publish_origin: Option<Url>,
    pub origin: Url,
    pub limits: Limits,
    /// Plain-HTTP app origins that may connect besides loopback, such as
    /// `http://*.local` for household boards that cannot do TLS. Exact
    /// origins, or `http://*.suffix` for any single-label host under it.
    pub lan_app_origins: Vec<String>,
    pub mastodon: Option<auth::Mastodon>,
}
impl Settings {
    pub fn local(origin: &str) -> Result<Self> {
        let origin = Url::parse(origin).map_err(|_| Error::new(400, "invalid origin"))?;
        let loopback = origins::loopback(&origin);
        if !(origin.scheme() == "https" || origin.scheme() == "http" && loopback)
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || !origin.username().is_empty()
            || origin.password().is_some()
        {
            return Err(Error::new(
                400,
                "origin must be HTTPS, or HTTP loopback, without a path",
            ));
        }
        Ok(Self {
            storage_origin: origin.clone(),
            notes_origin: origin.clone(),
            author_origin: origin.clone(),
            legacy_origin: None,
            publish_origin: None,
            origin,
            limits: Limits::desktop(),
            lan_app_origins: Vec::new(),
            mastodon: None,
        })
    }
    pub fn base(&self) -> String {
        self.origin.origin().ascii_serialization()
    }
}

/// Whether `url` is a plain-HTTP app origin matched by one of `patterns`:
/// exact origins, or `http://*.suffix` for any single-label host under it.
pub fn lan_app_allowed(patterns: &[String], url: &Url) -> bool {
    if url.scheme() != "http" {
        return false;
    }
    let origin = url.origin().ascii_serialization();
    let host = url.host_str().unwrap_or("");
    patterns
        .iter()
        .any(|pattern| match pattern.strip_prefix("http://*.") {
            Some(suffix) => host
                .strip_suffix(suffix)
                .and_then(|label| label.strip_suffix('.'))
                .is_some_and(|label| {
                    !label.is_empty()
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }),
            None => pattern.trim_end_matches('/') == origin,
        })
}

/// Checks one allowed-origin pattern; returns it normalized.
pub fn lan_pattern(raw: &str) -> Result<String> {
    let raw = raw.trim().to_ascii_lowercase();
    let bad = || {
        Error::new(
            400,
            format!("{raw:?} is not http://*.name or an http:// origin"),
        )
    };
    if let Some(suffix) = raw.strip_prefix("http://*.") {
        let ok = !suffix.is_empty()
            && suffix.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
        return ok.then_some(raw.clone()).ok_or_else(bad);
    }
    let url = Url::parse(&raw).map_err(|_| bad())?;
    if raw.contains('*')
        || url.scheme() != "http"
        || url.host_str().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(bad());
    }
    Ok(url.origin().ascii_serialization())
}

/// (total, free) bytes where documents are stored, if known.
pub type DiskSpace = Box<dyn Fn() -> Option<(u64, u64)> + Send + Sync>;

pub struct App {
    pub store: Store,
    pub settings: Settings,
    pub fetch: Arc<dyn Fetch>,
    /// Free space of the document volume (desktop: the data directory's
    /// file system; the board sets its FAT partition's).
    pub disk_space: DiskSpace,
    pub(crate) codes: Mutex<HashMap<String, auth::Code>>,
    pub(crate) flights: Mutex<HashMap<String, auth::Flight>>,
    pub(crate) attempts: Mutex<HashMap<String, (u64, u32)>>,
    /// When each grant last reached storage. RAM only: a flash write per
    /// request would wear the board; "since the server started" is enough.
    pub(crate) last_used: Mutex<HashMap<String, u64>>,
    /// Failed sign-ins per username: (window start, count). Logged at the
    /// 1st, 10th, 100th... failure in a window, so a guessing attack cannot
    /// wear the flash with log writes.
    pub(crate) failures: Mutex<HashMap<String, (u64, u32)>>,
    /// Recent storage requests per grant, for app developers. RAM only.
    pub(crate) requests: Mutex<HashMap<String, std::collections::VecDeque<RequestEntry>>>,
}

/// One storage request, as an app made it.
#[derive(Clone, serde::Serialize)]
pub struct RequestEntry {
    pub at: u64,
    pub method: String,
    pub path: String,
    pub status: u16,
}
const REQUESTS_PER_GRANT: usize = 25;
const GRANTS_TRACKED: usize = 64;
impl App {
    pub fn new(store: Store, settings: Settings, fetch: Arc<dyn Fetch>) -> Self {
        #[cfg(not(target_os = "espidf"))]
        let disk_space: DiskSpace = {
            let root = store.root().to_owned();
            Box::new(move || {
                Some((
                    fs2::total_space(&root).ok()?,
                    fs2::available_space(&root).ok()?,
                ))
            })
        };
        #[cfg(target_os = "espidf")]
        let disk_space: DiskSpace = Box::new(|| None);
        Self {
            disk_space,
            store,
            settings,
            fetch,
            codes: Mutex::default(),
            flights: Mutex::default(),
            attempts: Mutex::default(),
            last_used: Mutex::default(),
            failures: Mutex::default(),
            requests: Mutex::default(),
        }
    }
    /// Allowed household HTTP app origins: the administrator's setting, or
    /// the machine default.
    pub fn lan_app_origins(&self) -> Vec<String> {
        self.store
            .read(|s| s.settings.lan_app_origins.clone())
            .unwrap_or_else(|| self.settings.lan_app_origins.clone())
    }
    pub fn default_quota(&self) -> u64 {
        self.store
            .read(|s| s.settings.default_quota)
            .unwrap_or(self.settings.limits.default_quota)
    }
    pub fn household_name(&self) -> String {
        self.store
            .read(|s| s.settings.name.clone())
            .unwrap_or_else(|| "Household".into())
    }

    /// Storage use against every limit, for the manager and health checks.
    pub fn capacity(&self) -> serde_json::Value {
        let limits = self.settings.limits;
        let (accounts, documents, live, history, quotas, per_account) = self.store.read(|s| {
            let per: Vec<_> = s
                .users
                .iter()
                .map(|(name, user)| {
                    let docs = s.documents.get(name);
                    serde_json::json!({
                        "username": name,
                        "admin": user.admin,
                        "quota": user.quota,
                        "used": docs.map_or(0, |d| d.values().map(|d| d.length).sum::<u64>()),
                        "documents": docs.map_or(0, |d| d.len()),
                        "history_bytes": s.history.get(name).map_or(0, |h| h.iter().map(|r| r.document.length).sum::<u64>()),
                    })
                })
                .collect();
            (
                s.users.len(),
                s.document_count(),
                s.documents.values().flat_map(|d| d.values()).map(|d| d.length).sum::<u64>(),
                s.history.values().flatten().map(|r| r.document.length).sum::<u64>(),
                s.users.values().map(|u| u.quota).sum::<u64>(),
                per,
            )
        });
        let finite = |n: usize| (n != usize::MAX).then_some(n);
        serde_json::json!({
            "profile": {
                "max_document": limits.max_document,
                "max_documents_per_account": limits.max_documents_per_account,
                "max_documents_total": finite(limits.max_documents_total),
                "default_quota": limits.default_quota,
                "max_accounts": limits.max_accounts,
                "history_count": limits.history_count,
                "history_seconds": limits.history_seconds,
            },
            "accounts": accounts,
            "documents": documents,
            "live_bytes": live,
            "history_bytes": history,
            "quota_total": quotas,
            "disk": (self.disk_space)().map(|(total, free)| serde_json::json!({"total": total, "free": free})),
            "records": self.store.records_capacity().map(|(used, total)| serde_json::json!({"used": used, "total": total})),
            "per_account": per_account,
        })
    }

    /// Record a security event in its own transaction, after the action it
    /// describes succeeded. Never call from inside a store closure.
    pub fn log_event(&self, kind: &str, actor: &str, account: &str, detail: &str) {
        let logged = self.store.transaction(|s| {
            s.log(kind, actor, account, detail);
            Ok(())
        });
        if let Err(e) = logged {
            eprintln!("could not record {kind} event: {e}");
        }
    }

    /// A failed sign-in for `user` (existing or not), coalesced.
    pub fn sign_in_failed(&self, user: &str, via: &str) {
        let count = {
            let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
            if failures.len() > 256 {
                failures.retain(|_, (start, _)| now().saturating_sub(*start) < 600);
            }
            let entry = failures.entry(user.to_owned()).or_insert((now(), 0));
            if now().saturating_sub(entry.0) >= 600 {
                *entry = (now(), 0);
            }
            entry.1 += 1;
            entry.1
        };
        if count == 1 || count == 10 || count == 100 || count == 1000 {
            let known = self.store.read(|s| s.users.contains_key(user));
            let account = if known { user } else { "" };
            let detail = if known {
                format!("{count} failed in 10 min ({via})")
            } else {
                format!("{count} failed for unknown username {user:?} ({via})")
            };
            self.log_event("sign-in-failed", "", account, &detail);
        }
    }

    /// Remember one storage request for the developer view of its grant.
    pub fn record_request(&self, grant: &str, method: &str, path: &str, status: u16) {
        let mut requests = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        if !requests.contains_key(grant) && requests.len() >= GRANTS_TRACKED {
            // Forget the grant whose newest request is oldest.
            if let Some(stale) = requests
                .iter()
                .min_by_key(|(_, q)| q.back().map_or(0, |r| r.at))
                .map(|(id, _)| id.clone())
            {
                requests.remove(&stale);
            }
        }
        let log = requests.entry(grant.to_owned()).or_default();
        if log.len() >= REQUESTS_PER_GRANT {
            log.pop_front();
        }
        log.push_back(RequestEntry {
            at: now(),
            method: method.into(),
            path: path.chars().take(200).collect(),
            status,
        });
    }

    /// A salt for a new password; it records a non-default PBKDF2 cost.
    pub fn new_salt(&self) -> io::Result<String> {
        let iterations = self.settings.limits.password_iterations;
        Ok(if iterations == auth::ITERATIONS {
            random()?
        } else {
            format!("i{iterations}${}", random()?)
        })
    }
    /// Hashed for unknown accounts, at the same cost as a real sign-in.
    pub fn dummy_salt(&self) -> String {
        format!(
            "i{}$missing-user-dummy-salt",
            self.settings.limits.password_iterations
        )
    }
    #[cfg(not(target_os = "espidf"))]
    pub fn site(self) -> Site<Self> {
        let mut config = Config::new("remotestorage", self.settings.origin.authority());
        config.about.links = SHOJI_LINKS;
        config.origins.clear();
        config.app_paths = &["/"];
        config.body_limit = self.settings.limits.max_document;
        config.response_limit = 64 * 1024;
        config.cors_methods = "GET, HEAD, PUT, DELETE, OPTIONS, POST";
        config.cors_headers = "Authorization, Content-Type, If-Match, If-None-Match, Content-Length, Origin, X-Requested-With";
        config.expose_headers =
            "ETag, Content-Length, Content-Type, Last-Modified, WWW-Authenticate, Retry-After";
        Site::new(config, self, miniframework::desktop::DesktopPlatform)
    }
    fn route(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        if req.path.starts_with("/manage/") || req.path == SHOJI_LOGIN {
            return self.manager(req, reply);
        }
        if req.method == "GET"
            && (req.path == "/" || req.path == "/manager" || req.path.starts_with("/ui/"))
        {
            return self.manager_asset(req, reply);
        }
        if req.path.starts_with("/storage/") {
            return self.storage(req, reply);
        }
        if req.path == "/.well-known/webfinger" {
            return self.webfinger(req, reply);
        }
        if self.auth_route(req, reply)? {
            return Ok(());
        }
        match (req.method, req.path) {
            ("GET", "/health") => json(
                reply,
                200,
                &serde_json::json!({"status":"ok", "protocol":protocol::VERSION}),
            ),
            ("OPTIONS", _) => reply.empty(),
            _ => return Err(Error::new(404, "not found")),
        }
        Ok(())
    }
}
impl Service for App {
    fn handle(&self, req: &Request<'_>, reply: &mut Reply<'_>) {
        reply.header("X-Content-Type-Options", "nosniff");
        reply.header("Referrer-Policy", "same-origin");
        if let Err(e) = self.route(req, reply) {
            if e.status == 401 {
                reply.header(
                    "WWW-Authenticate",
                    "Bearer realm=\"remoteStorage\", error=\"invalid_token\"",
                );
            }
            if e.status == 429 {
                reply.header("Retry-After", "60");
            }
            json(reply, e.status, &serde_json::json!({"error":e.message}));
        }
        if !reply
            .headers()
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("Content-Security-Policy"))
        {
            // The manager's API explorer calls the storage origin like an app.
            let storage = self.settings.storage_origin.origin().ascii_serialization();
            reply.header("Content-Security-Policy", format!("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self' {storage}; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"));
        }
    }
    fn cors(&self, path: &str) -> Cors {
        if path.starts_with("/storage/")
            || path == "/.well-known/webfinger"
            || path == "/oauth/token"
        {
            Cors::Public
        } else {
            Cors::None
        }
    }
}

pub fn json(reply: &mut Reply<'_>, status: u16, value: &impl serde::Serialize) {
    reply.owned(
        status,
        "application/json",
        serde_json::to_vec(value).expect("JSON serialization"),
    );
}
