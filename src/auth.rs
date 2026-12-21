use crate::protocol::scopes;
use crate::store::{Grant, Session, User};
use crate::{digest, json, now, random, App, Error, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use miniframework::fetch::Outgoing;
use miniframework::{Reply, Request};
use std::collections::BTreeMap;
use subtle::ConstantTimeEq;
use url::Url;

#[cfg(test)]
mod tests;

pub const ITERATIONS: u32 = 600_000;
const SESSION_SECONDS: u64 = 12 * 3600;
const TOKEN_SECONDS: u64 = 30 * 86400;

#[derive(Clone)]
pub struct Mastodon {
    pub origin: Url,
    pub client_id: String,
    pub client_secret: String,
}

pub struct Code {
    pub grant: Grant,
    pub redirect: String,
    pub client_id: String,
    pub challenge: String,
    pub expires: u64,
}
pub struct Flight {
    pub next: String,
    pub verifier: String,
    pub expires: u64,
}

/// PBKDF2-SHA256. A salt made by [`App::new_salt`] may begin `i<cost>$`,
/// recording a board's lower cost; other salts use [`ITERATIONS`].
pub(crate) fn password_hash(password: &str, salt: &str) -> String {
    let iterations = salt
        .strip_prefix('i')
        .and_then(|rest| rest.split_once('$'))
        .and_then(|(n, _)| n.parse::<u32>().ok())
        .filter(|n| (1000..=ITERATIONS).contains(n))
        .unwrap_or(ITERATIONS);
    let mut bytes = [0; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(
        password.as_bytes(),
        salt.as_bytes(),
        iterations,
        &mut bytes,
    );
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn create_user(
    app: &App,
    name: &str,
    password: &str,
    mastodon_id: Option<String>,
    quota: u64,
) -> Result<()> {
    crate::store::validate_username(name)?;
    if password.chars().count() < 4 || password.len() > 1024 {
        return Err(Error::new(
            400,
            "password must be at least 4 characters (maximum 1024 bytes)",
        ));
    }
    let mastodon_id = mastodon_id
        .map(|id| mastodon_subject(app, &id))
        .transpose()?;
    let salt = app.new_salt()?;
    let user = User {
        admin: false,
        password: password_hash(password, &salt),
        salt,
        mastodon_id,
        quota,
    };
    app.store.transaction(|s| {
        if s.users.contains_key(name) {
            return Err(Error::new(409, "account already exists"));
        }
        if s.users.len() >= app.settings.limits.max_accounts {
            return Err(Error::new(409, "household account limit reached"));
        }
        if let Some(id) = &user.mastodon_id {
            if s.users.values().any(|u| u.mastodon_id.as_ref() == Some(id)) {
                return Err(Error::new(409, "Mastodon identity already assigned"));
            }
        }
        s.users.insert(name.into(), user);
        Ok(())
    })
}

fn mastodon_subject(app: &App, id: &str) -> Result<String> {
    let provider = app.settings.mastodon.as_ref().ok_or_else(|| {
        Error::new(
            400,
            "configure the household Mastodon instance before assigning account IDs",
        )
    })?;
    if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::new(400, "Mastodon account ID must be numeric"));
    }
    Ok(format!(
        "{}#{id}",
        provider.origin.origin().ascii_serialization()
    ))
}

pub fn link_mastodon(app: &App, name: &str, id: &str) -> Result<()> {
    let subject = mastodon_subject(app, id)?;
    app.store.transaction(|s| {
        if s.users
            .iter()
            .any(|(n, u)| n != name && u.mastodon_id.as_ref() == Some(&subject))
        {
            return Err(Error::new(409, "Mastodon identity already assigned"));
        }
        let user = s
            .users
            .get_mut(name)
            .ok_or_else(|| Error::new(404, "unknown account"))?;
        user.mastodon_id = Some(subject);
        Ok(())
    })
}

pub fn reset_password(app: &App, name: &str, password: &str) -> Result<()> {
    if password.chars().count() < 4 || password.len() > 1024 {
        return Err(Error::new(
            400,
            "password must be at least 4 characters (maximum 1024 bytes)",
        ));
    }
    let salt = app.new_salt()?;
    let hash = password_hash(password, &salt);
    app.store.transaction(|s| {
        let user = s
            .users
            .get_mut(name)
            .ok_or_else(|| Error::new(404, "unknown account"))?;
        user.salt = salt;
        user.password = hash;
        s.sessions.retain(|_, v| v.user != name);
        s.grants.retain(|_, v| v.user != name);
        Ok(())
    })
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn page(reply: &mut Reply<'_>, title: &str, body: &str) {
    reply.owned(200, "text/html; charset=utf-8", format!("<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>{}</title><style>body{{font:18px system-ui;max-width:48rem;margin:3rem auto;padding:1rem;background:#f4f6f3;color:#17362b}}input,button{{font:inherit;padding:.5rem;margin:.3rem}}label{{display:block}}a{{color:#175e4b}}code{{overflow-wrap:anywhere}}</style><h1>{}</h1>{body}</html>",escape(title),escape(title)).into_bytes());
}
fn redirect(reply: &mut Reply<'_>, to: &str) {
    reply.bytes(303, "text/plain", &[]);
    reply.header("Location", to);
}
pub fn cookie(req: &Request<'_>, name: &str) -> Option<String> {
    req.header("Cookie").split(';').find_map(|s| {
        let (key, value) = s.trim().split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}
fn next_path(value: Option<&str>) -> String {
    let s = value.unwrap_or("/account");
    if (s == "/manager" || s.starts_with("/oauth/")) && !s.contains(['\r', '\n', '\\']) {
        s.into()
    } else {
        "/account".into()
    }
}

pub fn form(req: &Request<'_>) -> Result<BTreeMap<String, String>> {
    if req.body.len() > 16 * 1024 {
        return Err(Error::new(413, "form too large"));
    }
    if !req
        .header("Content-Type")
        .starts_with("application/x-www-form-urlencoded")
    {
        return Err(Error::new(415, "URL-encoded form required"));
    }
    parse_pairs(req.body)
}
fn parse_pairs(bytes: &[u8]) -> Result<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(bytes) {
        if values
            .insert(key.into_owned(), value.into_owned())
            .is_some()
        {
            return Err(Error::new(400, "duplicate parameter"));
        }
    }
    Ok(values)
}
fn required<'a>(params: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str> {
    params
        .get(key)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::new(400, format!("{key} required")))
}

struct Authorization {
    redirect: Url,
    client_id: String,
    scopes: Vec<String>,
    response_type: String,
    state: String,
    challenge: String,
}
fn authorization(
    params: &BTreeMap<String, String>,
    lan_origins: &[String],
) -> Result<Authorization> {
    let redirect = Url::parse(required(params, "redirect_uri")?)
        .map_err(|_| Error::new(400, "invalid redirect URI"))?;
    let loopback = crate::origins::loopback(&redirect);
    if !(redirect.scheme() == "https"
        || redirect.scheme() == "http"
            && (loopback || crate::lan_app_allowed(lan_origins, &redirect)))
        || redirect.host_str().is_none()
        || !redirect.username().is_empty()
        || redirect.password().is_some()
        || redirect.fragment().is_some()
    {
        return Err(Error::new(
            400,
            "redirect must use HTTPS, HTTP loopback or an allowed household HTTP app, without fragment or credentials",
        ));
    }
    let response_type = required(params, "response_type")?;
    if !matches!(response_type, "token" | "code") {
        return Err(Error::new(400, "unsupported response_type"));
    }
    let challenge = params.get("code_challenge").cloned().unwrap_or_default();
    if response_type == "code"
        && (params.get("code_challenge_method").map(String::as_str) != Some("S256")
            || challenge.len() != 43
            || !challenge
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    {
        return Err(Error::new(400, "S256 PKCE required for authorization code"));
    }
    Ok(Authorization {
        redirect,
        client_id: params.get("client_id").cloned().unwrap_or_default(),
        scopes: scopes(required(params, "scope")?)?,
        response_type: response_type.into(),
        state: params.get("state").cloned().unwrap_or_default(),
        challenge,
    })
}

impl App {
    pub fn session(&self, req: &Request<'_>) -> Result<Session> {
        let token = cookie(req, "rs_session").ok_or_else(|| Error::new(401, "sign in required"))?;
        self.store
            .read(|s| {
                s.sessions
                    .get(&digest(token.as_bytes()))
                    .filter(|s| s.expires > now())
                    .cloned()
            })
            .ok_or_else(|| Error::new(401, "session expired"))
    }
    pub(crate) fn same_origin(&self, req: &Request<'_>) -> Result<()> {
        if req.header("Origin") != self.settings.base() {
            return Err(Error::new(403, "same-origin form submission required"));
        }
        Ok(())
    }
    fn csrf(&self, req: &Request<'_>, params: &BTreeMap<String, String>) -> Result<Session> {
        self.same_origin(req)?;
        let session = self.session(req)?;
        if !bool::from(
            session
                .csrf
                .as_bytes()
                .ct_eq(required(params, "csrf")?.as_bytes()),
        ) {
            return Err(Error::new(403, "invalid CSRF token"));
        }
        Ok(session)
    }
    pub(crate) fn set_session(&self, reply: &mut Reply<'_>, user: String) -> Result<()> {
        let token = random()?;
        let session = Session {
            user,
            csrf: random()?,
            expires: now() + SESSION_SECONDS,
        };
        self.store.transaction(|s| {
            s.sessions.retain(|_, old| old.expires > now());
            if s.sessions
                .values()
                .filter(|old| old.user == session.user)
                .count()
                >= 16
            {
                return Err(Error::new(
                    429,
                    "too many sessions; sign out another browser",
                ));
            }
            s.sessions.insert(digest(token.as_bytes()), session);
            Ok(())
        })?;
        reply.header(
            "Set-Cookie",
            format!(
                "rs_session={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={SESSION_SECONDS}{}",
                self.secure_cookie()
            ),
        );
        Ok(())
    }
    fn secure_cookie(&self) -> &'static str {
        if self.settings.origin.scheme() == "https" {
            "; Secure"
        } else {
            ""
        }
    }
    pub(crate) fn login_budget(&self, user: &str) -> Result<()> {
        let mut attempts = self.attempts.lock().unwrap();
        attempts.retain(|_, (until, _)| *until > now());
        if attempts.len() >= 256 && !attempts.contains_key(user) {
            return Err(Error::new(429, "login rate limit"));
        }
        let record = attempts.entry(user.into()).or_insert((now() + 60, 0));
        record.1 += 1;
        if record.1 > 10 {
            return Err(Error::new(429, "login rate limit"));
        }
        Ok(())
    }
    pub(crate) fn auth_route(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<bool> {
        match (req.method, req.path) {
            ("GET", "/login") => {
                let next = next_path(req.param("next").as_deref());
                let mastodon = if self.settings.mastodon.is_some() {
                    format!(
                        "<p><a href='/auth/mastodon?{}'>Sign in with household Mastodon</a></p>",
                        miniframework::fetch::form(&[("next", &next)])
                    )
                } else {
                    String::new()
                };
                page(reply,"Household sign in",&format!("<form method=post action=/login><input type=hidden name=next value='{}'><label>Username <input name=username autocomplete=username required></label><label>Password <input name=password type=password autocomplete=current-password required></label><button>Sign in</button></form>{mastodon}<p>Accounts are created by the household operator.</p>",escape(&next)));
            }
            ("POST", "/login") => {
                self.same_origin(req)?;
                let params = form(req)?;
                let name = required(&params, "username")?;
                if name.len() > 32 || required(&params, "password")?.len() > 1024 {
                    return Err(Error::new(401, "invalid username or password"));
                }
                self.login_budget(name)?;
                let user = self.store.read(|s| s.users.get(name).cloned());
                let dummy = self.dummy_salt();
                let salt = user.as_ref().map_or(dummy.as_str(), |u| u.salt.as_str());
                let hash = password_hash(required(&params, "password")?, salt);
                if !user.is_some_and(|u| bool::from(hash.as_bytes().ct_eq(u.password.as_bytes()))) {
                    self.sign_in_failed(name, "app sign-in page");
                    return Err(Error::new(401, "invalid username or password"));
                }
                self.set_session(reply, name.into())?;
                self.log_event("sign-in", name, name, "app sign-in page");
                redirect(reply, &next_path(params.get("next").map(String::as_str)));
            }
            ("GET", "/account") => {
                let session = match self.session(req) {
                    Ok(s) => s,
                    Err(_) => {
                        redirect(reply, "/login");
                        return Ok(true);
                    }
                };
                let grants = self.store.read(|s| {
                    s.grants
                        .iter()
                        .filter(|(_, g)| g.user == session.user && g.expires > now())
                        .map(|(id, g)| (id.clone(), g.clone()))
                        .collect::<Vec<_>>()
                });
                let mut body = format!("<p>Signed in as <strong>{}</strong>. Storage address: <code>{}@{}</code>.</p><p><a href=/demo>Open two-device sync demo</a></p><h2>Connected apps</h2>",escape(&session.user),escape(&session.user),escape(self.settings.origin.authority()));
                for (id, grant) in grants {
                    body.push_str(&format!("<form method=post action=/account/revoke><input type=hidden name=csrf value='{}'><input type=hidden name=id value='{}'><p>{} — {} <button>Revoke</button></p></form>",escape(&session.csrf),escape(&id),escape(&grant.client),escape(&grant.scopes.join(" "))));
                }
                body.push_str(&format!("<form method=post action=/logout><input type=hidden name=csrf value='{}'><button>Sign out</button></form>",escape(&session.csrf)));
                page(reply, "Your household storage", &body);
            }
            ("POST", "/logout") => {
                let params = form(req)?;
                self.csrf(req, &params)?;
                let token = cookie(req, "rs_session").unwrap();
                self.store.transaction(|s| {
                    s.sessions.remove(&digest(token.as_bytes()));
                    Ok(())
                })?;
                reply.header(
                    "Set-Cookie",
                    format!(
                        "rs_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0{}",
                        self.secure_cookie()
                    ),
                );
                redirect(reply, "/login");
            }
            ("POST", "/account/revoke") => {
                let params = form(req)?;
                let session = self.csrf(req, &params)?;
                let id = required(&params, "id")?;
                self.store.transaction(|s| {
                    if !s.grants.get(id).is_some_and(|g| g.user == session.user) {
                        return Err(Error::new(404, "grant not found"));
                    }
                    s.grants.remove(id);
                    Ok(())
                })?;
                self.log_event("app-revoked", &session.user, &session.user, "account page");
                redirect(reply, "/account");
            }
            ("POST", "/oauth/token") => self.exchange(req, reply)?,
            ("GET", "/auth/mastodon") => self.mastodon_start(req, reply)?,
            ("GET", "/auth/callback") => self.mastodon_callback(req, reply)?,
            ("GET" | "POST", path) if path.starts_with("/oauth/") && path != "/oauth/token" => {
                self.consent(req, reply)?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn consent(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        let user = req.path.strip_prefix("/oauth/").unwrap();
        crate::store::validate_username(user)?;
        if !self.store.read(|s| s.users.contains_key(user)) {
            return Err(Error::new(404, "unknown account"));
        }
        let params = if req.method == "POST" {
            form(req)?
        } else {
            parse_pairs(req.query.as_bytes())?
        };
        let auth = authorization(&params, &self.lan_app_origins())?;
        reply.header("Content-Security-Policy",format!("default-src 'self'; script-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'self' {}",auth.redirect.origin().ascii_serialization()));
        let session = if req.method == "POST" {
            self.csrf(req, &params)?
        } else {
            match self.session(req) {
                Ok(s) => s,
                Err(_) => {
                    redirect(
                        reply,
                        &format!(
                            "/login?{}",
                            miniframework::fetch::form(&[("next", req.uri)])
                        ),
                    );
                    return Ok(());
                }
            }
        };
        if session.user != user {
            return Err(Error::new(
                403,
                "sign in as the storage owner before granting access",
            ));
        }
        if req.method == "GET" {
            let hidden = params
                .iter()
                .map(|(k, v)| {
                    format!(
                        "<input type=hidden name='{}' value='{}'>",
                        escape(k),
                        escape(v)
                    )
                })
                .collect::<String>();
            let plain = if auth.redirect.scheme() == "http"
                && !crate::origins::loopback(&auth.redirect)
            {
                "<p><strong>Unencrypted connection.</strong> This app is served over plain HTTP on the household network. Anyone on the network could read the access it receives. Allow it only if you trust the network.</p>"
            } else {
                ""
            };
            page(reply,"Allow app access?",&format!("<p><strong>{}</strong> requests access to <strong>{}</strong>.</p>{plain}<p>Permissions: <code>{}</code></p><form method=post>{hidden}<input type=hidden name=csrf value='{}'><button name=decision value=allow>Allow access</button><button name=decision value=deny>Deny</button></form>",escape(&auth.redirect.origin().ascii_serialization()),escape(user),escape(&auth.scopes.join(" ")),escape(&session.csrf)));
            return Ok(());
        }
        let mut target = auth.redirect.clone();
        let mut output = vec![("state".to_owned(), auth.state)];
        if required(&params, "decision")? == "deny" {
            output.push(("error".into(), "access_denied".into()));
        } else if params.get("decision").map(String::as_str) == Some("allow") {
            // No preregistration: identify the app by redirect origin, not client_id.
            let grant = Grant {
                credential_id: self
                    .store
                    .read(|s| s.users.get(user).map(|u| u.salt.clone()))
                    .ok_or_else(|| Error::new(401, "account no longer exists"))?,
                user: user.into(),
                client: auth.redirect.origin().ascii_serialization(),
                scopes: auth.scopes,
                expires: now() + TOKEN_SECONDS,
                created: now(),
                developer: false,
            };
            if auth.response_type == "code" {
                let code = random()?;
                let mut codes = self.codes.lock().unwrap();
                codes.retain(|_, c| c.expires > now());
                if codes.len() >= 128 {
                    return Err(Error::new(429, "too many authorization codes"));
                }
                codes.insert(
                    digest(code.as_bytes()),
                    Code {
                        grant,
                        redirect: auth.redirect.to_string(),
                        client_id: auth.client_id,
                        challenge: auth.challenge,
                        expires: now() + 120,
                    },
                );
                output.push(("code".into(), code));
            } else {
                let token = self.issue(grant)?;
                output.extend([
                    ("access_token".into(), token),
                    ("token_type".into(), "bearer".into()),
                    ("expires_in".into(), TOKEN_SECONDS.to_string()),
                ]);
            }
        } else {
            return Err(Error::new(400, "invalid decision"));
        }
        if auth.response_type == "code" {
            target.query_pairs_mut().extend_pairs(output);
        } else {
            target.set_fragment(Some(
                &url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(output)
                    .finish(),
            ));
        }
        redirect(reply, target.as_str());
        Ok(())
    }

    pub(crate) fn issue(&self, grant: Grant) -> Result<String> {
        let token = random()?;
        self.store.transaction(|s| {
            if !s
                .users
                .get(&grant.user)
                .is_some_and(|u| u.salt == grant.credential_id)
            {
                return Err(Error::new(
                    401,
                    "account credentials changed; authorize again",
                ));
            }
            s.grants.retain(|_, g| g.expires > now());
            if s.grants.values().filter(|g| g.user == grant.user).count() >= 64 {
                return Err(Error::new(429, "too many app grants; revoke an unused app"));
            }
            s.grants.insert(digest(token.as_bytes()), grant.clone());
            Ok(())
        })?;
        let (kind, detail) = if grant.developer {
            (
                "token-created",
                format!("{} ({})", grant.client, grant.scopes.join(" ")),
            )
        } else {
            (
                "app-allowed",
                format!("{} ({})", grant.client, grant.scopes.join(" ")),
            )
        };
        self.log_event(kind, &grant.user, &grant.user, &detail);
        Ok(token)
    }
    pub(crate) fn exchange(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        let p = form(req)?;
        if required(&p, "grant_type")? != "authorization_code" {
            return Err(Error::new(400, "unsupported_grant_type"));
        }
        let code = self
            .codes
            .lock()
            .unwrap()
            .remove(&digest(required(&p, "code")?.as_bytes()))
            .ok_or_else(|| Error::new(400, "invalid_grant"))?;
        let verifier = required(&p, "code_verifier")?;
        if code.expires <= now()
            || code.redirect != required(&p, "redirect_uri")?
            || code.client_id != p.get("client_id").cloned().unwrap_or_default()
            || !(43..=128).contains(&verifier.len())
            || !verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
            || !bool::from(
                code.challenge
                    .as_bytes()
                    .ct_eq(digest(verifier.as_bytes()).as_bytes()),
            )
        {
            return Err(Error::new(400, "invalid_grant"));
        }
        let scope = code.grant.scopes.join(" ");
        let token = self.issue(code.grant)?;
        json(
            reply,
            200,
            &serde_json::json!({"access_token":token,"token_type":"bearer","expires_in":TOKEN_SECONDS,"scope":scope}),
        );
        Ok(())
    }

    fn mastodon_start(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        let provider = self
            .settings
            .mastodon
            .as_ref()
            .ok_or_else(|| Error::new(404, "Mastodon login is not configured"))?;
        let state = random()?;
        let verifier = random()?;
        let callback = format!("{}/auth/callback", self.settings.base());
        let mut target = provider.origin.join("/oauth/authorize").unwrap();
        target.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", provider.client_id.as_str()),
            ("redirect_uri", &callback),
            ("scope", "read:accounts"),
            ("state", &state),
            ("code_challenge", &digest(verifier.as_bytes())),
            ("code_challenge_method", "S256"),
        ]);
        let mut flights = self.flights.lock().unwrap();
        flights.retain(|_, f| f.expires > now());
        if flights.len() >= 64 {
            return Err(Error::new(429, "too many pending sign-ins"));
        }
        flights.insert(
            digest(state.as_bytes()),
            Flight {
                next: next_path(req.param("next").as_deref()),
                verifier,
                expires: now() + 600,
            },
        );
        reply.header(
            "Set-Cookie",
            format!(
                "rs_mastodon={state}; HttpOnly; SameSite=Lax; Path=/auth; Max-Age=600{}",
                self.secure_cookie()
            ),
        );
        redirect(reply, target.as_str());
        Ok(())
    }
    fn mastodon_callback(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        let provider = self
            .settings
            .mastodon
            .as_ref()
            .ok_or_else(|| Error::new(404, "Mastodon login is not configured"))?;
        let p = parse_pairs(req.query.as_bytes())?;
        let state = required(&p, "state")?;
        let browser =
            cookie(req, "rs_mastodon").ok_or_else(|| Error::new(403, "missing sign-in binding"))?;
        if !bool::from(state.as_bytes().ct_eq(browser.as_bytes())) {
            return Err(Error::new(403, "invalid sign-in state"));
        }
        let flight = self
            .flights
            .lock()
            .unwrap()
            .remove(&digest(state.as_bytes()))
            .filter(|f| f.expires > now())
            .ok_or_else(|| Error::new(403, "expired or replayed sign-in"))?;
        let code = required(&p, "code")?;
        let callback = format!("{}/auth/callback", self.settings.base());
        let body = miniframework::fetch::form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &provider.client_id),
            ("client_secret", &provider.client_secret),
            ("redirect_uri", &callback),
            ("code_verifier", &flight.verifier),
        ]);
        let token = self.fetch.send(&Outgoing {
            method: "POST",
            url: provider.origin.join("/oauth/token").unwrap().as_str(),
            headers: &[("Content-Type", "application/x-www-form-urlencoded")],
            body: body.as_bytes(),
            limit: 64 * 1024,
        })?;
        if token.status != 200 {
            return Err(Error::new(502, "Mastodon token exchange failed"));
        }
        let token: serde_json::Value = serde_json::from_slice(&token.body)
            .map_err(|_| Error::new(502, "invalid Mastodon token response"))?;
        let access = token["access_token"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.contains(['\r', '\n']))
            .ok_or_else(|| Error::new(502, "missing Mastodon access token"))?;
        let identity = self.fetch.send(&Outgoing {
            method: "GET",
            url: provider
                .origin
                .join("/api/v1/accounts/verify_credentials")
                .unwrap()
                .as_str(),
            headers: &[("Authorization", &format!("Bearer {access}"))],
            body: &[],
            limit: 64 * 1024,
        })?;
        if identity.status != 200 {
            return Err(Error::new(502, "Mastodon identity verification failed"));
        }
        let identity: serde_json::Value = serde_json::from_slice(&identity.body)
            .map_err(|_| Error::new(502, "invalid Mastodon identity"))?;
        let id = identity["id"]
            .as_str()
            .ok_or_else(|| Error::new(502, "missing Mastodon account ID"))?;
        let subject = mastodon_subject(self, id)?;
        // Exact stable ID AND instance; no display-name/email linking.
        let user = self
            .store
            .read(|s| {
                s.users
                    .iter()
                    .find(|(_, u)| u.mastodon_id.as_deref() == Some(&subject))
                    .map(|(name, _)| name.clone())
            })
            .ok_or_else(|| {
                Error::new(403, "Mastodon account is not assigned to a household user")
            })?;
        self.set_session(reply, user.clone())?;
        self.log_event("sign-in", &user, &user, "Mastodon");
        // The temporary upstream token is never persisted or exposed to apps.
        redirect(reply, &flight.next);
        Ok(())
    }
}
