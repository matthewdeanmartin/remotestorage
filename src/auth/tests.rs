use super::*;
use crate::store::Store;
use crate::Settings;
use miniframework::fetch::PlainFetch;
use std::sync::Arc;

fn fixture() -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(
        Store::open(dir.path()).unwrap(),
        Settings::local("http://127.0.0.1:8095").unwrap(),
        Arc::new(PlainFetch::default()),
    );
    (dir, app)
}
fn grant(user: &str) -> Grant {
    Grant {
        credential_id: "test".into(),
        user: user.into(),
        client: "https://example.com".into(),
        scopes: vec!["notes:rw".into()],
        expires: now() + 3600,
        ..Default::default()
    }
}

#[test]
fn old_authorizations_cannot_survive_password_reset_or_account_recreation() {
    let (_dir, app) = fixture();
    create_user(&app, "alice", "1234", None, 100).unwrap();
    let mut pending = grant("alice");
    pending.credential_id = app.store.read(|s| s.users["alice"].salt.clone());
    reset_password(&app, "alice", "abcd").unwrap();
    assert!(app.issue(pending).is_err());
    let mut pending = grant("alice");
    pending.credential_id = app.store.read(|s| s.users["alice"].salt.clone());
    app.store
        .transaction(|s| {
            s.users.remove("alice");
            Ok(())
        })
        .unwrap();
    create_user(&app, "alice", "abcd", None, 100).unwrap();
    assert!(app.issue(pending).is_err());
}

#[test]
fn passwords_are_salted_and_reset_revokes_only_the_owners_authority() {
    let (_dir, app) = fixture();
    let password = "a long household password";
    create_user(&app, "alice", password, None, 100).unwrap();
    create_user(&app, "bob", password, None, 100).unwrap();
    app.store.read(|s| {
        assert_ne!(s.users["alice"].salt, s.users["bob"].salt);
        assert_ne!(s.users["alice"].password, s.users["bob"].password);
        assert_ne!(s.users["alice"].password, password);
    });
    app.store
        .transaction(|s| {
            for user in ["alice", "bob"] {
                s.grants.insert(user.into(), grant(user));
                s.sessions.insert(
                    user.into(),
                    Session {
                        user: user.into(),
                        csrf: "test".into(),
                        expires: now() + 3600,
                    },
                );
            }
            Ok(())
        })
        .unwrap();
    reset_password(&app, "alice", "a different household password").unwrap();
    app.store.read(|s| {
        assert!(!s.grants.contains_key("alice"));
        assert!(!s.sessions.contains_key("alice"));
        assert!(s.grants.contains_key("bob"));
        assert!(s.sessions.contains_key("bob"));
        let u = &s.users["alice"];
        assert_eq!(
            u.password,
            password_hash("a different household password", &u.salt)
        );
    });
}

#[test]
fn mastodon_mapping_binds_both_instance_and_stable_id() {
    let (_dir, mut app) = fixture();
    create_user(&app, "alice", "a household password", None, 100).unwrap();
    assert!(link_mastodon(&app, "alice", "42").is_err());
    app.settings.mastodon = Some(Mastodon {
        origin: Url::parse("https://one.example").unwrap(),
        client_id: "id".into(),
        client_secret: "secret".into(),
    });
    link_mastodon(&app, "alice", "42").unwrap();
    app.store.read(|s| {
        assert_eq!(
            s.users["alice"].mastodon_id.as_deref(),
            Some("https://one.example#42")
        )
    });
    app.settings.mastodon.as_mut().unwrap().origin = Url::parse("https://two.example").unwrap();
    let other = mastodon_subject(&app, "42").unwrap();
    assert!(!app.store.read(|s| s
        .users
        .values()
        .any(|u| u.mastodon_id.as_ref() == Some(&other))));
}

#[test]
fn authorization_rejects_dangerous_redirects_and_weak_pkce() {
    let settings = crate::Settings::local("http://127.0.0.1:8095").unwrap();
    for redirect in [
        "javascript:alert(1)",
        "https://user:pass@example.com/",
        "https://example.com/#token",
        "http://household.local/",
        "//example.com/",
    ] {
        let p = BTreeMap::from([
            ("redirect_uri".into(), redirect.into()),
            ("response_type".into(), "token".into()),
            ("scope".into(), "notes:rw".into()),
        ]);
        assert!(
            authorization(&p, &settings.lan_app_origins).is_err(),
            "{redirect}"
        );
    }
    let mut p = BTreeMap::from([
        ("redirect_uri".into(), "https://example.com/callback".into()),
        ("response_type".into(), "code".into()),
        ("scope".into(), "notes:rw".into()),
        ("code_challenge".into(), "a".repeat(43)),
        ("code_challenge_method".into(), "plain".into()),
    ]);
    assert!(authorization(&p, &settings.lan_app_origins).is_err());
    p.insert("code_challenge_method".into(), "S256".into());
    assert!(authorization(&p, &settings.lan_app_origins).is_ok());
}

#[test]
fn household_http_apps_connect_only_when_allowed() {
    let mut settings = crate::Settings::local("http://127.0.0.1:8095").unwrap();
    let request = |redirect: &str| {
        BTreeMap::from([
            ("redirect_uri".to_string(), redirect.to_string()),
            ("response_type".to_string(), "token".to_string()),
            ("scope".to_string(), "chores:rw".to_string()),
        ])
    };
    assert!(authorization(&request("http://chores.local/"), &settings.lan_app_origins).is_err());
    settings.lan_app_origins = vec!["http://*.local".into(), "http://192.168.1.50:8080".into()];
    for allowed in [
        "http://chores.local/",
        "http://chores.local:8080/app",
        "http://192.168.1.50:8080/x",
    ] {
        assert!(
            authorization(&request(allowed), &settings.lan_app_origins).is_ok(),
            "{allowed}"
        );
    }
    for refused in [
        "http://local/",
        "http://a.b.local/",
        "http://chores.local.evil.example/",
        "http://evil.example/",
        "http://192.168.1.50/",
        "http://user:pw@chores.local/",
        "ftp://chores.local/",
    ] {
        assert!(
            authorization(&request(refused), &settings.lan_app_origins).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn expired_codes_and_redirect_mismatches_are_rejected_and_consumed() {
    let (_dir, app) = fixture();
    let verifier = "a".repeat(43);
    for (expires, redirect_uri) in [
        (now() - 1, "https://example.com/callback"),
        (now() + 120, "https://evil.example/callback"),
    ] {
        app.codes.lock().unwrap().insert(
            digest(b"code"),
            Code {
                grant: grant("alice"),
                redirect: "https://example.com/callback".into(),
                client_id: "client".into(),
                challenge: digest(verifier.as_bytes()),
                expires,
            },
        );
        let body = miniframework::fetch::form(&[
            ("grant_type", "authorization_code"),
            ("code", "code"),
            ("code_verifier", &verifier),
            ("client_id", "client"),
            ("redirect_uri", redirect_uri),
        ]);
        let headers = vec![(
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        )];
        let req = Request::new("POST", "/oauth/token", &headers, body.as_bytes(), true);
        let (mut body, mut spare) = (Vec::new(), Vec::new());
        let mut reply = Reply::new(&mut body, &mut spare, 65536);
        assert_eq!(app.exchange(&req, &mut reply).unwrap_err().status, 400);
        assert!(app.codes.lock().unwrap().is_empty());
    }
    assert!(app.store.read(|s| s.grants.is_empty()));
}

#[test]
fn expired_sessions_and_login_rate_limits_do_not_fail_open() {
    let (_dir, app) = fixture();
    app.store
        .transaction(|s| {
            s.sessions.insert(
                digest(b"expired"),
                Session {
                    user: "alice".into(),
                    csrf: "csrf".into(),
                    expires: now() - 1,
                },
            );
            Ok(())
        })
        .unwrap();
    let headers = vec![("Cookie".into(), "rs_session=expired".into())];
    let req = Request::new("GET", "/account", &headers, &[], true);
    assert!(app.session(&req).is_err());
    for _ in 0..10 {
        app.login_budget("alice").unwrap();
    }
    assert_eq!(app.login_budget("alice").unwrap_err().status, 429);
    assert!(app.login_budget("bob").is_ok());
}

#[test]
fn lan_patterns_are_validated_and_normalized() {
    use crate::lan_pattern;
    assert_eq!(lan_pattern(" HTTP://*.Local ").unwrap(), "http://*.local");
    assert_eq!(
        lan_pattern("http://chores.local:8080/").unwrap(),
        "http://chores.local:8080"
    );
    for bad in [
        "http://*",
        "http://*.",
        "http://*.lo*cal",
        "https://chores.local",
        "http://chores.local/app",
        "http://u:p@chores.local",
        "chores.local",
        "",
    ] {
        assert!(lan_pattern(bad).is_err(), "{bad}");
    }
}
