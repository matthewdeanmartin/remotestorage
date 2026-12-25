//! Household remoteStorage firmware for the ESP32-S3 N16R8 DevKitC-1.
//! Build with `make firmware`; see docs/RUNBOOK.md before flashing.
//!
//! One HTTPS listener serves five origins by host name:
//! `remotestorage.local` (manager, WebFinger, sign-in and consent),
//! `rs-storage.local` (the storage API), `rs-notes.local` and
//! `rs-author.local` (the bundled mini apps) and `rs-pages.local`
//! (published pages). Documents live in FAT files, metadata in NVS.
#[cfg(not(target_os = "espidf"))]
compile_error!("build the firmware with `make firmware` (Xtensa target, --features esp32)");

use esp_idf_svc::hal::{cpu::Core, peripherals::Peripherals};
use esp_idf_svc::sys;
use household_remotestorage::board::{Aliases, NvsRecords};
use household_remotestorage::router::HostRouter;
use household_remotestorage::store::Store;
use household_remotestorage::{origins, App, Limits, Settings};
use miniframework::esp::{self, BoardConfig, Led};
use miniframework::mux;
use miniframework::{Config, Site};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HOSTNAME: &str = "remotestorage";
const ALIASES: [&str; 4] = ["rs-storage", "rs-notes", "rs-author", "rs-pages"];
/// The NVS data partition holding records (partitions.csv), and its namespace.
const RECORDS: &str = "rsdb";

/// Mounts the `storage` partition at /data (FAT on wear levelling),
/// allowing formatting only for explicit first installs. Long names hold blob hashes.
fn mount_storage() -> Result<(), std::io::Error> {
    let config = sys::esp_vfs_fat_mount_config_t {
        format_if_mount_failed: option_env!("RS_INITIALIZE_STORAGE") == Some("yes"),
        // Downloads in flight (one per connection), plus an upload.
        max_files: 12,
        allocation_unit_size: 4096,
        ..Default::default()
    };
    let mut handle: sys::wl_handle_t = sys::WL_INVALID_HANDLE as sys::wl_handle_t;
    // SAFETY: static NUL-terminated names and a valid config.
    let err = unsafe {
        sys::esp_vfs_fat_spiflash_mount_rw_wl(
            c"/data".as_ptr(),
            c"storage".as_ptr(),
            &config,
            &mut handle,
        )
    };
    if err != sys::ESP_OK {
        return Err(std::io::Error::other(format!("mount /data: error {err}")));
    }
    let (mut total, mut free) = (0u64, 0u64);
    unsafe { sys::esp_vfs_fat_info(c"/data".as_ptr(), &mut total, &mut free) };
    log::info!(
        "storage mounted at /data: {} KiB free of {} KiB",
        free / 1024,
        total / 1024
    );
    Ok(())
}

/// Tokens and sessions expire by the clock, and documents record when they
/// changed: wait (briefly) for SNTP before serving.
fn wait_for_clock() {
    let started = Instant::now();
    let sane = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .is_ok_and(|d| d.as_secs() > 1_767_225_600) // 2026-01-01
    };
    while !sane() && started.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(250));
    }
    if sane() {
        log::info!("clock set after {} ms", started.elapsed().as_millis());
    } else {
        log::warn!("clock not set after 30 s; timestamps are wrong until SNTP answers");
    }
}

fn origin(name: &str) -> url::Url {
    url::Url::parse(&format!("https://{name}.local")).expect("origin")
}

fn main() {
    if let Err(e) = run() {
        esp::fail(&e.to_string());
    }
}

fn run() -> Result<(), esp::Error> {
    esp::init();
    // boardsafe refuses to install an image without this board's marker.
    esp::board_marker("REMOTESTORAGE-BOARD:s3:remotestorage.local;");
    let peripherals = Peripherals::take()?;
    let limits = mux::Limits {
        // Browsers and remoteStorage.js keep HTTP/2 connections open; the
        // 8 MiB PSRAM holds a 16 KiB TLS record buffer for each.
        tls_clients: 12,
        http_clients: 2,
        h2_streams: 8,
        handshakes: 3,
        response_budget: 1024 * 1024,
        idle: Duration::from_secs(300),
        request_deadline: Duration::from_secs(10),
    };
    let board = esp::start(
        BoardConfig {
            ssid: env!("RS_WIFI_SSID"),
            password: env!("RS_WIFI_PASSWORD"),
            hostname: HOSTNAME,
            instance: "household remoteStorage",
            cert_pem: concat!(include_str!(concat!(env!("OUT_DIR"), "/server.crt")), "\0")
                .as_bytes(),
            key_pem: concat!(include_str!(concat!(env!("OUT_DIR"), "/server.key")), "\0")
                .as_bytes(),
            ca_pem: Some(concat!(include_str!("../../certs/household-ca.crt"), "\0").as_bytes()),
            limits,
            psram_stacks: true,
            // Keep TLS work off the request loop, including health probes.
            network_core: Some(Core::Core0),
            app_core: Some(Core::Core1),
            serve_stack: 32 * 1024,
            wait_for_wifi: true,
            ntp_server: None,
            saved_wifi: None,
            setup_network: None,
            force_setup: false,
            mdns_https_path: "/",
            led: Some(Led::ws2812(
                peripherals.pins.gpio48,
                [0, 16, 8],
                "remotestorage",
            )),
        },
        peripherals.modem,
    )?;
    mount_storage()?;
    wait_for_clock();

    let mut settings = Settings::local(origin(HOSTNAME).as_str())?;
    settings.storage_origin = origin(ALIASES[0]);
    settings.notes_origin = origin(ALIASES[1]);
    settings.author_origin = origin(ALIASES[2]);
    settings.publish_origin = Some(origin(ALIASES[3]));
    settings.limits = Limits::esp32s3_n16r8();
    // Household boards that cannot do TLS may still connect, with a
    // warning on the consent page (override at build time).
    settings.lan_app_origins = option_env!("RS_LAN_APP_ORIGINS")
        .unwrap_or("http://*.local")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();

    let started = Instant::now();
    let records = NvsRecords::new(board.partition(RECORDS)?, RECORDS, "rs")?;
    let store = Store::open_with(
        Path::new("/data"),
        Box::new(records),
        settings.limits.store_options(),
    )?;
    // Nothing is uploading yet: interrupted uploads and unreferenced blobs go.
    let removed = store.gc()?;
    log::info!(
        "store open in {} ms: {} accounts, {} documents; {removed} stale blobs removed",
        started.elapsed().as_millis(),
        store.read(|s| s.users.len()),
        store.read(|s| s.document_count()),
    );
    let mut app = App::new(store, settings, Arc::new(board.fetch()));
    app.disk_space = Box::new(household_remotestorage::board::fat_space);
    origins::migrate_sessions(&app)?;

    let router = HostRouter::new(Arc::new(app));
    let mut config = Config::new("remotestorage", format!("{HOSTNAME}.local"));
    config.about.links = household_remotestorage::SHOJI_LINKS;
    config.origins.clear();
    config.app_paths = &["/"];
    // Forms and JSON are small; uploads stream (HostRouter::streamed_body).
    config.body_limit = 16 * 1024;
    config.response_limit = 64 * 1024;
    config.cors_methods = "GET, HEAD, PUT, DELETE, OPTIONS, POST";
    config.cors_headers =
        "Authorization, Content-Type, If-Match, If-None-Match, Content-Length, Origin, X-Requested-With";
    config.expose_headers =
        "ETag, Content-Length, Content-Type, Last-Modified, WWW-Authenticate, Retry-After";
    config.ca_der = Some(include_bytes!("../../certs/household-ca.der"));
    config.build = option_env!("RS_BUILD").unwrap_or("dev");
    let site = Site::new(config, router, board.platform(peripherals.temp_sensor));

    let mut aliases = Aliases::new(&ALIASES);
    aliases.refresh();
    let mut last = Instant::now();
    board.serve(site, move |_| {
        if last.elapsed() > Duration::from_secs(5) {
            last = Instant::now();
            aliases.refresh();
        }
    })
}
