use household_remotestorage::{
    auth,
    origins::{Endpoint, Surface},
    store::Store,
    transport, App, Settings,
};
use miniframework::fetch::PlainFetch;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use url::Url;

struct Binding {
    addr: String,
    origin: Url,
}
fn binding(prefix: &str, default: &str) -> Result<Binding, Box<dyn std::error::Error>> {
    let addr = std::env::var(format!("{prefix}_ADDR")).unwrap_or_else(|_| default.into());
    let raw =
        std::env::var(format!("{prefix}_ORIGIN")).unwrap_or_else(|_| format!("http://{addr}"));
    Ok(Binding {
        addr,
        origin: Settings::local(&raw)?.origin,
    })
}
fn listen(binding: &Binding) -> std::io::Result<TcpListener> {
    if binding.origin.scheme() != "http"
        || !household_remotestorage::origins::loopback(&binding.origin)
    {
        return Err(std::io::Error::other(
            "Desktop endpoints require HTTP loopback origins",
        ));
    }
    let listener = TcpListener::bind(&binding.addr)?;
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(std::io::Error::other(
            "Desktop endpoints bind loopback only",
        ));
    }
    Ok(listener)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manager = binding("RS", "127.0.0.10:8100")?;
    let storage = binding("RS_STORAGE", "127.0.0.2:8097")?;
    let notes = binding("RS_NOTES", "127.0.0.3:8098")?;
    let author = binding("RS_AUTHOR", "127.0.0.4:8099")?;
    let publishing = binding("RS_PUBLISH", "127.0.0.1:8096")?;
    let legacy = binding("RS_LEGACY", "127.0.0.1:8095")?;
    let all = [&manager, &storage, &notes, &author, &publishing];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            if a.origin.host_str() == b.origin.host_str() {
                return Err("Manager, storage, mini apps, and published pages must use distinct cookie hosts".into());
            }
        }
    }
    if manager.origin.host_str() == legacy.origin.host_str() {
        return Err("The manager must use a fresh host distinct from the old shared origin".into());
    }
    let mut settings = Settings::local(manager.origin.as_str())?;
    settings.storage_origin = storage.origin.clone();
    settings.notes_origin = notes.origin.clone();
    settings.author_origin = author.origin.clone();
    settings.publish_origin = Some(publishing.origin.clone());
    settings.legacy_origin = Some(legacy.origin.clone());
    if let Ok(origin) = std::env::var("RS_MASTODON_ORIGIN") {
        settings.mastodon = Some(auth::Mastodon {
            origin: Settings::local(&origin)?.origin,
            client_id: std::env::var("RS_MASTODON_CLIENT_ID")?,
            client_secret: std::env::var("RS_MASTODON_CLIENT_SECRET")?,
        });
    }
    if let Ok(list) = std::env::var("RS_LAN_APP_ORIGINS") {
        settings.lan_app_origins = list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    let mut fetch = PlainFetch::default();
    if let Ok(path) = std::env::var("RS_MASTODON_CA_DER") {
        fetch.roots.push(std::fs::read(path)?);
    }
    let root = std::env::var("RS_DATA").unwrap_or_else(|_| ".local/data".into());
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("restore-backup") && args.len() == 3 {
        if !std::path::Path::new(&args[1])
            .join("manifest.json")
            .is_file()
        {
            return Err("Backup manifest missing".into());
        }
        Store::open(&args[1])?.backup(std::path::Path::new(&args[2]))?;
        println!("Verified backup restored to a new directory; set RS_DATA to that directory.");
        return Ok(());
    }
    let app = App::new(Store::open(root)?, settings, Arc::new(fetch));
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str){
        Some("add-user") if args.len()==2=>{
            let password=std::env::var("RS_PASSWORD").map_err(|_|"Set RS_PASSWORD; passwords are not command arguments")?;
            let quota=match std::env::var("RS_QUOTA_BYTES"){Ok(q)=>q.parse()?,Err(_)=>app.default_quota()};
            auth::create_user(&app,&args[1],&password,std::env::var("RS_MASTODON_ACCOUNT_ID").ok(),quota)?;
            println!("Created household account {}",args[1]);
        }
        Some("users") if args.len()==1=>app.store.read(|s|{for name in s.users.keys(){println!("{name}");}}),
        Some("backup") if args.len()==2=>{app.store.backup(std::path::Path::new(&args[1]))?;println!("Verified backup created");}
        Some("maintain") if args.len()==1=>println!("Removed {} unreferenced blobs", app.store.maintenance()?),
        Some("stats") if args.len()==1=>app.store.read(|s|println!("{}",serde_json::json!({"accounts":s.users.len(),"documents":s.documents.values().map(|d|d.len()).sum::<usize>(),"live_bytes":s.documents.values().flat_map(|d|d.values()).map(|d|d.length).sum::<u64>(),"revisions":s.history.values().map(|v|v.len()).sum::<usize>(),"history_bytes":s.history.values().flatten().map(|v|v.document.length).sum::<u64>(),"sessions":s.sessions.len(),"grants":s.grants.len()}))),
        Some("gc") if args.len()==1=>println!("Removed {} unreferenced blobs",app.store.gc()?),
        Some("verify") if args.len()==1=>{let problems=app.store.verify()?;for p in &problems{println!("{p}");}if !problems.is_empty(){return Err(format!("{} blob problem(s)",problems.len()).into());}println!("All documents and revisions verified");}
        Some("link-mastodon") if args.len()==2=>{auth::link_mastodon(&app,&args[1],&std::env::var("RS_MASTODON_ACCOUNT_ID")?)?;println!("Linked Mastodon identity for {}",args[1]);}
        Some("reset-password") if args.len()==2=>{auth::reset_password(&app,&args[1],&std::env::var("RS_PASSWORD")?)?;println!("Reset password and revoked sessions/app grants for {}",args[1]);}
        None|Some("serve") if args.len()<=1=>{
            let manager_listener=listen(&manager)?;
            let storage_listener=listen(&storage)?;let notes_listener=listen(&notes)?;let author_listener=listen(&author)?;
            let publisher_listener=listen(&publishing)?;let legacy_listener=listen(&legacy)?;
            household_remotestorage::origins::migrate_sessions(&app)?;
            let shared=Arc::new(app);let shutdown=Arc::new(AtomicBool::new(false));
            let signal=shutdown.clone();ctrlc::set_handler(move||signal.store(true,Ordering::Relaxed))?;
            let mut workers=Vec::new();
            for (surface,origin,listener) in [(Surface::Storage,&storage.origin,storage_listener),(Surface::Notes,&notes.origin,notes_listener),(Surface::Author,&author.origin,author_listener),(Surface::Legacy,&legacy.origin,legacy_listener)]{
                let site=Endpoint{shared:shared.clone(),surface}.site(origin);let signal=shutdown.clone();
                workers.push(std::thread::spawn(move||transport::serve(Arc::new(site),listener,signal)));
            }
            let publisher=household_remotestorage::publishing::Publisher{storage:shared.clone()}.site(publishing.origin.authority());
            let signal=shutdown.clone();workers.push(std::thread::spawn(move||transport::serve(Arc::new(publisher),publisher_listener,signal)));
            println!("Manager: {} | Storage: {} | Notes: {} | Author: {} | Publishing: {}",manager.origin,storage.origin,notes.origin,author.origin,publishing.origin);
            let manager_site=Endpoint{shared,surface:Surface::Manager}.site(&manager.origin);
            let result=transport::serve(Arc::new(manager_site),manager_listener,shutdown.clone());shutdown.store(true,Ordering::Relaxed);
            for worker in workers{worker.join().map_err(|_|"endpoint thread panicked")??;}result?;
        }
        _=>return Err("Usage: remotestorage [serve | add-user USERNAME | users | link-mastodon USERNAME | reset-password USERNAME | gc | verify | maintain | stats | backup NEW_DIRECTORY | restore-backup SOURCE NEW_DIRECTORY]".into()),
    }
    Ok(())
}
