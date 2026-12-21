use household_remotestorage::store::{Grant, Store, User};
use household_remotestorage::{digest, now, protocol, transport, App, Settings};
use miniframework::{fetch::PlainFetch, http, site::Scratch, Site};
use serde_json::Value;
use std::io::{Cursor, Read};
use std::sync::Arc;
use std::time::Instant;

struct Fixture {
    dir: tempfile::TempDir,
    site: Site<App>,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = App::new(
            Store::open(dir.path()).unwrap(),
            Settings::local("http://127.0.0.1:8095").unwrap(),
            Arc::new(PlainFetch::default()),
        );
        app.store
            .transaction(|s| {
                for name in ["alice", "bob"] {
                    s.users.insert(
                        name.into(),
                        User {
                            admin: false,
                            salt: "test".into(),
                            password: "test".into(),
                            mastodon_id: None,
                            quota: 1024,
                        },
                    );
                    s.grants.insert(
                        digest(name.as_bytes()),
                        Grant {
                            credential_id: "test".into(),
                            user: name.into(),
                            client: "https://app.example".into(),
                            scopes: vec!["*:rw".into()],
                            expires: now() + 3600,
                            ..Default::default()
                        },
                    );
                }
                s.grants.insert(
                    digest(b"readonly"),
                    Grant {
                        credential_id: "test".into(),
                        user: "alice".into(),
                        client: "https://app.example".into(),
                        scopes: vec!["notes:r".into()],
                        expires: now() + 3600,
                        ..Default::default()
                    },
                );
                Ok(())
            })
            .unwrap();
        Self {
            dir,
            site: app.site(),
        }
    }
    fn call(&self, method: &str, path: &str, token: &str, extra: &str, body: &[u8]) -> Wire {
        let auth = if token.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {token}\r\n")
        };
        let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:8095\r\nContent-Length: {}\r\n{auth}{extra}\r\n",body.len()).into_bytes();
        raw.extend(body);
        let req = http::parse(&raw, 1024 * 1024).unwrap().unwrap();
        let mut res = self.site.respond(&req, false, &mut Scratch::new(65536));
        let mut bytes = Vec::new();
        while !res.send(&mut bytes, Instant::now()).unwrap() {}
        let split = bytes.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
        Wire {
            status: res.status,
            head: String::from_utf8(bytes[..split].to_vec()).unwrap(),
            body: bytes[split..].to_vec(),
        }
    }
    fn put(&self, path: &str, extra: &str, body: &[u8]) -> Wire {
        self.call(
            "PUT",
            path,
            "alice",
            &format!("Content-Type: text/plain\r\n{extra}"),
            body,
        )
    }
}
struct Wire {
    status: u16,
    head: String,
    body: Vec<u8>,
}
impl Wire {
    fn header(&self, name: &str) -> &str {
        self.head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.eq_ignore_ascii_case(name)).then_some(v.trim())
            })
            .unwrap_or("")
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

#[test]
fn byte_metadata_head_and_no_dynamic_compression() {
    let f = Fixture::new();
    let body = [0, 255, 1, 128];
    let put = f.put("/storage/alice/notes/a", "If-None-Match: *\r\n", &body);
    assert_eq!(put.status, 201);
    let get = f.call(
        "GET",
        "/storage/alice/notes/a",
        "alice",
        "Accept-Encoding: gzip\r\n",
        &[],
    );
    assert_eq!(get.body, body);
    assert_eq!(get.header("ETag"), put.header("ETag"));
    assert_eq!(get.header("Content-Encoding"), "");
    assert_eq!(get.header("Cache-Control"), "no-cache, private");
    let head = f.call("HEAD", "/storage/alice/notes/a", "alice", "", &[]);
    assert!(head.body.is_empty());
    assert_eq!(head.header("Content-Length"), "4");
    assert!(!head.header("Last-Modified").is_empty());
}

#[test]
fn conditional_writes_delete_and_read_validation() {
    let f = Fixture::new();
    let p = "/storage/alice/notes/a";
    assert_eq!(f.put(p, "If-Match: *\r\n", b"a").status, 412);
    let first = f.put(p, "If-None-Match: *\r\n", b"a");
    assert_eq!(f.put(p, "If-None-Match: *\r\n", b"b").status, 412);
    assert_eq!(f.put(p, "If-Match: \"wrong\"\r\n", b"b").status, 412);
    let second = f.put(p, &format!("If-Match: {}\r\n", first.header("ETag")), b"b");
    assert_eq!(second.status, 200);
    assert_ne!(first.header("ETag"), second.header("ETag"));
    let cached = f.call(
        "GET",
        p,
        "alice",
        &format!("If-None-Match: \"other\", W/{}\r\n", second.header("ETag")),
        &[],
    );
    assert_eq!(cached.status, 304);
    assert!(cached.body.is_empty());
    assert_eq!(
        f.call(
            "DELETE",
            p,
            "alice",
            &format!("If-Match: {}\r\n", first.header("ETag")),
            &[]
        )
        .status,
        412
    );
    let deleted = f.call(
        "DELETE",
        p,
        "alice",
        &format!("If-Match: {}\r\n", second.header("ETag")),
        &[],
    );
    assert_eq!(deleted.status, 200);
    assert_eq!(deleted.header("ETag"), second.header("ETag"));
    assert_eq!(f.call("GET", p, "alice", "", &[]).status, 404);
}

#[test]
fn listings_track_ancestors_and_remove_empty_subtrees() {
    let f = Fixture::new();
    let root = "/storage/alice/";
    let empty = f.call("GET", root, "alice", "", &[]);
    assert_eq!(empty.json()["items"], serde_json::json!({}));
    let p = f.put("/storage/alice/notes/deep/a", "", b"hello");
    let first = f.call("GET", root, "alice", "", &[]);
    assert_ne!(first.header("ETag"), empty.header("ETag"));
    assert!(first.json()["items"]["notes/"]["ETag"].is_string());
    let list = f.call("GET", "/storage/alice/notes/deep/", "alice", "", &[]);
    assert_eq!(list.header("Content-Type"), "application/ld+json");
    assert_eq!(list.json()["@context"], protocol::CONTEXT);
    assert_eq!(list.json()["items"]["a"]["Content-Length"], 5);
    assert_eq!(
        format!(
            "\"{}\"",
            list.json()["items"]["a"]["ETag"].as_str().unwrap()
        ),
        p.header("ETag")
    );
    f.call("DELETE", "/storage/alice/notes/deep/a", "alice", "", &[]);
    assert_eq!(
        f.call("GET", root, "alice", "", &[]).json()["items"],
        serde_json::json!({})
    );
}

#[test]
fn isolation_scope_and_public_document_exception() {
    let f = Fixture::new();
    f.put("/storage/alice/notes/a", "", b"private");
    f.put("/storage/alice/public/notes/a", "", b"public");
    assert_eq!(
        f.call("GET", "/storage/alice/notes/a", "bob", "", &[])
            .status,
        403
    );
    assert_eq!(
        f.call("GET", "/storage/alice/notes/a", "", "", &[]).status,
        401
    );
    assert_eq!(
        f.call("GET", "/storage/alice/notes/a", "readonly", "", &[])
            .status,
        200
    );
    assert_eq!(
        f.call(
            "PUT",
            "/storage/alice/notes/a",
            "readonly",
            "Content-Type: text/plain\r\n",
            b"x"
        )
        .status,
        403
    );
    assert_eq!(
        f.call("GET", "/storage/alice/", "readonly", "", &[]).status,
        403
    );
    assert_eq!(
        f.call("GET", "/storage/alice/notes-other/a", "readonly", "", &[])
            .status,
        403
    );
    assert_eq!(
        f.call("GET", "/storage/alice/public/notes/", "", "", &[])
            .status,
        401
    );
    let public = f.call("GET", "/storage/alice/public/notes/a", "", "", &[]);
    assert_eq!(public.body, b"public");
    assert_eq!(public.header("Cache-Control"), "no-cache, public");
}

#[test]
fn malformed_paths_cannot_escape_or_change_scope() {
    let f = Fixture::new();
    for path in [
        "notes/../secret",
        "notes/%2e%2e/secret",
        "notes%2fsecret/a",
        "notes/%00",
        "notes//a",
        "notes/%zz",
        "notes/%ff",
        "/",
    ] {
        assert_eq!(
            f.put(&format!("/storage/alice/{path}"), "", b"x").status,
            400,
            "{path}"
        );
    }
    assert_eq!(
        f.put("/storage/alice/notes/hello%20%F0%9F%8C%8D", "", b"ok")
            .status,
        201
    );
    assert_eq!(f.put("/storage/alice/notes/%5Cname", "", b"ok").status, 201); // valid protocol name; never an OS path
}

#[test]
fn conflicts_quota_and_folder_writes() {
    let f = Fixture::new();
    assert_eq!(f.put("/storage/alice/notes", "", b"file").status, 201);
    assert_eq!(f.put("/storage/alice/notes/a", "", b"child").status, 409);
    f.call("DELETE", "/storage/alice/notes", "alice", "", &[]);
    assert_eq!(f.put("/storage/alice/notes/a", "", b"child").status, 201);
    assert_eq!(f.put("/storage/alice/notes", "", b"file").status, 409);
    assert_eq!(f.put("/storage/alice/notes/", "", b"x").status, 400);
    assert_eq!(
        f.put("/storage/alice/too-large", "", &[0; 1024]).status,
        507
    );
    assert_eq!(
        f.call("GET", "/storage/alice/too-large", "alice", "", &[])
            .status,
        404
    );
}

#[test]
fn cors_applies_to_preflight_and_failures() {
    let f = Fixture::new();
    for (method, status) in [("OPTIONS", 204), ("GET", 401)] {
        let r = f.call(
            method,
            "/storage/alice/notes/a",
            "",
            "Origin: https://different.example\r\nAccess-Control-Request-Private-Network: true\r\n",
            &[],
        );
        assert_eq!(r.status, status);
        assert_eq!(r.header("Access-Control-Allow-Origin"), "*");
        assert!(r
            .header("Access-Control-Allow-Headers")
            .contains("If-Match"));
        assert_eq!(r.header("Access-Control-Allow-Private-Network"), "true");
    }
}

#[test]
fn discovery_advertises_correct_protocol_and_pkce() {
    let f = Fixture::new();
    let r = f.call(
        "GET",
        "/.well-known/webfinger?resource=acct:alice@127.0.0.1:8095",
        "",
        "",
        &[],
    );
    assert_eq!(r.status, 200);
    assert_eq!(r.header("Content-Type"), "application/jrd+json");
    assert_eq!(
        r.json()["links"][0]["properties"]["http://remotestorage.io/spec/version"],
        protocol::VERSION
    );
    assert_eq!(
        r.json()["links"][0]["properties"]["http://tools.ietf.org/html/rfc7636"],
        "S256"
    );
    assert_eq!(
        f.call(
            "GET",
            "/.well-known/webfinger?resource=acct:alice@evil.example",
            "",
            "",
            &[]
        )
        .status,
        404
    );
}

#[test]
fn durable_manifest_exclusive_lock_and_integrity() {
    let f = Fixture::new();
    f.put("/storage/alice/notes/a", "", b"persist");
    assert!(Store::open(f.dir.path()).is_err());
    let root = f.dir.path().to_owned();
    drop(f.site);
    let store = Store::open(&root).unwrap();
    let doc = store.read(|s| s.documents["alice"]["notes/a"].clone());
    let mut bytes = Vec::new();
    store.blob(&doc).unwrap().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"persist");
    let before = store.read(|s| s.users.len());
    let result = store.transaction(|s| {
        s.users.clear();
        Err::<(), _>(household_remotestorage::Error::new(400, "abort"))
    });
    assert!(result.is_err());
    assert_eq!(before, store.read(|s| s.users.len()));
    assert!(store.verify().unwrap().is_empty());
    drop(store);
    // Startup no longer hashes every blob (slow on a board): corruption is
    // caught when the document is read, and by `verify`.
    std::fs::write(blob_file(&root, &doc.blob), b"truncated!").unwrap();
    let store = Store::open(&root).unwrap();
    assert!(store.blob(&doc).is_err(), "wrong length is refused on open");
    assert_eq!(store.verify().unwrap().len(), 1);
    std::fs::write(blob_file(&root, &doc.blob), b"PERSIST").unwrap();
    assert_eq!(store.verify().unwrap().len(), 1, "same length, wrong hash");
}

fn blob_file(root: &std::path::Path, id: &str) -> std::path::PathBuf {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(id)
        .unwrap();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    root.join("blobs").join(&hex[..2]).join(&hex[2..])
}

#[test]
fn failed_record_write_keeps_memory_matching_disk() {
    let f = Fixture::new();
    let root = f.dir.path();
    let store = &f.site.service.store;
    let before = store.read(|s| s.users.len());
    // Make one account record impossible to remove.
    let key = household_remotestorage::store::record_key('u', &["alice"]);
    let record = root.join("records").join(&key);
    std::fs::rename(&record, root.join("saved")).unwrap();
    std::fs::create_dir(&record).unwrap();
    std::fs::write(record.join("pin"), b"x").unwrap();
    assert!(store
        .transaction(|s| {
            s.users.clear();
            Ok(())
        })
        .is_err());
    assert_eq!(store.read(|s| s.users.len()), before);
    std::fs::remove_dir_all(&record).unwrap();
    std::fs::rename(root.join("saved"), &record).unwrap();
    drop(f.site);
    let reopened = Store::open(root).unwrap();
    assert_eq!(reopened.read(|s| s.users.len()), before);
}

#[test]
fn schema_one_manifest_migrates_to_records() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let id = digest(b"legacy bytes");
    std::fs::create_dir_all(root.join("blobs")).unwrap();
    std::fs::write(root.join("blobs").join(&id), b"legacy bytes").unwrap();
    let manifest = serde_json::json!({
        "schema": 1, "security_version": 1, "setup_complete": true,
        "users": {"alice": {"admin": true, "salt": "s", "password": "p", "mastodon_id": null, "quota": 1024}},
        "documents": {"alice": {"notes/a": {"blob": id, "version": "v1", "content_type": "text/plain", "length": 12, "modified": 1}}},
        "folders": {"alice": {"": "x", "notes/": "y"}},
        "sessions": {}, "grants": {}
    });
    std::fs::write(root.join("manifest.json"), manifest.to_string()).unwrap();
    let store = Store::open(root).unwrap();
    store.read(|s| {
        assert!(s.setup_complete);
        assert!(s.launchers.is_empty());
        assert_eq!(s.documents["alice"]["notes/a"].version, "v1");
    });
    assert!(store.verify().unwrap().is_empty());
    assert!(!root.join("manifest.json").exists());
    assert!(root.join("manifest.migrated.json").exists());
    drop(store);
    let reopened = Store::open(root).unwrap();
    assert_eq!(reopened.read(|s| s.document_count()), 1);
}

#[test]
fn garbage_collection_keeps_live_blobs_and_retained_revisions() {
    let f = Fixture::new();
    f.put("/storage/alice/notes/a", "", b"old");
    f.put("/storage/alice/notes/a", "", b"new");
    assert_eq!(f.site.service.store.gc().unwrap(), 0);
    assert_eq!(
        f.call("GET", "/storage/alice/notes/a", "alice", "", &[])
            .body,
        b"new"
    );
    assert_eq!(f.site.service.store.gc().unwrap(), 0);
}

#[test]
fn shutdown_joins_workers_and_releases_the_store_lock() {
    let Fixture { dir, site } = Fixture::new();
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal = shutdown.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let thread = std::thread::spawn(move || transport::serve(Arc::new(site), listener, signal));
    shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
    thread.join().unwrap().unwrap();
    assert!(Store::open(dir.path()).is_ok());
}

#[test]
fn conditional_writers_are_serialized() {
    let f = Arc::new(Fixture::new());
    let p = f.put("/storage/alice/notes/a", "", b"initial");
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let workers = (0..2)
        .map(|i| {
            let f = f.clone();
            let b = barrier.clone();
            let tag = p.header("ETag").to_owned();
            std::thread::spawn(move || {
                b.wait();
                f.put(
                    "/storage/alice/notes/a",
                    &format!("If-Match: {tag}\r\n"),
                    &[i],
                )
                .status
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let mut statuses = workers
        .into_iter()
        .map(|w| w.join().unwrap())
        .collect::<Vec<_>>();
    statuses.sort();
    assert_eq!(statuses, vec![200, 412]);
}

#[test]
fn chunked_parser_accepts_extensions_and_checks_framing() {
    let raw = b"PUT /storage/alice/notes/a HTTP/1.1\r\nHost: 127.0.0.1:8095\r\nTransfer-Encoding: chunked\r\nExpect: 100-continue\r\nContent-Type: text/plain\r\n\r\n3;name=value\r\nabc\r\n2\r\nde\r\n0\r\nDigest: ignored\r\n\r\n";
    let mut interim = Vec::new();
    let req = transport::read_request(&mut Cursor::new(raw), 5, &mut interim).unwrap();
    assert_eq!(req.body, b"abcde");
    assert_eq!(interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    assert_eq!(
        transport::read_request(&mut Cursor::new(raw), 4, Vec::new())
            .err()
            .unwrap()
            .status,
        413
    );
    for tail in [
        "Transfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n0\r\n\r\n",
        "Content-Length: 1\r\nContent-Length: 2\r\n\r\nx",
        "Transfer-Encoding: chunked\r\n\r\nZ\r\n",
        "Transfer-Encoding: chunked\r\n\r\n1\r\nx!\n0\r\n\r\n",
    ] {
        let raw = format!("PUT /storage/alice/notes/a HTTP/1.1\r\nHost: x\r\n{tail}");
        assert!(transport::read_request(&mut Cursor::new(raw), 10, Vec::new()).is_err());
    }
}

#[test]
fn scope_parser_rejects_ambiguous_permissions() {
    for s in [
        "",
        "public:rw",
        "notes:w",
        "notes:rw:other",
        "notes-other:rw",
        ":r",
    ] {
        assert!(protocol::scopes(s).is_err(), "{s}");
    }
    assert!(protocol::permits(
        &protocol::scopes("notes:r").unwrap(),
        "public/notes/a",
        false
    ));
    assert!(!protocol::permits(
        &protocol::scopes("notes:r").unwrap(),
        "notes-other/a",
        false
    ));
}

#[test]
fn launchers_are_persistent_owner_scoped_and_separate_from_app_grants() {
    let f = Fixture::new();
    f.site
        .service
        .store
        .transaction(|s| {
            s.sessions.insert(
                digest(b"alice-session"),
                household_remotestorage::store::Session {
                    user: "alice".into(),
                    csrf: "alice-csrf".into(),
                    expires: now() + 3600,
                },
            );
            Ok(())
        })
        .unwrap();
    let headers="Cookie: rs_session=alice-session\r\nOrigin: http://127.0.0.1:8095\r\nX-CSRF-Token: alice-csrf\r\nContent-Type: application/json\r\n";
    let before = f.site.service.store.read(|s| s.grants.len());
    let result = f.call(
        "POST",
        "/manage/launchers",
        "",
        headers,
        br#"{"name":"My notes","url":"https://notes.example/?theme=light"}"#,
    );
    assert_eq!(result.status, 201);
    let id = result.json()["id"].as_str().unwrap().to_owned();
    let list = f.call("GET", "/manage/launchers", "", headers, &[]);
    assert_eq!(list.status, 200);
    assert_eq!(list.json()["apps"][0]["name"], "My notes");
    let target = url::Url::parse(list.json()["apps"][0]["launch_url"].as_str().unwrap()).unwrap();
    assert_eq!(
        target.fragment(),
        Some("remotestorage=alice%40127.0.0.1%3A8095")
    );
    assert_eq!(f.site.service.store.read(|s| s.grants.len()), before);
    assert_eq!(
        f.call("GET", "/manage/launchers?user=bob", "", headers, &[])
            .status,
        403
    );
    assert_eq!(f.call("POST","/manage/launchers","","Cookie: rs_session=alice-session\r\nOrigin: http://127.0.0.1:8095\r\nContent-Type: application/json\r\n",br#"{"name":"No CSRF","url":"https://notes.example/"}"#).status,403);
    let body = serde_json::to_vec(
        &serde_json::json!({"id":id,"name":"Updated","url":"https://notes.example/start"}),
    )
    .unwrap();
    assert_eq!(
        f.call("POST", "/manage/launchers", "", headers, &body)
            .status,
        200
    );
    let root = f.dir.path().to_owned();
    drop(f.site);
    let store = Store::open(&root).unwrap();
    assert_eq!(
        store.read(|s| s.launchers["alice"][&id].name.clone()),
        "Updated"
    );
}

#[test]
fn public_folder_listings_remain_private_even_when_not_modified() {
    let f = Fixture::new();
    f.put("/storage/alice/public/notes/a", "", b"public");
    let listing = f.call("GET", "/storage/alice/public/notes/", "alice", "", &[]);
    assert_eq!(listing.status, 200);
    assert_eq!(listing.header("Cache-Control"), "no-cache, private");
    let conditional = format!(
        "If-None-Match: {}

",
        listing.header("ETag")
    );
    let cached = f.call(
        "GET",
        "/storage/alice/public/notes/",
        "alice",
        &conditional,
        &[],
    );
    assert_eq!(cached.status, 304);
    assert_eq!(cached.header("Cache-Control"), "no-cache, private");
}

#[test]
fn recovery_backup_history_expiry_and_account_deletion() {
    let f = Fixture::new();
    f.put("/storage/alice/notes/a", "", b"first");
    f.put("/storage/alice/notes/a", "", b"second");
    f.call("DELETE", "/storage/alice/notes/a", "alice", "", &[]);
    let store = &f.site.service.store;
    assert_eq!(store.read(|s| s.history["alice"].len()), 2);
    let backup_parent = tempfile::tempdir().unwrap();
    let backup = backup_parent.path().join("snapshot");
    store.backup(&backup).unwrap();
    assert!(store.backup(&backup).is_err());
    let recovered = Store::open(&backup).unwrap();
    recovered.read(|s| {
        assert_eq!(s.history["alice"].len(), 2);
        assert!(s.grants.is_empty());
        assert!(s.sessions.is_empty());
    });
    let mut bytes = Vec::new();
    let old = recovered.read(|s| s.history["alice"][0].document.clone());
    recovered
        .blob(&old)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"first");
    store
        .transaction(|s| {
            for revision in s.history.get_mut("alice").unwrap() {
                revision.archived = 0;
            }
            Ok(())
        })
        .unwrap();
    assert!(store.read(|s| s.history.is_empty()));
    assert_eq!(store.maintenance().unwrap(), 2);
    f.put("/storage/alice/notes/a", "", b"third");
    f.put("/storage/alice/notes/a", "", b"fourth");
    store
        .transaction(|s| {
            s.users.remove("alice");
            s.documents.remove("alice");
            Ok(())
        })
        .unwrap();
    assert!(store.read(|s| !s.history.contains_key("alice")));
}

#[test]
fn history_is_bounded_and_failed_writes_do_not_create_revisions() {
    let f = Fixture::new();
    for n in 0..30 {
        assert!(
            f.put("/storage/alice/notes/a", "", n.to_string().as_bytes())
                .status
                < 300
        );
    }
    assert_eq!(f.site.service.store.read(|s| s.history["alice"].len()), 20);
    assert_eq!(
        f.put("/storage/alice/notes/a", "If-Match: \"wrong\"\r\n", b"bad")
            .status,
        412
    );
    assert_eq!(f.site.service.store.read(|s| s.history["alice"].len()), 20);
    f.site
        .service
        .store
        .transaction(|s| {
            s.users.get_mut("alice").unwrap().quota = 3;
            Ok(())
        })
        .unwrap();
    assert!(
        f.site.service.store.read(|s| s.history["alice"]
            .iter()
            .map(|v| v.document.length)
            .sum::<u64>())
            <= 3
    );
}

#[test]
fn administrators_change_household_settings_and_bad_input_is_refused() {
    let f = Fixture::new();
    f.site
        .service
        .store
        .transaction(|s| {
            s.users.get_mut("alice").unwrap().admin = true;
            s.sessions.insert(
                digest(b"admin-session"),
                household_remotestorage::store::Session {
                    user: "alice".into(),
                    csrf: "csrf".into(),
                    expires: now() + 3600,
                },
            );
            Ok(())
        })
        .unwrap();
    let headers = "Cookie: rs_session=admin-session\r\nOrigin: http://127.0.0.1:8095\r\nX-CSRF-Token: csrf\r\nContent-Type: application/json\r\n";
    let good = br#"{"name":"Martins","default_quota":4096,"lan_app_origins":["HTTP://*.Local","http://10.0.0.5:8080/"]}"#;
    assert_eq!(
        f.call("POST", "/manage/settings", "", headers, good).status,
        200
    );
    let read = f.call("GET", "/manage/settings", "", headers, &[]);
    let v: Value = serde_json::from_slice(&read.body).unwrap();
    assert_eq!(
        v["lan_app_origins"],
        serde_json::json!(["http://*.local", "http://10.0.0.5:8080"])
    );
    assert_eq!(v["defaults"]["default_quota"], 16 * 1024 * 1024);
    for bad in [
        &br#"{"name":"","default_quota":null,"lan_app_origins":null}"#[..],
        br#"{"name":null,"default_quota":-1,"lan_app_origins":null}"#,
        br#"{"name":null,"default_quota":null,"lan_app_origins":["http://*"]}"#,
        br#"{"name":null,"default_quota":null,"lan_app_origins":"http://*.local"}"#,
    ] {
        assert_eq!(
            f.call("POST", "/manage/settings", "", headers, bad).status,
            400
        );
    }
    let no_csrf = "Cookie: rs_session=admin-session\r\nOrigin: http://127.0.0.1:8095\r\nContent-Type: application/json\r\n";
    assert_eq!(
        f.call("POST", "/manage/settings", "", no_csrf, good).status,
        403
    );
    let capacity = f.call("GET", "/manage/capacity", "", headers, &[]);
    assert_eq!(capacity.status, 200);
    let c: Value = serde_json::from_slice(&capacity.body).unwrap();
    assert_eq!(c["accounts"], 2);
    let status = f.call("GET", "/manage/status", "", "", &[]);
    let s: Value = serde_json::from_slice(&status.body).unwrap();
    assert_eq!(s["name"], "Martins");
}

fn sign_in(f: &Fixture, user: &str, admin: bool) -> String {
    f.site
        .service
        .store
        .transaction(|s| {
            s.users.get_mut(user).unwrap().admin = admin;
            s.sessions.insert(
                digest(format!("{user}-session").as_bytes()),
                household_remotestorage::store::Session {
                    user: user.into(),
                    csrf: format!("{user}-csrf"),
                    expires: now() + 3600,
                },
            );
            Ok(())
        })
        .unwrap();
    format!("Cookie: rs_session={user}-session\r\nOrigin: http://127.0.0.1:8095\r\nX-CSRF-Token: {user}-csrf\r\nContent-Type: application/json\r\n")
}

#[test]
fn developer_tokens_are_personal_scoped_listed_and_tracked() {
    let f = Fixture::new();
    let alice = sign_in(&f, "alice", true);
    let made = f.call(
        "POST",
        "/manage/tokens",
        "",
        &alice,
        br#"{"label":"chores board","scope":"chores:rw","days":1}"#,
    );
    assert_eq!(made.status, 201);
    let token = serde_json::from_slice::<Value>(&made.body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        f.put("/storage/alice/chores/a", "", b"x").status,
        201,
        "fixture token still works"
    );
    let put = f.call(
        "PUT",
        "/storage/alice/chores/b",
        &token,
        "Content-Type: text/plain\r\n",
        b"y",
    );
    assert_eq!(put.status, 201);
    assert_eq!(
        f.call(
            "PUT",
            "/storage/alice/notes/b",
            &token,
            "Content-Type: text/plain\r\n",
            b"y"
        )
        .status,
        403
    );
    let summary: Value =
        serde_json::from_slice(&f.call("GET", "/manage/summary", "", &alice, &[]).body).unwrap();
    let dev = summary["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["developer"] == true)
        .unwrap();
    assert_eq!(dev["client"], "developer: chores board");
    assert!(dev["last_used"].as_u64().unwrap() >= now() - 5);
    assert!(dev["created"].as_u64().unwrap() >= now() - 5);
    // Personal: not even an administrator mints tokens for someone else.
    assert_eq!(
        f.call(
            "POST",
            "/manage/tokens?user=bob",
            "",
            &alice,
            br#"{"label":"x","scope":"chores:rw","days":1}"#
        )
        .status,
        403
    );
    for bad in [
        &br#"{"label":"","scope":"chores:rw","days":1}"#[..],
        br#"{"label":"x","scope":"chores","days":1}"#,
        br#"{"label":"x","scope":"chores:rw","days":31}"#,
    ] {
        assert_eq!(
            f.call("POST", "/manage/tokens", "", &alice, bad).status,
            400
        );
    }
}

#[test]
fn access_can_be_narrowed_but_never_widened_from_the_manager() {
    let f = Fixture::new();
    let alice = sign_in(&f, "alice", false);
    let id = digest(b"alice");
    assert_eq!(
        f.call(
            "POST",
            "/manage/grant",
            "",
            &alice,
            format!(r#"{{"id":"{id}","scopes":["*:r"]}}"#).as_bytes()
        )
        .status,
        200
    );
    assert_eq!(
        f.put("/storage/alice/notes/a", "", b"x").status,
        403,
        "now read-only"
    );
    assert_eq!(
        f.call("GET", "/storage/alice/notes/", "alice", "", &[])
            .status,
        200
    );
    assert_eq!(
        f.call(
            "POST",
            "/manage/grant",
            "",
            &alice,
            format!(r#"{{"id":"{id}","scopes":["*:rw"]}}"#).as_bytes()
        )
        .status,
        403
    );
    let readonly = digest(b"readonly");
    assert_eq!(
        f.call(
            "POST",
            "/manage/grant",
            "",
            &alice,
            format!(r#"{{"id":"{readonly}","scopes":["photos:r"]}}"#).as_bytes()
        )
        .status,
        403
    );
    // Bob cannot touch Alice's grants.
    let bob = sign_in(&f, "bob", false);
    assert_eq!(
        f.call(
            "POST",
            "/manage/grant",
            "",
            &bob,
            format!(r#"{{"id":"{id}","scopes":["*:r"]}}"#).as_bytes()
        )
        .status,
        404
    );
}

#[test]
fn deleting_a_module_removes_its_private_and_public_documents_only() {
    let f = Fixture::new();
    for path in [
        "chores/a",
        "chores/sub/b",
        "public/chores/c",
        "notes/d",
        "choresx/e",
    ] {
        assert_eq!(
            f.put(&format!("/storage/alice/{path}"), "", b"1").status,
            201,
            "{path}"
        );
    }
    let alice = sign_in(&f, "alice", false);
    let gone = f.call("DELETE", "/manage/module?module=chores", "", &alice, &[]);
    assert_eq!(
        serde_json::from_slice::<Value>(&gone.body).unwrap()["removed"],
        3
    );
    let left: Vec<String> = f
        .site
        .service
        .store
        .read(|s| s.documents["alice"].keys().cloned().collect());
    assert_eq!(left, ["choresx/e", "notes/d"]);
    assert_eq!(
        f.site.service.store.read(|s| s.history["alice"].len()),
        3,
        "restorable from history"
    );
    for bad in ["public", "", "../x", "Chores"] {
        assert_eq!(
            f.call(
                "DELETE",
                &format!("/manage/module?module={bad}"),
                "",
                &alice,
                &[]
            )
            .status,
            400,
            "{bad}"
        );
    }
}

#[test]
fn export_streams_a_zip_of_every_document_with_an_exact_length() {
    let f = Fixture::new();
    f.put("/storage/alice/notes/größe.txt", "", b"hello");
    f.put("/storage/alice/public/site/index.html", "", b"<p>hi</p>");
    let alice = sign_in(&f, "alice", false);
    let zip = f.call("GET", "/manage/export", "", &alice, &[]);
    assert_eq!(zip.status, 200);
    assert_eq!(zip.header("Content-Type"), "application/zip");
    assert_eq!(
        zip.header("Content-Length").parse::<usize>().unwrap(),
        zip.body.len()
    );
    let end = &zip.body[zip.body.len() - 22..];
    assert_eq!(
        u16::from_le_bytes([end[10], end[11]]),
        3,
        "manifest + 2 documents"
    );
    let text = String::from_utf8_lossy(&zip.body);
    assert!(text.contains("documents/notes/größe.txt") && text.contains("hello"));
    assert_eq!(
        f.call("GET", "/manage/export?user=bob", "", &alice, &[])
            .status,
        403
    );
}

#[test]
fn invites_create_an_account_once_and_respect_presets() {
    let f = Fixture::new();
    let admin = sign_in(&f, "alice", true);
    let made = f.call(
        "POST",
        "/manage/invites",
        "",
        &admin,
        br#"{"username":"kid","admin":false,"days":7}"#,
    );
    assert_eq!(made.status, 201);
    let token = serde_json::from_slice::<Value>(&made.body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let info = f.call("GET", &format!("/manage/invite?token={token}"), "", "", &[]);
    let v: Value = serde_json::from_slice(&info.body).unwrap();
    assert_eq!(
        (v["username"].as_str(), v["admin"].as_bool()),
        (Some("kid"), Some(false))
    );
    let origin = "Origin: http://127.0.0.1:8095\r\nContent-Type: application/json\r\n";
    let join =
        |name: &str| format!(r#"{{"invite":"{token}","username":"{name}","password":"1234"}}"#);
    assert_eq!(
        f.call("POST", "/manage/join", "", origin, join("other").as_bytes())
            .status,
        400,
        "preset username"
    );
    let joined = f.call("POST", "/manage/join", "", origin, join("kid").as_bytes());
    assert_eq!(joined.status, 201);
    assert!(joined.header("Set-Cookie").starts_with("rs_session="));
    assert!(f
        .site
        .service
        .store
        .read(|s| s.users.contains_key("kid") && !s.users["kid"].admin));
    assert_eq!(
        f.call("POST", "/manage/join", "", origin, join("kid").as_bytes())
            .status,
        404,
        "single use"
    );
    assert_eq!(
        f.call("GET", &format!("/manage/invite?token={token}"), "", "", &[])
            .status,
        404
    );
    // Cross-site joins are refused; members cannot invite.
    let evil = "Origin: https://evil.example\r\nContent-Type: application/json\r\n";
    assert_eq!(
        f.call("POST", "/manage/join", "", evil, join("x").as_bytes())
            .status,
        403
    );
    let bob = sign_in(&f, "bob", false);
    assert_eq!(
        f.call(
            "POST",
            "/manage/invites",
            "",
            &bob,
            br#"{"username":null,"admin":true,"days":1}"#
        )
        .status,
        403
    );
    // An expired invite is refused.
    let open = f.call(
        "POST",
        "/manage/invites",
        "",
        &admin,
        br#"{"username":null,"admin":false,"days":1}"#,
    );
    let token2 = serde_json::from_slice::<Value>(&open.body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    f.site
        .service
        .store
        .transaction(|s| {
            for i in s.invites.values_mut() {
                i.expires = now() - 1;
            }
            Ok(())
        })
        .unwrap();
    let late = format!(r#"{{"invite":"{token2}","username":"late","password":"1234"}}"#);
    assert_eq!(
        f.call("POST", "/manage/join", "", origin, late.as_bytes())
            .status,
        404
    );
}

#[test]
fn the_activity_log_records_actions_and_shows_members_only_their_own() {
    let f = Fixture::new();
    let admin = sign_in(&f, "alice", true);
    f.call(
        "POST",
        "/manage/user?user=bob",
        "",
        &admin,
        br#"{"quota":2048}"#,
    );
    f.call(
        "POST",
        "/manage/revoke?user=bob",
        "",
        &admin,
        format!(r#"{{"id":"{}"}}"#, digest(b"bob")).as_bytes(),
    );
    // Failed sign-ins: the 1st and 10th are logged, not every one.
    let origin = "Origin: http://127.0.0.1:8095\r\nContent-Type: application/json\r\n";
    for _ in 0..12 {
        f.call(
            "POST",
            "/manage/login",
            "",
            origin,
            br#"{"username":"bob","password":"wrong"}"#,
        );
    }
    let all: Value = serde_json::from_slice(
        &f.call("GET", "/manage/activity?all=1", "", &admin, &[])
            .body,
    )
    .unwrap();
    let kinds: Vec<&str> = all["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"account-changed") && kinds.contains(&"app-revoked"),
        "{kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == "sign-in-failed").count(),
        2,
        "12 attempts: the 1st and 10th are logged (the budget refuses the last two)"
    );
    let bob = sign_in(&f, "bob", false);
    assert_eq!(
        f.call("GET", "/manage/activity?all=1", "", &bob, &[])
            .status,
        403
    );
    let own: Value =
        serde_json::from_slice(&f.call("GET", "/manage/activity", "", &bob, &[]).body).unwrap();
    assert!(own["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["account"] == "bob" || e["actor"] == "bob"));
    assert!(!own["events"].as_array().unwrap().is_empty());
    // The log survives a restart.
    let root = f.dir.path().to_owned();
    drop(f.site);
    let store = Store::open(&root).unwrap();
    assert!(store.read(|s| s.events.values().any(|e| e.kind == "app-revoked")));
}

#[test]
fn trash_lists_deleted_documents_and_emptying_it_keeps_live_history() {
    let f = Fixture::new();
    f.put("/storage/alice/notes/kept", "", b"v1");
    f.put("/storage/alice/notes/kept", "", b"v2");
    f.put("/storage/alice/notes/gone", "", b"bye");
    assert_eq!(
        f.call("DELETE", "/storage/alice/notes/gone", "alice", "", &[])
            .status,
        200
    );
    let alice = sign_in(&f, "alice", false);
    let summary: Value =
        serde_json::from_slice(&f.call("GET", "/manage/summary", "", &alice, &[]).body).unwrap();
    assert_eq!(summary["history"]["count"], 20);
    let emptied: Value =
        serde_json::from_slice(&f.call("DELETE", "/manage/trash", "", &alice, &[]).body).unwrap();
    assert_eq!(emptied["removed"], 1);
    let paths: Vec<String> = f
        .site
        .service
        .store
        .read(|s| s.history["alice"].iter().map(|r| r.path.clone()).collect());
    assert_eq!(paths, ["notes/kept"], "the live document's history stays");
    assert_eq!(
        f.call("DELETE", "/manage/history?path=notes/kept", "", &alice, &[])
            .status,
        200
    );
    assert!(f
        .site
        .service
        .store
        .read(|s| !s.history.contains_key("alice")));
}

#[test]
fn request_logs_are_per_grant_and_owner_only() {
    let f = Fixture::new();
    f.put("/storage/alice/notes/a", "", b"x");
    f.call("GET", "/storage/alice/notes/missing", "alice", "", &[]);
    let alice = sign_in(&f, "alice", false);
    let id = digest(b"alice");
    let log: Value = serde_json::from_slice(
        &f.call("GET", &format!("/manage/requests?id={id}"), "", &alice, &[])
            .body,
    )
    .unwrap();
    let entries = log["requests"].as_array().unwrap();
    assert_eq!(
        (entries[0]["method"].as_str(), entries[0]["status"].as_u64()),
        (Some("GET"), Some(404)),
        "newest first"
    );
    assert_eq!(
        (entries[1]["method"].as_str(), entries[1]["status"].as_u64()),
        (Some("PUT"), Some(201))
    );
    assert_eq!(entries[1]["path"], "alice/notes/a");
    let bob = sign_in(&f, "bob", false);
    assert_eq!(
        f.call("GET", &format!("/manage/requests?id={id}"), "", &bob, &[])
            .status,
        404
    );
}
