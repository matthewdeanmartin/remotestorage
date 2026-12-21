//! Run with cargo test --features ops --test health_perf -- --ignored --nocapture.
//! Bound the comparison to the app's capacity work. No network or real data.
#![cfg(feature = "ops")]
use household_remotestorage::{
    router::HostRouter,
    store::{Document, Store, User},
    App, Limits, Settings,
};
use miniframework::{fetch::PlainFetch, Service};
use std::{hint::black_box, sync::Arc, time::Instant};

#[test]
#[ignore = "desktop capacity benchmark"]
fn health_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = Settings::local("https://remotestorage.local").unwrap();
    settings.limits = Limits::esp32s3_n16r8();
    settings.storage_origin = "https://rs-storage.local".parse().unwrap();
    settings.notes_origin = "https://rs-notes.local".parse().unwrap();
    settings.author_origin = "https://rs-author.local".parse().unwrap();
    let mut app = App::new(
        Store::open(dir.path()).unwrap(),
        settings,
        Arc::new(PlainFetch::default()),
    );
    app.disk_space = Box::new(|| Some((8_000_000, 4_000_000)));
    let app = Arc::new(app);
    let router = HostRouter::new(app.clone());
    for count in [0, 3000] {
        if count > 0 {
            app.store
                .transaction(|s| {
                    for i in 0..8 {
                        let name = format!("user{i}");
                        s.users.insert(
                            name.clone(),
                            User {
                                admin: i == 0,
                                salt: String::new(),
                                password: String::new(),
                                mastodon_id: None,
                                quota: 2 << 20,
                            },
                        );
                        for j in 0..count / 8 {
                            s.docs_mut(&name).insert(
                                format!("notes/{j}"),
                                Document {
                                    blob: "a".repeat(64),
                                    version: j.to_string(),
                                    content_type: "text/plain".into(),
                                    length: 100,
                                    modified: 1,
                                },
                            );
                        }
                    }
                    Ok(())
                })
                .unwrap();
        }
        let checks = router.checks();
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0].value, 50.0);
        assert_eq!(checks[1].value, if count == 0 { 0.0 } else { 100.0 });
        // The old path also graded these numbers after constructing the report.
        // Timing just the report gives a lower bound for the previous cost.
        for report in [true, false] {
            let start = Instant::now();
            for _ in 0..2000 {
                if report {
                    black_box(app.capacity());
                } else {
                    black_box(router.checks());
                }
            }
            eprintln!(
                "{count} docs, full report={report}: {} ns/call",
                start.elapsed().as_nanos() / 2000
            );
        }
    }
}
