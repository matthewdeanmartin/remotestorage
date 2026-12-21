use crate::store::{
    decode_path, folder_listing, name_conflict, validate_username, Document, FolderItem,
};
use crate::{json, now, random, App, Error, Result};
use miniframework::{Reply, Request};
use serde_json::{json, Map};
use std::time::{Duration, UNIX_EPOCH};

pub const VERSION: &str = "draft-dejong-remotestorage-27";
pub const CONTEXT: &str = "http://remotestorage.io/spec/folder-description";

pub fn scopes(raw: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for scope in raw.split_whitespace() {
        let (module, level) = scope
            .split_once(':')
            .ok_or_else(|| Error::new(400, "invalid scope"))?;
        if module.is_empty()
            || module == "public"
            || !matches!(level, "r" | "rw")
            || !(module == "*"
                || module
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
        {
            return Err(Error::new(400, "invalid scope"));
        }
        if !out.iter().any(|s| s == scope) {
            out.push(scope.to_owned());
        }
    }
    if out.is_empty() {
        return Err(Error::new(400, "at least one scope is required"));
    }
    Ok(out)
}

pub fn permits(scopes: &[String], path: &str, write: bool) -> bool {
    let path = path.strip_prefix("public/").unwrap_or(path);
    scopes.iter().any(|s| {
        let (module, level) = s.split_once(':').unwrap_or(("", ""));
        (!write || level == "rw") && (module == "*" || path.starts_with(&format!("{module}/")))
    })
}

pub fn matches_etag(header: &str, tag: &str, weak: bool) -> bool {
    header.split(',').any(|s| {
        let s = s.trim();
        s == "*" || s == format!("\"{tag}\"") || weak && s == format!("W/\"{tag}\"")
    })
}

fn precondition(req: &Request<'_>, current: Option<&Document>) -> Result<()> {
    let yes = req.header("If-Match");
    let no = req.header("If-None-Match");
    if !yes.is_empty() && !current.is_some_and(|d| matches_etag(yes, &d.version, false))
        || !no.is_empty() && current.is_some_and(|d| matches_etag(no, &d.version, true))
    {
        return Err(Error::new(412, "precondition failed"));
    }
    Ok(())
}

impl App {
    pub(crate) fn webfinger(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        if req.method == "OPTIONS" {
            reply.empty();
            return Ok(());
        }
        if req.method != "GET" {
            return Err(Error::new(405, "GET required"));
        }
        let resource = req
            .param("resource")
            .ok_or_else(|| Error::new(400, "resource required"))?;
        let (user, host) = resource
            .strip_prefix("acct:")
            .and_then(|r| r.split_once('@'))
            .ok_or_else(|| Error::new(400, "resource must be acct:user@host"))?;
        if (host != self.settings.origin.authority()
            && !self
                .settings
                .legacy_origin
                .as_ref()
                .is_some_and(|o| o.authority() == host))
            || !self.store.read(|s| s.users.contains_key(user))
        {
            return Err(Error::new(404, "unknown account"));
        }
        let base = self.settings.base();
        let mut props = json!({
            "http://remotestorage.io/spec/version": VERSION,
            "http://tools.ietf.org/html/rfc6749#section-4.2": format!("{base}/oauth/{user}"),
            "http://tools.ietf.org/html/rfc6749#section-3.1": format!("{base}/oauth/{user}"),
            "http://tools.ietf.org/html/rfc6749#section-3.2": format!("{}/oauth/token",self.settings.storage_origin.origin().ascii_serialization()),
            "http://tools.ietf.org/html/rfc7636": "S256"
        });
        // The `rel` query optionally selects links; don't invent a different API.
        let rel = "http://tools.ietf.org/id/draft-dejong-remotestorage";
        let filters: Vec<_> = req
            .params()
            .filter(|(k, _)| k == "rel")
            .map(|(_, v)| v.into_owned())
            .collect();
        let links = if !filters.is_empty() && !filters.iter().any(|v| v == rel) {
            vec![]
        } else {
            vec![
                json!({"rel":rel,"href":format!("{}/storage/{user}",self.settings.storage_origin.origin().ascii_serialization()),"properties":props.take()}),
            ]
        };
        reply.owned(
            200,
            "application/jrd+json",
            serde_json::to_vec(&json!({"subject":resource,"links":links})).unwrap(),
        );
        Ok(())
    }

    pub(crate) fn storage(&self, req: &Request<'_>, reply: &mut Reply<'_>) -> Result<()> {
        let mut grant = None;
        let result = self.storage_request(req, reply, &mut grant);
        if let Some(id) = grant {
            let status = match &result {
                Ok(()) => reply.status(),
                Err(e) => e.status,
            };
            let path = req.path.strip_prefix("/storage/").unwrap_or(req.path);
            self.record_request(&id, req.method, path, status);
        }
        result
    }

    fn storage_request(
        &self,
        req: &Request<'_>,
        reply: &mut Reply<'_>,
        grant_id: &mut Option<String>,
    ) -> Result<()> {
        if req.method == "OPTIONS" {
            reply.empty();
            return Ok(());
        }
        let rest = req.path.strip_prefix("/storage/").unwrap();
        let (user, raw) = rest
            .split_once('/')
            .ok_or_else(|| Error::new(400, "storage paths require a slash after the user"))?;
        validate_username(user)?;
        let path = decode_path(raw)?;
        let folder = raw.is_empty() || raw.ends_with('/');
        let write = !matches!(req.method, "GET" | "HEAD");
        if !matches!(req.method, "GET" | "HEAD" | "PUT" | "DELETE") {
            reply.header("Allow", "GET, HEAD, PUT, DELETE, OPTIONS");
            return Err(Error::new(405, "method not allowed"));
        }
        // Public documents are readable anonymously; public folder listings are not.
        let public = path.starts_with("public/") && !folder && !write;
        self.store.read(|s| -> Result<()> {
            if !s.users.contains_key(user) {
                return Err(Error::new(404, "unknown account"));
            }
            if public {
                return Ok(());
            }
            let token = bearer(req.header("Authorization"))
                .ok_or_else(|| Error::new(401, "bearer token required"))?;
            let grant = s
                .grants
                .get(&crate::digest(token.as_bytes()))
                .filter(|g| g.expires > now())
                .ok_or_else(|| Error::new(401, "invalid or expired token"))?;
            if grant.user != user || !permits(&grant.scopes, &path, write) {
                return Err(Error::new(403, "insufficient scope"));
            }
            let mut used = self.last_used.lock().unwrap_or_else(|e| e.into_inner());
            if used.len() > 1024 {
                used.retain(|id, _| s.grants.contains_key(id));
            }
            used.insert(crate::digest(token.as_bytes()), now());
            *grant_id = Some(crate::digest(token.as_bytes()));
            Ok(())
        })?;
        if write && folder {
            return Err(Error::new(400, "folders are implicit; write a document"));
        }
        if req.method == "GET" || req.method == "HEAD" {
            reply.header(
                "Cache-Control",
                if public {
                    "no-cache, public"
                } else {
                    "no-cache, private"
                },
            );
            if folder {
                return self.list(req, reply, user, &path);
            }
            let doc = self
                .store
                .read(|s| s.documents.get(user).and_then(|d| d.get(&path)).cloned())
                .ok_or_else(|| Error::new(404, "document not found"))?;
            reply.header(
                "Content-Security-Policy",
                "sandbox; default-src 'none'; frame-ancestors 'none'",
            );
            reply.header("ETag", format!("\"{}\"", doc.version));
            reply.header(
                "Last-Modified",
                httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(doc.modified)),
            );
            if matches_etag(req.header("If-None-Match"), &doc.version, true) {
                reply.bytes(304, doc.content_type, &[]);
            } else {
                reply.stream(
                    200,
                    doc.content_type.clone(),
                    doc.length,
                    Box::new(self.store.blob(&doc)?),
                );
            }
            return Ok(());
        }
        let limits = self.settings.limits;
        let doc = if req.method == "PUT" {
            if req.length > limits.max_document {
                return Err(Error::new(413, "document exceeds upload limit"));
            }
            let content_type = req.header("Content-Type");
            if content_type.parse::<mime::Mime>().is_err() {
                return Err(Error::new(400, "a valid Content-Type is required"));
            }
            if !req.header("Content-Encoding").is_empty() {
                return Err(Error::new(
                    415,
                    "Content-Encoding is not supported; store raw document bytes",
                ));
            }
            // Refuse early what will certainly fail, before reading a body
            // that may be megabytes long; the transaction checks again.
            self.store.read(|s| -> Result<()> {
                let docs = s.documents.get(user);
                let current = docs.and_then(|d| d.get(&path));
                if let Err(error) = precondition(req, current) {
                    if let Some(d) = current {
                        reply.header("ETag", format!("\"{}\"", d.version));
                    }
                    return Err(error);
                }
                let used: u64 = docs.map_or(0, |d| d.values().map(|d| d.length).sum());
                let old = current.map_or(0, |d| d.length);
                let quota = s
                    .users
                    .get(user)
                    .ok_or_else(|| Error::new(401, "account no longer exists"))?
                    .quota;
                if used - old + req.length as u64 > quota {
                    return Err(Error::new(507, "account storage quota exceeded"));
                }
                Ok(())
            })?;
            // Written and synced outside the store lock: other requests keep
            // being served while a slow flash write completes.
            let blob = self
                .store
                .put_blob_from(&mut req.body_reader(), req.length as u64)?;
            Some(Document {
                blob,
                version: random()?,
                content_type: content_type.into(),
                length: req.length as u64,
                modified: now(),
            })
        } else {
            None
        };
        let (tag, created) = self.store.transaction(|s| {
            if !s.users.contains_key(user) {
                return Err(Error::new(401, "account no longer exists"));
            }
            let current = s.documents.get(user).and_then(|d| d.get(&path));
            if let Err(error) = precondition(req, current) {
                if let Some(d) = current {
                    reply.header("ETag", format!("\"{}\"", d.version));
                }
                return Err(error);
            }
            let old_length = current.map_or(0, |d| d.length);
            let exists = current.is_some();
            if let Some(doc) = doc {
                let total = s.document_count();
                let quota = s.users[user].quota;
                let docs = s.docs_mut(user);
                if !exists && docs.len() >= limits.max_documents_per_account {
                    return Err(Error::new(507, "account document-count limit reached"));
                }
                if !exists && total >= limits.max_documents_total {
                    return Err(Error::new(507, "household document-count limit reached"));
                }
                if name_conflict(docs, &path) {
                    return Err(Error::new(409, "document/folder name conflict"));
                }
                let used: u64 = docs.values().map(|d| d.length).sum();
                if used - old_length + doc.length > quota {
                    return Err(Error::new(507, "account storage quota exceeded"));
                }
                let tag = doc.version.clone();
                let created = docs.insert(path.clone(), doc).is_none();
                Ok((tag, created))
            } else {
                let old = s
                    .docs_mut(user)
                    .remove(&path)
                    .ok_or_else(|| Error::new(404, "document not found"))?;
                Ok((old.version, false))
            }
        })?;
        reply.header("ETag", format!("\"{tag}\""));
        reply.bytes(if created { 201 } else { 200 }, "text/plain", &[]);
        Ok(())
    }

    fn list(&self, req: &Request<'_>, reply: &mut Reply<'_>, user: &str, path: &str) -> Result<()> {
        let (tag, items) = self
            .store
            .read(|s| folder_listing(s.documents.get(user).map(|d| d.as_ref()), user, path));
        reply.header("ETag", format!("\"{tag}\""));
        if matches_etag(req.header("If-None-Match"), &tag, true) {
            reply.bytes(304, "application/ld+json", &[]);
        } else {
            let mut out = Map::new();
            for (name, item) in items {
                let value = match item {
                    FolderItem::Folder(version) => json!({"ETag": version}),
                    FolderItem::Document(doc) => {
                        json!({"ETag":doc.version,"Content-Type":doc.content_type,"Content-Length":doc.length,"Last-Modified":httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(doc.modified))})
                    }
                };
                out.insert(name, value);
            }
            json(reply, 200, &json!({"@context":CONTEXT,"items":out}));
            reply.header("Content-Type", "application/ld+json");
        }
        Ok(())
    }
}

/// The token of an `Authorization: Bearer ...` header. The scheme name is
/// case-insensitive (RFC 9110 11.1); one or more spaces may follow it.
pub fn bearer(header: &str) -> Option<&str> {
    let (scheme, token) = header.split_once(' ')?;
    let token = token.trim_start_matches(' ');
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() && !token.contains(' '))
        .then_some(token)
}

#[cfg(test)]
mod tests {
    #[test]
    fn bearer_scheme_is_case_insensitive() {
        use super::bearer;
        assert_eq!(bearer("Bearer abc"), Some("abc"));
        assert_eq!(bearer("bearer abc"), Some("abc"));
        assert_eq!(bearer("BEARER  abc"), Some("abc"));
        assert_eq!(bearer("Basic abc"), None);
        assert_eq!(bearer("Bearer"), None);
        assert_eq!(bearer("Bearer "), None);
        assert_eq!(bearer("Bearer a b"), None);
    }
}
