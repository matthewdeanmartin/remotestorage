//! Explicit endpoint allowlists. Only the manager can use owner sessions.
use crate::{json, App, Error, Result};
#[cfg(not(target_os = "espidf"))]
use miniframework::{Config, Site};
use miniframework::{Cors, Reply, Request, Service};
use std::sync::Arc;
use url::{Host, Url};

pub fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain("localhost")) => true,
        _ => false,
    }
}

pub fn migrate_sessions(app: &App) -> Result<()> {
    if app.store.read(|s| s.security_version >= 1) {
        return Ok(());
    }
    app.store.transaction(|s| {
        if s.security_version >= 1 {
            return Ok(());
        }
        s.sessions.clear();
        let legacy = app
            .settings
            .legacy_origin
            .as_ref()
            .map(|u| u.origin().ascii_serialization());
        s.grants.retain(|_, grant| {
            Some(grant.client.as_str()) != legacy.as_deref() && grant.client != app.settings.base()
        });
        s.security_version = 1;
        Ok(())
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Manager,
    Storage,
    Notes,
    Author,
    Legacy,
}
pub struct Endpoint {
    pub shared: Arc<App>,
    pub surface: Surface,
}
impl Endpoint {
    #[cfg(not(target_os = "espidf"))]
    pub fn site(self, origin: &Url) -> Site<Self> {
        let mut config = Config::new("remotestorage", origin.authority());
        if matches!(self.surface, Surface::Manager) {
            config.about.links = crate::SHOJI_LINKS;
        }
        config.app_paths = &["/"];
        config.origins.clear();
        config.body_limit = self.shared.settings.limits.max_document;
        config.cors_methods = "GET, HEAD, PUT, DELETE, OPTIONS, POST";
        config.cors_headers="Authorization, Content-Type, If-Match, If-None-Match, Content-Length, Origin, X-Requested-With";
        config.expose_headers =
            "ETag, Content-Length, Content-Type, Last-Modified, WWW-Authenticate, Retry-After";
        Site::new(config, self, miniframework::desktop::DesktopPlatform)
    }
    fn redirect(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> bool {
        if req.method != "GET" {
            return false;
        }
        let settings = &self.shared.settings;
        let target = match req.path {
            "/demo" => Some(format!(
                "{}/demo",
                settings.notes_origin.origin().ascii_serialization()
            )),
            "/author" => Some(format!(
                "{}/author",
                settings.author_origin.origin().ascii_serialization()
            )),
            _ => None,
        };
        if let Some(target) = target {
            reply.bytes(303, "text/plain", &[]);
            reply.header("Location", target);
            return true;
        }
        false
    }
    fn route(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        let app = &self.shared;
        let settings = &app.settings;
        if req.path == "/health" && req.method == "GET" {
            json(
                reply,
                200,
                &serde_json::json!({"status":"ok","protocol":crate::protocol::VERSION}),
            );
            return Ok(());
        }
        match self.surface {
            Surface::Manager => {
                if self.redirect(req, reply) {
                    return Ok(());
                }
                if req.path == "/.well-known/webfinger" {
                    return app.webfinger(req, reply);
                }
                if req.path.starts_with("/manage/")
                    || req.path == crate::SHOJI_LOGIN
                    || req.path == "/account"
                {
                    let origin = req.header("Origin");
                    if (!origin.is_empty() && origin != settings.base())
                        || (req.header("Sec-Fetch-Site") == "cross-site"
                            && req.header("Sec-Fetch-Mode") != "navigate")
                    {
                        return Err(Error::new(
                            403,
                            "Management is restricted to its own origin.",
                        ));
                    }
                }
                if req.path == "/oauth/token"
                    || req.path.starts_with("/storage/")
                    || req.path == "/demo.js"
                    || req.path.starts_with("/author/")
                    || req.path == "/author.js"
                {
                    return Err(Error::new(
                        404,
                        "This endpoint is not served on the manager origin.",
                    ));
                }
                app.handle(req, reply);
                Ok(())
            }
            Surface::Storage | Surface::Legacy => {
                if req.path.starts_with("/storage/") {
                    return app.storage(req, reply);
                }
                if req.path == "/.well-known/webfinger" {
                    return app.webfinger(req, reply);
                }
                if req.path == "/oauth/token" && req.method == "POST" {
                    return app.exchange(req, reply);
                }
                if req.method == "OPTIONS" && self.cors(req.path) == Cors::Public {
                    reply.empty();
                    return Ok(());
                }
                if self.surface == Surface::Legacy {
                    if self.redirect(req, reply) {
                        return Ok(());
                    }
                    if req.method == "GET"
                        && (matches!(req.path, "/" | "/manager" | "/login" | "/account")
                            || req.path.starts_with("/oauth/"))
                    {
                        reply.bytes(303, "text/plain", &[]);
                        reply.header("Location", format!("{}{}", settings.base(), req.uri));
                        return Ok(());
                    }
                }
                Err(Error::new(
                    404,
                    "No owner-session or application routes exist on this origin.",
                ))
            }
            Surface::Notes | Surface::Author => {
                if req.method != "GET" {
                    return Err(Error::new(
                        405,
                        "Mini-app origins serve static assets only.",
                    ));
                }
                let (path, source, script) = if self.surface == Surface::Notes {
                    (
                        "/demo",
                        include_str!("../web/demo.html"),
                        include_str!("../web/demo.js"),
                    )
                } else {
                    (
                        "/author",
                        include_str!("../web/author.html"),
                        include_str!("../web/author.js"),
                    )
                };
                if req.path == path || req.path == "/" {
                    reply.text(200, "text/html; charset=utf-8", source);
                } else if req.path == format!("{path}.js") {
                    reply.text(200, "text/javascript; charset=utf-8", script);
                } else if matches!(req.path, "/mini-client.js" | "/config.json") {
                    let mut hosts = vec![settings.origin.authority().to_owned()];
                    if let Some(old) = &settings.legacy_origin {
                        hosts.push(old.authority().into());
                    }
                    let config = serde_json::json!({
                        "manager_origin": settings.base(),
                        "storage_origin": settings.storage_origin.origin().ascii_serialization(),
                        "publish_origin": settings.publish_origin.as_ref().map(|u| u.origin().ascii_serialization()),
                        "account_hosts": hosts,
                    });
                    if req.path == "/config.json" {
                        json(reply, 200, &config);
                    } else {
                        // Keep the public config in the external module. No inline
                        // script or extra fetch before the controls become usable.
                        let module = include_str!("../web/mini-client.js");
                        let body = format!(
                            "export function configuration() {{ return {config}; }}
{module}"
                        );
                        reply.owned(200, "text/javascript; charset=utf-8", body.into_bytes());
                    }
                } else {
                    return Err(Error::new(
                        404,
                        "This mini app has no management, token, or storage endpoints.",
                    ));
                }
                Ok(())
            }
        }
    }
}
impl Service for Endpoint {
    fn handle(&self, req: &Request<'_>, reply: &mut Reply<'_>) {
        reply.header("X-Content-Type-Options", "nosniff");
        reply.header("Referrer-Policy", "same-origin");
        reply.header("Cross-Origin-Opener-Policy", "same-origin");
        if matches!(
            self.surface,
            Surface::Manager | Surface::Notes | Surface::Author
        ) {
            reply.header("Cross-Origin-Resource-Policy", "same-origin");
        }
        if let Err(e) = self.route(req, reply) {
            if e.status == 401 {
                reply.header("WWW-Authenticate", "Bearer realm=\"remoteStorage\"");
            }
            if e.status == 429 {
                reply.header("Retry-After", "60");
            }
            json(reply, e.status, &serde_json::json!({"error":e.message}));
        }
        if !reply
            .headers()
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("Content-Security-Policy"))
        {
            // The mini apps and the manager's API explorer call the storage origin.
            let connect = if matches!(
                self.surface,
                Surface::Notes | Surface::Author | Surface::Manager
            ) {
                format!(
                    "'self' {}",
                    self.shared
                        .settings
                        .storage_origin
                        .origin()
                        .ascii_serialization()
                )
            } else {
                "'self'".into()
            };
            reply.header("Content-Security-Policy",format!("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src {connect}; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"));
        }
    }
    fn cors(&self, path: &str) -> Cors {
        if (matches!(self.surface, Surface::Storage | Surface::Legacy)
            && (path.starts_with("/storage/")
                || path == "/oauth/token"
                || path == "/.well-known/webfinger"))
            || self.surface == Surface::Manager && path == "/.well-known/webfinger"
        {
            Cors::Public
        } else {
            Cors::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Grant, Session, Store, User};
    use crate::{now, Settings};
    #[test]
    fn cutover_invalidates_shared_origin_authority_once_without_losing_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::local("http://127.0.0.10:8100").unwrap();
        settings.legacy_origin = Some(Url::parse("http://127.0.0.1:8095").unwrap());
        let app = App::new(
            Store::open(dir.path()).unwrap(),
            settings,
            Arc::new(miniframework::fetch::PlainFetch::default()),
        );
        app.store
            .transaction(|s| {
                s.users.insert(
                    "alice".into(),
                    User {
                        admin: true,
                        password: "unchanged-password-hash".into(),
                        salt: "unchanged-salt".into(),
                        mastodon_id: None,
                        quota: 1024,
                    },
                );
                s.sessions.insert(
                    "old-session".into(),
                    Session {
                        user: "alice".into(),
                        csrf: "csrf".into(),
                        expires: now() + 100,
                    },
                );
                for (id, client) in [
                    ("old", "http://127.0.0.1:8095"),
                    ("external", "https://external.example"),
                ] {
                    s.grants.insert(
                        id.into(),
                        Grant {
                            credential_id: "unchanged-salt".into(),
                            user: "alice".into(),
                            client: client.into(),
                            scopes: vec!["notes:r".into()],
                            expires: now() + 100,
                            ..Default::default()
                        },
                    );
                }
                Ok(())
            })
            .unwrap();
        migrate_sessions(&app).unwrap();
        app.store.read(|s| {
            assert_eq!(s.security_version, 1);
            assert!(s.sessions.is_empty());
            assert!(!s.grants.contains_key("old"));
            assert!(s.grants.contains_key("external"));
            assert!(s.users["alice"].admin);
            assert_eq!(s.users["alice"].password, "unchanged-password-hash");
        });
        app.store
            .transaction(|s| {
                s.sessions.insert(
                    "new-session".into(),
                    Session {
                        user: "alice".into(),
                        csrf: "new-csrf".into(),
                        expires: now() + 100,
                    },
                );
                Ok(())
            })
            .unwrap();
        migrate_sessions(&app).unwrap();
        assert!(app.store.read(|s| s.sessions.contains_key("new-session")));
        drop(app);
        let reopened = Store::open(dir.path()).unwrap();
        assert_eq!(reopened.read(|s| s.security_version), 1);
        assert!(reopened.read(|s| s.sessions.contains_key("new-session")));
    }
}
