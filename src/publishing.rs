//! Small local publishing adapter. Only public/www/default/ is web-served.
use crate::{App, Error, Result};
#[cfg(not(target_os = "espidf"))]
use miniframework::{Config, Site};
use miniframework::{Cors, Reply, Request, Service};
use std::sync::Arc;

pub struct Publisher {
    pub storage: Arc<App>,
}
impl Publisher {
    #[cfg(not(target_os = "espidf"))]
    pub fn site(self, host: &str) -> Site<Self> {
        let mut config = Config::new("household-pages", host);
        config.app_paths = &["/"];
        config.origins.clear();
        config.body_limit = 0;
        Site::new(config, self, miniframework::desktop::DesktopPlatform)
    }
    fn page(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        if req.method != "GET" {
            return Err(Error::new(405, "Published pages are read-only."));
        }
        let rest = req.path.strip_prefix('/').unwrap_or(req.path);
        let (user, path) = rest
            .split_once('/')
            .ok_or_else(|| Error::new(404, "Open a published page from the authoring app."))?;
        crate::store::validate_username(user)?;
        let path = crate::store::decode_path(path)?;
        let key = format!(
            "public/www/default/{path}{}",
            if path.is_empty() || path.ends_with('/') {
                "index.html"
            } else {
                ""
            }
        );
        let app = &self.storage;
        let doc = app
            .store
            .read(|s| {
                s.documents
                    .get(user)
                    .and_then(|docs| docs.get(&key))
                    .cloned()
            })
            .ok_or_else(|| Error::new(404, "This page has not been published."))?;
        reply.header("ETag", format!("\"{}\"", doc.version));
        reply.header("Cache-Control", "no-cache, public");
        if crate::protocol::matches_etag(req.header("If-None-Match"), &doc.version, true) {
            reply.bytes(304, doc.content_type, &[]);
        } else {
            reply.stream(
                200,
                doc.content_type.clone(),
                doc.length,
                Box::new(app.store.blob(&doc)?),
            );
        }
        Ok(())
    }
}
impl Service for Publisher {
    fn handle(&self, req: &Request<'_>, reply: &mut Reply<'_>) {
        reply.header("X-Content-Type-Options", "nosniff");
        reply.header("Referrer-Policy", "no-referrer");
        reply.header("Content-Security-Policy","default-src 'self' data:; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'none'; frame-ancestors 'none'; base-uri 'self'; form-action 'none'");
        if let Err(e) = self.page(req, reply) {
            reply.owned(
                e.status,
                "text/plain; charset=utf-8",
                e.message.into_bytes(),
            );
        }
    }
    fn cors(&self, _path: &str) -> Cors {
        Cors::None
    }
}
