//! One listener for every origin. A board has a single address, so the
//! `Host` header picks the endpoint that a separate loopback listener
//! serves on the desktop. Each origin keeps its own host name, so cookies,
//! storage and app identity stay separated exactly as they are there.
use crate::origins::{Endpoint, Surface};
use crate::publishing::Publisher;
use crate::{json, App};
use miniframework::{Cors, Reply, Request, Service};
use std::sync::Arc;
use url::Url;

enum Route {
    Endpoint(Endpoint),
    Pages(Publisher),
}

pub struct HostRouter {
    #[cfg_attr(not(feature = "ops"), allow(dead_code))]
    app: Arc<App>,
    routes: Vec<(String, Route)>,
    max_document: usize,
    /// Plain HTTP serves only the trust page and CA certificate (`/trust`,
    /// `/ca`), so a phone can be set up; everything else needs HTTPS.
    pub https_only: bool,
}

/// `host[:port]` as browsers send it; the scheme's default port is omitted.
fn authority(url: &Url) -> String {
    url.authority().to_ascii_lowercase()
}

impl HostRouter {
    /// Routes the manager, storage, mini-app and publishing origins of
    /// `app.settings` (the legacy shared origin is a desktop migration aid
    /// and is not served here).
    pub fn new(app: Arc<App>) -> Self {
        let settings = &app.settings;
        let mut routes = Vec::new();
        for (origin, surface) in [
            (&settings.origin, Surface::Manager),
            (&settings.storage_origin, Surface::Storage),
            (&settings.notes_origin, Surface::Notes),
            (&settings.author_origin, Surface::Author),
        ] {
            routes.push((
                authority(origin),
                Route::Endpoint(Endpoint {
                    shared: app.clone(),
                    surface,
                }),
            ));
        }
        if let Some(origin) = &settings.publish_origin {
            routes.push((
                authority(origin),
                Route::Pages(Publisher {
                    storage: app.clone(),
                }),
            ));
        }
        let mut seen = std::collections::HashSet::new();
        assert!(
            routes.iter().all(|(host, _)| seen.insert(host.clone())),
            "every origin needs its own host name"
        );
        Self {
            app: app.clone(),
            max_document: settings.limits.max_document,
            routes,
            https_only: true,
        }
    }

    fn route(&self, host: &str) -> Option<&Route> {
        let host = host.trim().to_ascii_lowercase();
        let host = host.strip_suffix(":443").unwrap_or(&host);
        self.routes
            .iter()
            .find(|(name, _)| name == host)
            .map(|(_, route)| route)
    }

    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.routes.iter().map(|(host, _)| host.as_str())
    }
}

impl Service for HostRouter {
    fn handle(&self, req: &Request<'_>, reply: &mut Reply<'_>) {
        match self.route(req.header("Host")) {
            Some(Route::Endpoint(endpoint)) => endpoint.handle(req, reply),
            Some(Route::Pages(pages)) => pages.handle(req, reply),
            None => json(
                reply,
                421,
                &serde_json::json!({"error":"Unknown host name; open the household storage by its name, not its address."}),
            ),
        }
    }
    /// The framework asks by path alone. Only storage-origin paths are
    /// public; on other hosts those paths answer 404 (with a harmless
    /// wildcard CORS header), as on the desktop.
    fn cors(&self, path: &str) -> Cors {
        if path.starts_with("/storage/")
            || path == "/oauth/token"
            || path == "/.well-known/webfinger"
        {
            Cors::Public
        } else {
            Cors::None
        }
    }
    /// Storage capacity for `/.well-known/ops/health`: the limits that end
    /// in "507 Insufficient Storage" before anyone notices.
    #[cfg(feature = "ops")]
    fn checks(&self) -> Vec<miniframework::ops::Check> {
        // Avoid walking document bodies/metadata and building the manager's
        // per-account JSON while the shared request loop is serving a probe.
        capacity_checks(
            (self.app.disk_space)(),
            self.app.store.records_capacity(),
            self.app.store.read(|s| s.document_count()),
            self.app.settings.limits.max_documents_total,
        )
    }
    fn https_required(&self) -> bool {
        self.https_only
    }
    /// Uploads stream to flash instead of being buffered in RAM.
    fn streamed_body(&self, method: &str, path: &str) -> Option<usize> {
        (method == "PUT" && (path.starts_with("/storage/") || path == "/manage/document"))
            .then_some(self.max_document)
    }
}

/// Health checks from [`App::capacity`]: flash, record slots, documents.
#[cfg(feature = "ops")]
fn capacity_checks(
    disk: Option<(u64, u64)>,
    records: Option<(u64, u64)>,
    documents: usize,
    max: usize,
) -> Vec<miniframework::ops::Check> {
    use miniframework::ops::Check;
    let mut out = Vec::new();
    if let Some((total, free)) = disk {
        out.push(Check::usage(
            "storage.flash",
            "document storage",
            total.saturating_sub(free) as f64,
            total as f64,
            80.0,
            95.0,
        ));
    }
    if let Some((used, total)) = records {
        // NVS needs free pages to compact; it fails well before 100 %.
        out.push(Check::usage(
            "storage.records",
            "record slots",
            used as f64,
            total as f64,
            70.0,
            85.0,
        ));
    }
    if max != usize::MAX {
        out.push(Check::usage(
            "storage.documents",
            "household documents",
            documents as f64,
            max as f64,
            80.0,
            95.0,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::Settings;

    fn router() -> (tempfile::TempDir, HostRouter) {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::local("https://remotestorage.local").unwrap();
        settings.storage_origin = Url::parse("https://rs-storage.local").unwrap();
        settings.notes_origin = Url::parse("https://rs-notes.local").unwrap();
        settings.author_origin = Url::parse("https://rs-author.local").unwrap();
        settings.publish_origin = Some(Url::parse("https://rs-pages.local").unwrap());
        let app = App::new(
            Store::open(dir.path()).unwrap(),
            settings,
            Arc::new(miniframework::fetch::PlainFetch::default()),
        );
        (dir, HostRouter::new(Arc::new(app)))
    }

    fn get(router: &HostRouter, host: &str, path: &str) -> (u16, Vec<u8>) {
        let (mut body, mut spare) = (Vec::new(), Vec::new());
        let headers = vec![("Host".to_string(), host.to_string())];
        let req = Request::new("GET", path, &headers, &[], true);
        let mut reply = Reply::new(&mut body, &mut spare, 64 * 1024);
        router.handle(&req, &mut reply);
        let out = reply.owned_body().unwrap_or(reply.body()).to_vec();
        (reply.status(), out)
    }

    #[test]
    fn the_host_header_selects_each_origin() {
        let (_dir, router) = router();
        let (status, body) = get(&router, "rs-notes.local", "/config.json");
        assert_eq!(status, 200);
        let config: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(config["storage_origin"], "https://rs-storage.local");
        assert_eq!(config["manager_origin"], "https://remotestorage.local");
        // Explicit default port, other case: the same origin.
        assert_eq!(get(&router, "RS-Notes.local:443", "/config.json").0, 200);
        // Storage paths exist only on the storage origin.
        assert_eq!(get(&router, "rs-storage.local", "/storage/nobody/x").0, 404);
        assert_eq!(
            get(&router, "remotestorage.local", "/storage/nobody/x").0,
            404
        );
        assert_eq!(get(&router, "rs-pages.local", "/nobody/").0, 404);
        assert_eq!(get(&router, "192.168.1.9", "/").0, 421);
        assert_eq!(get(&router, "", "/").0, 421);
    }

    #[test]
    fn uploads_stream_and_storage_paths_are_public() {
        let (_dir, router) = router();
        assert!(router
            .streamed_body("PUT", "/storage/alice/notes/a")
            .is_some());
        assert!(router.streamed_body("PUT", "/manage/document").is_some());
        assert!(router.streamed_body("POST", "/manage/login").is_none());
        assert_eq!(router.cors("/storage/alice/x"), Cors::Public);
        assert_eq!(router.cors("/manage/users"), Cors::None);
        assert_eq!(router.hosts().count(), 5);
    }

    #[test]
    fn household_settings_override_machine_defaults_and_survive_restart() {
        let (dir, router) = router();
        let app = &router.app;
        assert_eq!(app.default_quota(), crate::Limits::desktop().default_quota);
        assert!(app.lan_app_origins().is_empty());
        assert_eq!(app.household_name(), "Household");
        app.store
            .transaction(|s| {
                s.settings.name = Some("Martins".into());
                s.settings.default_quota = Some(4096);
                s.settings.lan_app_origins = Some(vec!["http://*.local".into()]);
                Ok(())
            })
            .unwrap();
        let allowed = Url::parse("http://chores.local/").unwrap();
        assert!(crate::lan_app_allowed(&app.lan_app_origins(), &allowed));
        let path = dir.path().to_owned();
        drop(router);
        let reopened = Store::open(&path).unwrap();
        reopened.read(|s| {
            assert_eq!(s.settings.name.as_deref(), Some("Martins"));
            assert_eq!(s.settings.default_quota, Some(4096));
        });
        // Back to defaults removes the record.
        reopened
            .transaction(|s| {
                s.settings = Default::default();
                Ok(())
            })
            .unwrap();
        assert!(!path.join("records").join("settings").exists());
    }

    #[test]
    fn capacity_reports_usage_against_every_limit() {
        let (_dir, router) = router();
        let c = router.app.capacity();
        assert_eq!(c["accounts"], 0);
        assert_eq!(c["profile"]["max_documents_total"], serde_json::Value::Null);
        assert!(
            c["disk"]["total"].as_u64().unwrap() > 0,
            "desktop reports its volume"
        );
        assert!(c["records"].is_null(), "files are not slot-bounded");
    }

    #[cfg(feature = "ops")]
    #[test]
    fn capacity_checks_grade_flash_records_and_documents() {
        assert!(capacity_checks(None, None, 0, usize::MAX).is_empty());
        let checks = capacity_checks(Some((1000, 100)), Some((50, 100)), 2990, 3000);
        let status: Vec<_> = checks
            .iter()
            .map(|c| (c.id.as_str(), c.status.as_str()))
            .collect();
        assert_eq!(
            status,
            [
                ("storage.flash", "warn"),
                ("storage.records", "ok"),
                ("storage.documents", "fail")
            ]
        );
    }
}
