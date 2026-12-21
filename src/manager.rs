//! Cookie-authenticated owner/administrator API, separate from app bearer grants.
use crate::auth::{cookie, password_hash};
use crate::store::{name_conflict, validate_username, Document, Grant, Session, State, User};
use crate::{digest, json, now, random, App, Error, Result};
use miniframework::{Reply, Request};
use serde_json::{json, Value};
use std::path::{Component, Path};
use subtle::ConstantTimeEq;
use url::Url;

fn app_url(raw: &str) -> Result<Url> {
    if raw.len() > 4096 {
        return Err(Error::new(400, "App URL is too long."));
    }
    let url = Url::parse(raw).map_err(|_| Error::new(400, "Enter a complete app URL."))?;
    let local = crate::origins::loopback(&url);
    if !(url.scheme() == "https" || url.scheme() == "http" && local)
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::new(
            400,
            "Use HTTPS, or HTTP on localhost, without credentials in the URL.",
        ));
    }
    if url.fragment().is_some() {
        return Err(Error::new(400,"Use the app's starting URL without a #fragment; launching adds the storage account hint."));
    }
    if url.query_pairs().any(|(key, _)| {
        matches!(
            key.to_ascii_lowercase().as_str(),
            "access_token"
                | "refresh_token"
                | "id_token"
                | "code"
                | "password"
                | "token"
                | "client_secret"
                | "state"
        )
    }) {
        return Err(Error::new(
            400,
            "Save the app's starting URL without tokens or authorization parameters.",
        ));
    }
    Ok(url)
}

fn launch_url(raw: &str, account: &str) -> Result<String> {
    let mut url = app_url(raw)?;
    let fragment = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("remotestorage", account)
        .finish();
    url.set_fragment(Some(&fragment));
    Ok(url.into())
}

fn data(req: &Request<'_>) -> Result<Value> {
    if req.body.len() > 16384 {
        return Err(Error::new(413, "form too large"));
    }
    if req.header("Content-Type").split(';').next() != Some("application/json") {
        return Err(Error::new(415, "JSON required"));
    }
    serde_json::from_slice(req.body).map_err(|_| Error::new(400, "invalid JSON"))
}
/// Settings sent by the manager: each field is a value, or null for "use
/// the machine default".
fn settings_from(p: &Value) -> Result<crate::store::HouseholdSettings> {
    let name = match &p["name"] {
        Value::Null => None,
        Value::String(raw) => {
            let name = raw.trim();
            if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
                return Err(Error::new(400, "household name must be 1-40 characters"));
            }
            Some(name.to_owned())
        }
        _ => return Err(Error::new(400, "name must be text or null")),
    };
    let default_quota = match &p["default_quota"] {
        Value::Null => None,
        v => Some(
            v.as_u64()
                .filter(|q| *q <= 1 << 40)
                .ok_or_else(|| Error::new(400, "default quota must be 0-1 TiB in bytes"))?,
        ),
    };
    let lan_app_origins = match &p["lan_app_origins"] {
        Value::Null => None,
        Value::Array(list) => {
            if list.len() > 16 {
                return Err(Error::new(400, "at most 16 allowed app origins"));
            }
            let mut out = Vec::new();
            for item in list {
                let pattern = crate::lan_pattern(
                    item.as_str()
                        .ok_or_else(|| Error::new(400, "origins must be text"))?,
                )?;
                if !out.contains(&pattern) {
                    out.push(pattern);
                }
            }
            Some(out)
        }
        _ => return Err(Error::new(400, "lan_app_origins must be a list or null")),
    };
    Ok(crate::store::HouseholdSettings {
        name,
        default_quota,
        lan_app_origins,
    })
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .ok_or_else(|| Error::new(400, format!("{key} required")))
}
fn password(value: &str) -> Result<()> {
    if value.chars().count() < 4 || value.len() > 1024 {
        return Err(Error::new(
            400,
            "Password must have at least 4 characters. No complexity rules.",
        ));
    }
    Ok(())
}
fn access(s: &State, session: &Session, target: &str, admin_only: bool) -> Result<()> {
    if !s
        .sessions
        .values()
        .any(|v| v.user == session.user && v.csrf == session.csrf && v.expires > now())
    {
        return Err(Error::new(401, "session expired"));
    }
    let actor = s
        .users
        .get(&session.user)
        .ok_or_else(|| Error::new(401, "account no longer exists"))?;
    if (admin_only || target != session.user) && !actor.admin {
        return Err(Error::new(403, "administrator permission required"));
    }
    if !s.users.contains_key(target) {
        return Err(Error::new(404, "account not found"));
    }
    Ok(())
}
fn keep_admin(s: &State, target: &str) -> Result<()> {
    if s.users.get(target).is_some_and(|u| u.admin)
        && s.users.values().filter(|u| u.admin).count() == 1
    {
        return Err(Error::new(
            409,
            "Create another administrator before removing the last administrator.",
        ));
    }
    Ok(())
}

impl App {
    // One of two cfg branches returns early; clippy sees only one at a time.
    #[cfg_attr(feature = "bundled-web", allow(clippy::needless_return))]
    pub(crate) fn manager_asset(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        let name = if req.path.starts_with("/ui/") {
            &req.path[4..]
        } else {
            "index.html"
        };
        if name.is_empty()
            || Path::new(name)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            || name.contains(['\\', '%'])
        {
            return Err(Error::new(404, "asset not found"));
        }
        #[cfg(feature = "bundled-web")]
        {
            let path = if name == "index.html" {
                "/index.html".to_string()
            } else {
                format!("/{name}")
            };
            let found = miniframework::web::route(
                crate::bundle::assets(),
                miniframework::web::Spa::Routes(&[]),
                req.method,
                &path,
                req.header("Accept-Encoding"),
                req.header("If-None-Match"),
            )
            .ok_or_else(|| Error::new(404, "asset not found"))?;
            let mut mime = "application/octet-stream";
            for (key, value) in &found.headers {
                if key.eq_ignore_ascii_case("Content-Type") {
                    mime = value;
                } else if !key.eq_ignore_ascii_case("X-Content-Type-Options") {
                    reply.header(*key, *value);
                }
            }
            reply.stream(
                found.status,
                mime,
                found.bytes.len() as u64,
                Box::new(std::io::Cursor::new(found.bytes)),
            );
            return Ok(());
        }
        #[cfg(not(feature = "bundled-web"))]
        {
            let root = std::env::var("RS_WEB_DIR").unwrap_or_else(|_| {
                format!("{}/web/dist/manager/browser", env!("CARGO_MANIFEST_DIR"))
            });
            let file = std::fs::File::open(Path::new(&root).join(name))
                .map_err(|_| Error::new(503, "Manager assets unavailable; run make web"))?;
            let mime = match Path::new(name).extension().and_then(|v| v.to_str()) {
                Some("js") => "text/javascript",
                Some("css") => "text/css",
                Some("html") => "text/html; charset=utf-8",
                Some("svg") => "image/svg+xml",
                _ => "application/octet-stream",
            };
            reply.stream(200, mime, file.metadata()?.len(), Box::new(file));
            Ok(())
        }
    }

    pub(crate) fn manager(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        if req.method == "GET" && req.path == "/manage/shoji" {
            let mut screen = shoji_ui::Screen::new(
                "Household documents",
                &[("Documents", "?page=home"), ("Storage", "?page=storage")],
            );
            if let Ok(session) = self.session(req) {
                let name = &session.user;
                let (quota, docs) = self.store.read(|s| {
                    access(s, &session, name, false)?;
                    Ok::<_, Error>((s.users[name].quota, s.documents.get(name).cloned()))
                })?;
                screen.account = name.to_string();
                let count = docs.as_ref().map_or(0, |d| d.len());
                if req.param("page").as_deref() == Some("storage") {
                    let used: u64 = docs.iter().flat_map(|d| d.values()).map(|d| d.length).sum();
                    screen.text("Documents", count);
                    screen.text("Bytes used", used);
                    screen.text("Quota in bytes", quota);
                    screen.text("Available bytes", quota.saturating_sub(used));
                } else {
                    let offset = req
                        .param("offset")
                        .as_deref()
                        .unwrap_or("0")
                        .parse::<usize>()
                        .map_err(|_| Error::new(400, "Invalid offset"))?;
                    if count == 0 {
                        screen.text("Documents", "No files yet");
                    }
                    if offset > 0 {
                        screen.go(
                            "Previous",
                            &format!("?offset={}", offset.saturating_sub(10)),
                        );
                    }
                    for (path, doc) in docs.iter().flat_map(|d| d.iter()).skip(offset).take(10) {
                        screen.text(
                            &path.chars().take(192).collect::<String>(),
                            format!("{} bytes", doc.length),
                        );
                    }
                    if offset.saturating_add(10) < count {
                        screen.go("Next", &format!("?offset={}", offset + 10));
                    }
                }
            } else {
                screen.text("Access", "Sign in to see your documents and storage quota.");
                screen.field("Username", "username", false);
                screen.field("Password", "password", true);
                screen.submit("Sign in", crate::SHOJI_LOGIN);
            }
            reply.header("Cache-Control", "private, no-store");
            reply.wire(req, &screen);
            return Ok(());
        }
        if req.method == "GET" && req.path == "/manage/status" {
            json(
                reply,
                200,
                &json!({"setup_required":self.store.read(|s|!s.setup_complete && !s.users.values().any(|u|u.admin)),"mastodon":self.settings.mastodon.is_some(),"name":self.household_name(),"shoji":shoji_model::VERSION}),
            );
            return Ok(());
        }
        if req.method == "POST"
            && matches!(
                req.path,
                "/manage/setup" | "/manage/login" | crate::SHOJI_LOGIN
            )
        {
            self.same_origin(req)?;
            let p = data(req)?;
            let name = text(&p, "username")?;
            let pass = text(&p, "password")?;
            validate_username(name)?;
            self.login_budget(name)?;
            if req.path == "/manage/setup" {
                password(pass)?;
                let salt = self.new_salt()?;
                let hash = password_hash(pass, &salt);
                // Read before the transaction: the store lock is not reentrant.
                let quota = self.default_quota();
                self.store.transaction(|s| {
                    if s.setup_complete || s.users.values().any(|u| u.admin) {
                        return Err(Error::new(409, "Administrator setup is already complete."));
                    }
                    if s.users.contains_key(name) {
                        return Err(Error::new(
                            409,
                            "Username already exists; choose a new administrator username.",
                        ));
                    }
                    s.users.insert(
                        name.into(),
                        User {
                            admin: true,
                            salt,
                            password: hash,
                            mastodon_id: None,
                            quota,
                        },
                    );
                    s.setup_complete = true;
                    Ok(())
                })?;
                self.log_event("setup", name, name, "first administrator");
            } else {
                if pass.len() > 1024 {
                    return Err(Error::new(401, "invalid username or password"));
                }
                let user = self.store.read(|s| s.users.get(name).cloned());
                let dummy = self.dummy_salt();
                let hash = password_hash(
                    pass,
                    user.as_ref().map_or(dummy.as_str(), |u| u.salt.as_str()),
                );
                if !user.is_some_and(|u| bool::from(hash.as_bytes().ct_eq(u.password.as_bytes()))) {
                    self.sign_in_failed(name, "manager");
                    return Err(Error::new(401, "invalid username or password"));
                }
                self.set_session(reply, name.into())?;
                self.log_event("sign-in", name, name, "manager");
                json(reply, 200, &json!({"ok":true}));
                return Ok(());
            }
            self.set_session(reply, name.into())?;
            json(reply, 200, &json!({"ok":true}));
            return Ok(());
        }
        if req.method == "GET" && req.path == "/manage/invite" {
            // Public: what an invite link offers, so the join page can say so.
            let token = req.param("token").unwrap_or_default();
            let invite = self
                .store
                .read(|s| s.invites.get(&digest(token.as_bytes())).cloned())
                .filter(|i| i.expires > now())
                .ok_or_else(|| {
                    Error::new(
                        404,
                        "This invite has expired, was revoked or was already used.",
                    )
                })?;
            json(
                reply,
                200,
                &json!({"household": self.household_name(), "username": invite.username, "admin": invite.admin, "expires": invite.expires}),
            );
            return Ok(());
        }
        if req.method == "POST" && req.path == "/manage/join" {
            self.same_origin(req)?;
            let p = data(req)?;
            let token = text(&p, "invite")?;
            let name = text(&p, "username")?;
            let pass = text(&p, "password")?;
            validate_username(name)?;
            password(pass)?;
            // Invite tokens are 256-bit random, but bound the guessing anyway.
            self.login_budget("invite-link")?;
            let salt = self.new_salt()?;
            let hash = password_hash(pass, &salt);
            let quota = self.default_quota();
            let id = digest(token.as_bytes());
            let invite = self.store.transaction(|s| {
                let invite = s
                    .invites
                    .get(&id)
                    .filter(|i| i.expires > now())
                    .cloned()
                    .ok_or_else(|| {
                        Error::new(
                            404,
                            "This invite has expired, was revoked or was already used.",
                        )
                    })?;
                if invite.username.as_deref().is_some_and(|u| u != name) {
                    return Err(Error::new(400, "this invite is for another username"));
                }
                if s.users.contains_key(name) {
                    return Err(Error::new(409, "that username is taken; choose another"));
                }
                if s.users.len() >= self.settings.limits.max_accounts {
                    return Err(Error::new(
                        409,
                        "the household has no room for another account",
                    ));
                }
                s.users.insert(
                    name.into(),
                    User {
                        admin: invite.admin,
                        salt,
                        password: hash,
                        mastodon_id: None,
                        quota,
                    },
                );
                s.invites.remove(&id);
                Ok(invite)
            })?;
            self.log_event(
                "invite-used",
                name,
                name,
                &format!("invited by {}", invite.created_by),
            );
            self.set_session(reply, name.into())?;
            json(reply, 201, &json!({"ok":true}));
            return Ok(());
        }
        let session = self.session(req)?;
        let target = req
            .param("user")
            .map(|s| s.into_owned())
            .unwrap_or_else(|| session.user.clone());
        if !matches!(req.method, "GET" | "HEAD") {
            self.same_origin(req)?;
            if !bool::from(
                session
                    .csrf
                    .as_bytes()
                    .ct_eq(req.header("X-CSRF-Token").as_bytes()),
            ) {
                return Err(Error::new(403, "invalid CSRF token"));
            }
        }
        self.store.read(|s| access(s, &session, &target, false))?;
        match (req.method, req.path) {
            ("GET", "/manage/shoji/v1") => {
                // Capture the immutable catalog under the lock. Group and encode outside it.
                let (quota, docs) = self.store.read(|s| {
                    access(s, &session, &target, false)?;
                    Ok::<_, Error>((s.users[&target].quota, s.documents.get(&target).cloned()))
                })?;
                let page = crate::shoji::directory(req, &target, quota, docs.as_ref())?;
                reply.header("Cache-Control", "private, no-store");
                json(reply, 200, &page);
            }
            ("GET", "/manage/developer") => {
                let quota = self.store.read(|s| -> Result<u64> {
                    access(s, &session, &target, false)?;
                    Ok(s.users[&target].quota)
                })?;
                let base = self.settings.base();
                let storage = self.settings.storage_origin.origin().ascii_serialization();
                let options = self.store.options();
                json(
                    reply,
                    200,
                    &json!({
                        "account": target,
                        "address": format!("{target}@{}", self.settings.origin.authority()),
                        "manager_origin": base,
                        "storage_origin": storage,
                        "storage_root": format!("{storage}/storage/{target}"),
                        "webfinger": format!("{base}/.well-known/webfinger"),
                        "authorize": format!("{base}/oauth/{target}"),
                        "token_endpoint": format!("{storage}/oauth/token"),
                        "protocol": crate::protocol::VERSION,
                        "lan_app_origins": self.lan_app_origins(),
                        "max_document": self.settings.limits.max_document,
                        "quota": quota,
                        "history_count": options.history_count,
                        "history_seconds": options.history_seconds,
                    }),
                );
            }
            ("POST", "/manage/tokens") => {
                if target != session.user {
                    return Err(Error::new(
                        403,
                        "developer tokens are personal: sign in as that account",
                    ));
                }
                let p = data(req)?;
                let label = text(&p, "label")?.trim().to_owned();
                if label.is_empty()
                    || label.chars().count() > 40
                    || label.chars().any(char::is_control)
                {
                    return Err(Error::new(400, "label must be 1-40 characters"));
                }
                let scopes = crate::protocol::scopes(text(&p, "scope")?)?;
                let days = p["days"]
                    .as_u64()
                    .filter(|d| (1..=30).contains(d))
                    .ok_or_else(|| Error::new(400, "days must be 1-30"))?;
                let salt = self.store.read(|s| -> Result<String> {
                    access(s, &session, &target, false)?;
                    let live = s
                        .grants
                        .values()
                        .filter(|g| g.user == target && g.developer && g.expires > now())
                        .count();
                    if live >= 10 {
                        return Err(Error::new(
                            429,
                            "at most 10 developer tokens; revoke one first",
                        ));
                    }
                    Ok(s.users[&target].salt.clone())
                })?;
                let token = self.issue(Grant {
                    credential_id: salt,
                    user: target.clone(),
                    client: format!("developer: {label}"),
                    scopes,
                    expires: now() + days * 86400,
                    created: now(),
                    developer: true,
                })?;
                json(reply, 201, &json!({"token": token}));
            }
            ("POST", "/manage/grant") => {
                // Narrow an app's access (e.g. read-only); never widen it.
                let p = data(req)?;
                let id = text(&p, "id")?;
                let wanted: Vec<String> = p["scopes"]
                    .as_array()
                    .ok_or_else(|| Error::new(400, "scopes must be a list"))?
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(String::from)
                            .ok_or_else(|| Error::new(400, "scopes must be text"))
                    })
                    .collect::<Result<_>>()?;
                let wanted = crate::protocol::scopes(&wanted.join(" "))?;
                self.store
                    .transaction(|s| {
                        access(s, &session, &target, false)?;
                        let grant = s
                            .grants
                            .get_mut(id)
                            .filter(|g| g.user == target)
                            .ok_or_else(|| Error::new(404, "grant not found"))?;
                        for scope in &wanted {
                            let (module, level) = scope.split_once(':').unwrap_or(("", ""));
                            let covered = grant.scopes.iter().any(|old| {
                                let (m, l) = old.split_once(':').unwrap_or(("", ""));
                                m == module && (l == "rw" || level == "r")
                            });
                            if !covered {
                                return Err(Error::new(
                                    403,
                                    "access can only be narrowed here; the app must ask for more",
                                ));
                            }
                        }
                        grant.scopes = wanted.clone();
                        Ok(grant.client.clone())
                    })
                    .map(|client| {
                        self.log_event(
                            "app-narrowed",
                            &session.user,
                            &target,
                            &format!("{client} ({})", wanted.join(" ")),
                        )
                    })?;
                json(reply, 200, &json!({"ok":true}));
            }
            ("DELETE", "/manage/module") => {
                let module = req
                    .param("module")
                    .ok_or_else(|| Error::new(400, "module required"))?
                    .into_owned();
                if module.is_empty()
                    || module == "public"
                    || !module
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                {
                    return Err(Error::new(400, "invalid module name"));
                }
                let (private, public) = (format!("{module}/"), format!("public/{module}/"));
                let removed = self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    let docs = s.docs_mut(&target);
                    let before = docs.len();
                    docs.retain(|path, _| {
                        !path.starts_with(&private) && !path.starts_with(&public)
                    });
                    Ok(before - docs.len())
                })?;
                self.log_event(
                    "module-deleted",
                    &session.user,
                    &target,
                    &format!("{module}/ ({removed} documents)"),
                );
                json(reply, 200, &json!({"removed": removed}));
            }
            ("GET", "/manage/export") => {
                let docs = self.store.read(|s| -> Result<Vec<(String, Document)>> {
                    access(s, &session, &target, false)?;
                    Ok(s.documents
                        .get(&target)
                        .map(|d| d.iter().map(|(p, d)| (p.clone(), d.clone())).collect())
                        .unwrap_or_default())
                })?;
                let manifest = serde_json::to_vec_pretty(&json!({
                    "account": format!("{target}@{}", self.settings.origin.authority()),
                    "exported": now(),
                    "protocol": crate::protocol::VERSION,
                    "documents": docs.iter().map(|(path, d)| json!({
                        "path": path,
                        "file": format!("documents/{path}"),
                        "content_type": d.content_type,
                        "length": d.length,
                        "modified": d.modified,
                        "etag": d.version,
                    })).collect::<Vec<_>>(),
                }))
                .expect("JSON");
                let mut entries = vec![crate::zip::Entry {
                    name: "remotestorage-export.json".into(),
                    size: manifest.len() as u64,
                    modified: now(),
                    source: crate::zip::Source::Bytes(manifest),
                }];
                for (path, doc) in docs {
                    entries.push(crate::zip::Entry {
                        name: format!("documents/{path}"),
                        size: doc.length,
                        modified: doc.modified,
                        source: crate::zip::Source::File(self.store.blob_path(&doc.blob)?),
                    });
                }
                let length = crate::zip::archive_len(&entries);
                let stream = crate::zip::ZipStream::new(entries)
                    .map_err(|e| Error::new(507, e.to_string()))?;
                reply.header(
                    "Content-Disposition",
                    format!("attachment; filename=\"{target}-storage.zip\""),
                );
                reply.header("Cache-Control", "no-store");
                reply.stream(200, "application/zip", length, Box::new(stream));
                self.log_event("export", &session.user, &target, "");
            }
            ("GET", "/manage/capacity") => {
                self.store.read(|s| access(s, &session, &target, true))?;
                json(reply, 200, &self.capacity());
            }
            ("GET", "/manage/settings") => {
                let current = self.store.read(|s| -> Result<_> {
                    access(s, &session, &target, true)?;
                    Ok(s.settings.clone())
                })?;
                json(
                    reply,
                    200,
                    &json!({
                        "name": current.name,
                        "default_quota": current.default_quota,
                        "lan_app_origins": current.lan_app_origins,
                        "defaults": {
                            "name": "Household",
                            "default_quota": self.settings.limits.default_quota,
                            "lan_app_origins": self.settings.lan_app_origins,
                        },
                    }),
                );
            }
            ("POST", "/manage/settings") => {
                let p = data(req)?;
                let next = settings_from(&p)?;
                self.store.transaction(|s| {
                    access(s, &session, &target, true)?;
                    s.settings = next;
                    Ok(())
                })?;
                self.log_event("settings-changed", &session.user, "", "");
                json(reply, 200, &json!({"ok":true}));
            }
            ("GET", "/manage/metrics") => {
                let metrics = self.store.read(|s| -> Result<Value> {
                    access(s, &session, &target, true)?;
                    Ok(json!({"accounts":s.users.len(),
                        "documents":s.documents.values().map(|d|d.len()).sum::<usize>(),
                        "live_bytes":s.documents.values().flat_map(|d|d.values()).map(|d|d.length).sum::<u64>(),
                        "revisions":s.history.values().map(|v|v.len()).sum::<usize>(),
                        "history_bytes":s.history.values().flatten().map(|r|r.document.length).sum::<u64>(),
                        "active_sessions":s.sessions.values().filter(|v|v.expires>now()).count(),
                        "active_grants":s.grants.values().filter(|v|v.expires>now()).count()}))
                })?;
                json(reply, 200, &metrics);
            }

            ("GET", "/manage/history") => {
                let revisions = self.store.read(|s| -> Result<Value> {
                    access(s, &session, &target, false)?;
                    Ok(json!({"revisions": s.history.get(&target).into_iter().flatten()
                        .filter(|r| r.archived.saturating_add(self.store.options().history_seconds) > now())
                        .map(|r| json!({"path":r.path,"version":r.document.version,"length":r.document.length,"archived":r.archived})).collect::<Vec<_>>() }))
                })?;
                json(reply, 200, &revisions);
            }
            ("POST", "/manage/restore") => {
                let p = data(req)?;
                let path = text(&p, "path")?;
                let revision = text(&p, "version")?;
                let expected = text(&p, "current_version")?;
                self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    let mut doc = s
                        .history
                        .get(&target)
                        .into_iter()
                        .flatten()
                        .find(|r| {
                            r.path == path
                                && r.document.version == revision
                                && r.archived
                                    .saturating_add(self.store.options().history_seconds)
                                    > now()
                        })
                        .map(|r| r.document.clone())
                        .ok_or_else(|| Error::new(404, "Revision expired or not found"))?;
                    let quota = s.users[&target].quota;
                    let total = s.document_count();
                    let limits = self.settings.limits;
                    let docs = s.docs_mut(&target);
                    let current = docs.get(path);
                    if current.map_or("", |d| d.version.as_str()) != expected {
                        return Err(Error::new(
                            412,
                            "Document changed; refresh before restoring",
                        ));
                    }
                    let old_length = current.map_or(0, |d| d.length);
                    if name_conflict(docs, path) {
                        return Err(Error::new(409, "Document/folder name conflict"));
                    }
                    if (current.is_none()
                        && (docs.len() >= limits.max_documents_per_account
                            || total >= limits.max_documents_total))
                        || docs.values().map(|d| d.length).sum::<u64>() - old_length + doc.length
                            > quota
                    {
                        return Err(Error::new(507, "Account quota or document limit exceeded"));
                    }
                    doc.version = random()?;
                    doc.modified = now();
                    docs.insert(path.into(), doc);
                    Ok(())
                })?;
                self.log_event("restored", &session.user, &target, path);
                json(reply, 200, &json!({"ok":true}));
            }
            ("DELETE", "/manage/history") => {
                // All of an account's history, or (with `path`) one document's.
                let only = req.param("path").map(|p| p.into_owned());
                self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    match &only {
                        Some(path) => {
                            if let Some(revisions) = s.history.get_mut(&target) {
                                revisions.retain(|r| &r.path != path);
                            }
                        }
                        None => {
                            s.history.remove(&target);
                        }
                    }
                    Ok(())
                })?;
                self.log_event(
                    "history-discarded",
                    &session.user,
                    &target,
                    only.as_deref().unwrap_or("all"),
                );
                json(reply, 200, &json!({"ok":true}));
            }
            ("DELETE", "/manage/trash") => {
                // Forget every retained version of documents that no longer exist.
                let removed = self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    let live: std::collections::HashSet<String> = s
                        .documents
                        .get(&target)
                        .map(|d| d.keys().cloned().collect())
                        .unwrap_or_default();
                    let revisions = s.history.entry(target.clone()).or_default();
                    let before = revisions.len();
                    revisions.retain(|r| live.contains(&r.path));
                    Ok(before - revisions.len())
                })?;
                self.log_event("history-discarded", &session.user, &target, "trash emptied");
                json(reply, 200, &json!({"removed": removed}));
            }
            ("GET", "/manage/activity") => {
                let all = req.param("all").is_some();
                let mut events = self.store.read(|s| -> Result<Vec<crate::store::Event>> {
                    access(s, &session, &target, all)?;
                    Ok(s.events
                        .values()
                        .filter(|e| all || e.account == target || e.actor == target)
                        .cloned()
                        .collect())
                })?;
                events.sort_by_key(|e| std::cmp::Reverse(e.seq));
                json(
                    reply,
                    200,
                    &json!({"events": events, "capacity": crate::store::EVENT_SLOTS}),
                );
            }
            ("GET", "/manage/requests") => {
                let id = req
                    .param("id")
                    .ok_or_else(|| Error::new(400, "id required"))?
                    .into_owned();
                self.store.read(|s| -> Result<()> {
                    access(s, &session, &target, false)?;
                    if !s.grants.get(&id).is_some_and(|g| g.user == target) {
                        return Err(Error::new(404, "grant not found"));
                    }
                    Ok(())
                })?;
                let mut log: Vec<crate::RequestEntry> = self
                    .requests
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id)
                    .map(|q| q.iter().cloned().collect())
                    .unwrap_or_default();
                log.reverse();
                json(reply, 200, &json!({"requests": log}));
            }
            ("GET", "/manage/invites") => {
                let invites = self.store.read(|s| -> Result<Vec<Value>> {
                    access(s, &session, &target, true)?;
                    Ok(s.invites
                        .iter()
                        .filter(|(_, i)| i.expires > now())
                        .map(|(id, i)| json!({"id": id, "username": i.username, "admin": i.admin, "expires": i.expires, "created_by": i.created_by}))
                        .collect())
                })?;
                json(reply, 200, &json!({"invites": invites}));
            }
            ("POST", "/manage/invites") => {
                let p = data(req)?;
                let username = match &p["username"] {
                    Value::Null => None,
                    v => {
                        let name = v
                            .as_str()
                            .ok_or_else(|| Error::new(400, "username must be text"))?;
                        validate_username(name)?;
                        Some(name.to_owned())
                    }
                };
                let days = p["days"]
                    .as_u64()
                    .filter(|d| (1..=30).contains(d))
                    .ok_or_else(|| Error::new(400, "days must be 1-30"))?;
                let token = random()?;
                self.store.transaction(|s| {
                    access(s, &session, &target, true)?;
                    if s.invites.values().filter(|i| i.expires > now()).count() >= 16 {
                        return Err(Error::new(429, "at most 16 open invites; revoke one first"));
                    }
                    if let Some(name) = &username {
                        if s.users.contains_key(name)
                            || s.invites
                                .values()
                                .any(|i| i.username.as_ref() == Some(name))
                        {
                            return Err(Error::new(
                                409,
                                "that username is taken or already invited",
                            ));
                        }
                    }
                    s.invites.insert(
                        digest(token.as_bytes()),
                        crate::store::Invite {
                            username: username.clone(),
                            admin: p["admin"].as_bool().unwrap_or(false),
                            created_by: session.user.clone(),
                            created: now(),
                            expires: now() + days * 86400,
                        },
                    );
                    Ok(())
                })?;
                self.log_event(
                    "invite-created",
                    &session.user,
                    username.as_deref().unwrap_or(""),
                    &format!("{days} days"),
                );
                json(reply, 201, &json!({"token": token}));
            }
            ("DELETE", "/manage/invites") => {
                let id = req
                    .param("id")
                    .ok_or_else(|| Error::new(400, "id required"))?
                    .into_owned();
                self.store.transaction(|s| {
                    access(s, &session, &target, true)?;
                    s.invites
                        .remove(&id)
                        .map(|_| ())
                        .ok_or_else(|| Error::new(404, "invite not found"))
                })?;
                self.log_event("invite-revoked", &session.user, "", "");
                json(reply, 200, &json!({"ok":true}));
            }

            ("GET", "/manage/launchers") => {
                let account = format!("{target}@{}", self.settings.origin.authority());
                let items=self.store.read(|s|->Result<Vec<Value>> {
                    access(s,&session,&target,false)?;
                    s.launchers.get(&target).into_iter().flat_map(|apps|apps.iter()).map(|(id,app)|Ok(json!({"id":id,"name":app.name,"url":app.url,"launch_url":launch_url(&app.url,&account)?}))).collect()
                })?;
                json(
                    reply,
                    200,
                    &json!({"account":account,"apps":items,"demo":{"name":"Notes sync demo","url":format!("{}/demo",self.settings.notes_origin.origin().ascii_serialization()),"launch_url":launch_url(&format!("{}/demo",self.settings.notes_origin.origin().ascii_serialization()),&account)?},"author":{"name":"One-page website","url":format!("{}/author",self.settings.author_origin.origin().ascii_serialization()),"launch_url":launch_url(&format!("{}/author",self.settings.author_origin.origin().ascii_serialization()),&account)?}}),
                );
            }
            ("POST", "/manage/launchers") => {
                let p = data(req)?;
                let name = text(&p, "name")?.trim();
                if name.is_empty() || name.chars().count() > 80 {
                    return Err(Error::new(400, "App name must have 1–80 characters."));
                }
                let url = app_url(text(&p, "url")?.trim())?.to_string();
                let existing = p.get("id").and_then(Value::as_str);
                let id = match existing {
                    Some(id) => id.to_owned(),
                    None => random()?,
                };
                self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    let apps = s.launchers.entry(target.clone()).or_default();
                    if existing.is_some() && !apps.contains_key(&id) {
                        return Err(Error::new(404, "Saved app not found."));
                    }
                    if existing.is_none() && apps.len() >= 64 {
                        return Err(Error::new(409, "You can save up to 64 apps."));
                    }
                    apps.insert(
                        id.clone(),
                        crate::store::Launcher {
                            name: name.into(),
                            url,
                        },
                    );
                    Ok(())
                })?;
                json(
                    reply,
                    if existing.is_some() { 200 } else { 201 },
                    &json!({"id":id}),
                );
            }
            ("DELETE", "/manage/launchers") => {
                let id = req
                    .param("id")
                    .ok_or_else(|| Error::new(400, "Saved app ID required."))?;
                self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    if s.launchers
                        .get_mut(&target)
                        .and_then(|apps| apps.remove(id.as_ref()))
                        .is_none()
                    {
                        return Err(Error::new(404, "Saved app not found."));
                    }
                    Ok(())
                })?;
                json(reply, 200, &json!({"ok":true}));
            }
            ("GET", "/manage/me") => {
                let admin = self.store.read(|s| {
                    access(s, &session, &session.user, false)?;
                    Ok::<_, Error>(s.users[&session.user].admin)
                })?;
                json(
                    reply,
                    200,
                    &json!({"username":session.user,"admin":admin,"csrf":session.csrf,"storage_address":format!("{}@{}",session.user,self.settings.origin.authority())}),
                );
            }
            ("GET", "/manage/summary") => {
                let last_used = self
                    .last_used
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let history = self.store.options();
                let value=self.store.read(|s| -> Result<Value> {
                    access(s,&session,&target,false)?;
                    let docs=s.documents.get(&target);let files:Vec<_>=docs.into_iter().flat_map(|m|m.iter()).map(|(path,d)|json!({"path":path,"content_type":d.content_type,"length":d.length,"version":d.version,"modified":d.modified})).collect();
                    let used:u64=docs.into_iter().flat_map(|m|m.values()).map(|d|d.length).sum();
                    let grants:Vec<_>=s.grants.iter().filter(|(_,g)|g.user==target && g.expires>now()).map(|(id,g)|json!({"id":id,"client":g.client,"scopes":g.scopes,"expires":g.expires,"created":g.created,"developer":g.developer,"last_used":last_used.get(id)})).collect();
                    Ok(json!({"username":target,"quota":s.users[&target].quota,"used":used,"documents":files,"grants":grants,"history":{"count":history.history_count,"seconds":history.history_seconds},"sessions":s.sessions.values().filter(|v|v.user==target&&v.expires>now()).count()}))
                })?;
                json(reply, 200, &value);
            }
            ("GET", "/manage/users") => {
                let value=self.store.read(|s|->Result<Value>{access(s,&session,&target,true)?;Ok(json!({"users":s.users.iter().map(|(name,u)|json!({"username":name,"admin":u.admin,"quota":u.quota,"used":s.documents.get(name).map_or(0,|d|d.values().map(|v|v.length).sum::<u64>()),"mastodon":u.mastodon_id})).collect::<Vec<_>>()}))})?;
                json(reply, 200, &value);
            }
            ("POST", "/manage/logout") => {
                let token = cookie(req, "rs_session").unwrap();
                self.store.transaction(|s| {
                    s.sessions.remove(&digest(token.as_bytes()));
                    Ok(())
                })?;
                reply.header(
                    "Set-Cookie",
                    "rs_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0",
                );
                json(reply, 200, &json!({"ok":true}));
            }
            ("POST", "/manage/users") => {
                self.store.read(|s| access(s, &session, &target, true))?;
                let p = data(req)?;
                let name = text(&p, "username")?;
                let pass = text(&p, "password")?;
                validate_username(name)?;
                password(pass)?;
                let salt = self.new_salt()?;
                let hash = password_hash(pass, &salt);
                // Read before the transaction: the store lock is not reentrant.
                let quota = self.default_quota();
                self.store.transaction(|s| {
                    access(s, &session, &target, true)?;
                    if s.users.contains_key(name) {
                        return Err(Error::new(409, "username already exists"));
                    }
                    if s.users.len() >= self.settings.limits.max_accounts {
                        return Err(Error::new(409, "account limit reached"));
                    }
                    s.users.insert(
                        name.into(),
                        User {
                            admin: p["admin"].as_bool().unwrap_or(false),
                            salt,
                            password: hash,
                            mastodon_id: None,
                            quota,
                        },
                    );
                    Ok(())
                })?;
                let role = if p["admin"].as_bool().unwrap_or(false) {
                    "administrator"
                } else {
                    "member"
                };
                self.log_event("account-created", &session.user, name, role);
                json(reply, 201, &json!({"ok":true}));
            }
            ("POST", "/manage/password") => {
                let p = data(req)?;
                let pass = text(&p, "password")?;
                password(pass)?;
                let salt = self.new_salt()?;
                let hash = password_hash(pass, &salt);
                self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    let u = s.users.get_mut(&target).unwrap();
                    u.salt = salt;
                    u.password = hash;
                    s.sessions.retain(|_, v| v.user != target);
                    s.grants.retain(|_, v| v.user != target);
                    Ok(())
                })?;
                let kind = if target == session.user {
                    "password-changed"
                } else {
                    "password-reset"
                };
                self.log_event(kind, &session.user, &target, "");
                json(
                    reply,
                    200,
                    &json!({"ok":true,"signed_out":target==session.user}),
                );
            }
            ("POST", "/manage/user") => {
                let p = data(req)?;
                self.store.transaction(|s| {
                    access(s, &session, &target, true)?;
                    if let Some(admin) = p["admin"].as_bool() {
                        if !admin {
                            keep_admin(s, &target)?;
                        }
                        s.users.get_mut(&target).unwrap().admin = admin;
                    }
                    if let Some(quota) = p["quota"].as_u64() {
                        s.users.get_mut(&target).unwrap().quota = quota;
                    }
                    Ok(())
                })?;
                let detail = format!(
                    "administrator: {}, quota: {}",
                    p["admin"]
                        .as_bool()
                        .map_or("unchanged".into(), |a| a.to_string()),
                    p["quota"]
                        .as_u64()
                        .map_or("unchanged".into(), |q| format!("{q} bytes"))
                );
                self.log_event("account-changed", &session.user, &target, &detail);
                json(reply, 200, &json!({"ok":true}));
            }
            ("DELETE", "/manage/user") => {
                self.store.transaction(|s| {
                    access(s, &session, &target, true)?;
                    keep_admin(s, &target)?;
                    s.users.remove(&target);
                    s.launchers.remove(&target);
                    s.documents.remove(&target);
                    s.grants.retain(|_, v| v.user != target);
                    s.sessions.retain(|_, v| v.user != target);
                    Ok(())
                })?;
                self.log_event("account-deleted", &session.user, &target, "");
                json(reply, 200, &json!({"ok":true}));
            }
            ("POST", "/manage/revoke") => {
                let p = data(req)?;
                let id = text(&p, "id")?;
                self.store
                    .transaction(|s| {
                        access(s, &session, &target, false)?;
                        if !s.grants.get(id).is_some_and(|g| g.user == target) {
                            return Err(Error::new(404, "grant not found"));
                        }
                        Ok(s.grants.remove(id).map(|g| g.client).unwrap_or_default())
                    })
                    .map(|client| self.log_event("app-revoked", &session.user, &target, &client))?;
                json(reply, 200, &json!({"ok":true}));
            }
            ("POST", "/manage/sessions") => {
                self.store.transaction(|s| {
                    access(s, &session, &target, false)?;
                    s.sessions
                        .retain(|_, v| v.user != target || v.csrf == session.csrf);
                    Ok(())
                })?;
                self.log_event("sessions-ended", &session.user, &target, "");
                json(reply, 200, &json!({"ok":true}));
            }
            ("GET" | "PUT" | "DELETE", "/manage/document") => {
                self.manager_document(req, reply, &session, &target)?
            }
            _ => return Err(Error::new(404, "manager action not found")),
        }
        Ok(())
    }

    fn manager_document(
        &self,
        req: &Request<'_>,
        reply: &mut Reply<'_>,
        session: &Session,
        target: &str,
    ) -> Result<()> {
        let path = req
            .param("path")
            .ok_or_else(|| Error::new(400, "document path required"))?
            .into_owned();
        if path.is_empty()
            || path.len() > 4096
            || path
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == ".." || p.contains('\0'))
        {
            return Err(Error::new(400, "invalid document path"));
        }
        if req.method == "GET" {
            let doc = self.store.read(|s| {
                access(s, session, target, false)?;
                s.documents
                    .get(target)
                    .and_then(|d| d.get(&path))
                    .cloned()
                    .ok_or_else(|| Error::new(404, "document not found"))
            })?;
            reply.header("ETag", format!("\"{}\"", doc.version));
            reply.header("Content-Security-Policy", "sandbox; default-src 'none'");
            reply.stream(
                200,
                doc.content_type.clone(),
                doc.length,
                Box::new(self.store.blob(&doc)?),
            );
            return Ok(());
        }
        let precondition = |s: &State| -> Result<()> {
            access(s, session, target, false)?;
            let old = s.documents.get(target).and_then(|d| d.get(&path));
            let tag = req.header("If-Match");
            if tag.is_empty() && req.header("If-None-Match") != "*" {
                return Err(Error::new(428, "Reload the document before changing it."));
            }
            if !tag.is_empty()
                && !old.is_some_and(|d| crate::protocol::matches_etag(tag, &d.version, false))
                || req.header("If-None-Match") == "*" && old.is_some()
            {
                return Err(Error::new(412, "Document changed. Reload before saving."));
            }
            Ok(())
        };
        let limits = self.settings.limits;
        let upload = if req.method == "DELETE" {
            None
        } else {
            if req.length > limits.max_document {
                return Err(Error::new(413, "document exceeds upload limit"));
            }
            let mime = req.header("Content-Type");
            if mime.parse::<mime::Mime>().is_err() {
                return Err(Error::new(400, "valid content type required"));
            }
            self.store.read(precondition)?;
            // Written outside the store lock, like protocol uploads.
            let blob = self
                .store
                .put_blob_from(&mut req.body_reader(), req.length as u64)?;
            Some((blob, mime))
        };
        let version = self.store.transaction(|s| {
            precondition(s)?;
            let Some((blob, mime)) = upload else {
                let doc = s
                    .docs_mut(target)
                    .remove(&path)
                    .ok_or_else(|| Error::new(404, "document not found"))?;
                return Ok(doc.version);
            };
            let quota = s.users[target].quota;
            let total = s.document_count();
            let docs = s.docs_mut(target);
            let old_length = docs.get(&path).map_or(0, |d| d.length);
            if !docs.contains_key(&path)
                && (docs.len() >= limits.max_documents_per_account
                    || total >= limits.max_documents_total)
            {
                return Err(Error::new(507, "document limit reached"));
            }
            if name_conflict(docs, &path) {
                return Err(Error::new(409, "document/folder name conflict"));
            }
            let used: u64 = docs.values().map(|d| d.length).sum();
            if used - old_length + req.length as u64 > quota {
                return Err(Error::new(507, "account quota exceeded"));
            }
            let version = random()?;
            docs.insert(
                path.clone(),
                Document {
                    blob,
                    version: version.clone(),
                    content_type: mime.into(),
                    length: req.length as u64,
                    modified: now(),
                },
            );
            Ok(version)
        })?;
        reply.header("ETag", format!("\"{version}\""));
        json(reply, 200, &json!({"ok":true}));
        Ok(())
    }
}

#[cfg(test)]
mod launcher_tests {
    use super::*;
    #[test]
    fn launch_hint_preserves_path_and_query_but_contains_no_credentials() {
        let launched = Url::parse(
            &launch_url(
                "https://notes.example/start?theme=light",
                "alice@storage.example:443",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(launched.path(), "/start");
        assert_eq!(launched.query(), Some("theme=light"));
        let pairs: Vec<_> =
            url::form_urlencoded::parse(launched.fragment().unwrap().as_bytes()).collect();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, "remotestorage");
        assert_eq!(pairs[0].1, "alice@storage.example:443");
    }
    #[test]
    fn saved_apps_reject_unsafe_targets_and_authentication_urls() {
        for raw in [
            "javascript:alert(1)",
            "data:text/html,hello",
            "file:///c:/test",
            "http://lan.example/",
            "https://user:pass@app.example/",
            "https://app.example/#route",
            "https://app.example/?access_token=secret",
            "https://app.example/?CODE=secret",
        ] {
            assert!(app_url(raw).is_err(), "{raw}");
        }
        for raw in [
            "https://notes.example/",
            "http://localhost:8080/app",
            "http://127.0.0.1:8080/",
        ] {
            assert!(app_url(raw).is_ok(), "{raw}");
        }
    }
}
