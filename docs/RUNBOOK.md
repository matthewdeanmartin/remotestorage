# Runbook: household remoteStorage board

`https://remotestorage.local`: the household's remoteStorage server, a
personal data store that websites and household apps connect to with the
owner's permission. Written for whoever is on call. If you only read one
section, read **[When something is wrong](#when-something-is-wrong)**.

Use Git Bash, from `C:\github\remotestorage`. Every procedure is a `make`
target; `make help` lists them. Nothing here needs PowerShell.

## Quick reference

| | |
|---|---|
| Manager (sign-in, accounts, app grants) | https://remotestorage.local |
| Storage API (what apps talk to) | https://rs-storage.local |
| Bundled mini apps | https://rs-notes.local, https://rs-author.local |
| Published pages | https://rs-pages.local/&lt;user&gt;/ |
| Trust page / CA download (plain HTTP) | http://remotestorage.local/trust |
| Health (for the SRE bot) | https://remotestorage.local/.well-known/ops/health (includes `storage.flash`, `storage.records`, `storage.documents`) |
| Health and capacity, for people | Manager → Server health (administrators) |
| Board facts | https://remotestorage.local/api/v1/sys |
| User address for apps | `<username>@remotestorage.local` |
| Hardware | ESP32-S3 N16R8 DevKitC-1 (16 MB flash, 8 MB octal PSRAM) |
| MAC | `a4:cb:8f:d3:60:38` (`BOARD_MAC` in the Makefile) |
| Address | 192.168.1.168 by DHCP (a reservation is recommended, see below) |
| USB | the socket labelled **USB** (native USB-Serial/JTAG), was COM25 |
| Status LED | WS2812 on GPIO48: Morse "remotestorage" while healthy |
| Certificate | household CA, valid until 2029-02-22, all five names |

**Not the same board as ops-api.local.** That is also an N16R8 DevKitC-1 (MAC
`a4:cb:8f:d5:21:88`). Every write target checks the MAC first and refuses a
mismatch; never override `CONFIRM_MAC` to get past that.

### Commands

| Command | Touches | What it does |
|---|---|---|
| `make board-check` | network, read-only | 15 live checks (TLS for every name, routing, CORS, trust page, health, Shoji capability and sign-in) |
| `RS_CHECK_USER=alice make board-check` | writes then deletes `boardcheck/` | adds the sign-in → grant → write/read/stream/delete → revoke round trip |
| `make -s board-perf` | read-only load test | Verified HTTP/2, cold and resumed connects, 8 streams, bursts of 4/8/12 connections. May evict idle clients. |
| `make monitor PORT=COMn` | serial, read-only | live log; never resets the board |
| `python -X utf8 scripts/monitor.py COMn 30 --reset` | **restarts** | full boot log |
| `make board-mac PORT=COMn` | restarts once | chip, MAC, PSRAM |
| `make board-reset PORT=COMn` | **restarts** | watchdog restart (service back in 10-40 s) |
| `make board-data-backup PORT=COMn` | **~80 s outage** | copies records + documents to `.local/board-backups/` |
| `make board-data-restore PORT=COMn STAMP=…` | **replaces all data** | puts a data backup back |
| `make firmware` | nothing | builds the image (no board access) |
| `make update PORT=COMn` | **~2 min outage** (~45 s with `NO_SAVE=1`) | new app; keeps all data; saves the old app on the PC first |
| `make undo PORT=COMn` | ~45 s outage | puts back the app the last update replaced |
| `make flash PORT=COMn ERASE_EVERYTHING=yes` | **erases everything** | first install / rebuild from scratch only |

Find the port: Git Bash `powershell.exe -NoProfile -Command "Get-CimInstance
Win32_PnPEntity | ? Name -match 'COM\d+' | select Name, DeviceID"`. This
board's port shows `VID_303A&PID_1001`. Its number may change after replugging.

## What runs where

One HTTPS listener (port 443, HTTP/2 + HTTP/1.1) serves five host names. The
`Host` header picks the part of the app; each name is its own browser origin,
so cookies, storage and app identity stay separate exactly as on the desktop.
The board advertises `remotestorage.local` over mDNS and the other four as mDNS
aliases of its own address, refreshed every 5 s if DHCP changes it.

Plain HTTP (port 80) serves only `/trust` and `/ca` (to install the household
CA on a new device) and `/metrics`; everything else answers 403 there.

| Partition | Offset | Size | Holds |
|---|---|---|---|
| nvs | 0x9000 | 24 KiB | Wi-Fi calibration, framework settings |
| phy_init | 0xF000 | 4 KiB | radio calibration |
| ota_0 | 0x10000 | 3 MiB | the firmware (2.1 MB, 68 %) |
| ota_1 | 0x310000 | 3 MiB | spare slot for future network updates |
| otadata | 0x610000 | 8 KiB | which slot boots (erased = ota_0) |
| **rsdb** | 0x620000 | 2 MiB | **NVS record database**: accounts, password hashes, document metadata, revision lists, app grants, sessions |
| **storage** | 0x820000 | 7.8 MiB | **FAT**: document bytes under `/data/blobs/` |
| coredump | 0xFF0000 | 64 KiB | the last crash's backtrace |

Household data is exactly **rsdb + storage**. Everything else can be rebuilt
from this repository.

### Board limits (`Limits::esp32s3_n16r8()` in `src/lib.rs`)

| Limit | Value | When hit |
|---|---|---|
| Largest document | 2 MiB | 413 |
| Default account quota | 2 MiB (admins can change per account) | 507 |
| Documents per account / household | 1,024 / 3,000 | 507 |
| Accounts | 8 | 409 |
| Previous versions kept | 5 per account, 7 days | oldest dropped |
| Concurrent connections | 12 HTTPS + 2 HTTP | Idle clients yield first, then queueing |
| Password hashing | PBKDF2-SHA256, 60,000 iterations (sign-in time not yet measured; `board-check` reports it) | — |

The FAT partition (7.8 MiB) is smaller than 8 accounts × 2 MiB quota plus
history. Quotas are a promise per person, not a reservation: keep total use
well under 7 MB (`/manage/metrics` in the manager shows live and history bytes).

## When something is wrong

Start with `make board-check`. It names the failing part.

| Symptom | Likely cause | Do this |
|---|---|---|
| Nothing answers; `remotestorage.local` does not resolve | mDNS lost on a weak signal, or board down | `RS_BOARD_IP=192.168.1.168 make board-check`. If that passes, it is name resolution only: move the board closer to the access point, or add a DHCP reservation and hosts-file entries (below). |
| Nothing answers, even by IP | board off, crashed, or stuck in the ROM loader | `make monitor PORT=COMn` for 20 s. Silence → `make board-reset PORT=COMn`. Still nothing → `python -X utf8 scripts/monitor.py COMn 40 --reset` and read the log (table below). |
| Board stuck in download mode after a flash (esptool answers `--before no-reset`, no app log) | an RTS reset on this board's USB-Serial/JTAG can leave it in the loader | `python -m esptool --chip esp32s3 --port COMn --before no-reset --after watchdog-reset read-mac`. All Makefile targets already end with a watchdog reset. |
| Browser: "certificate not trusted" | device does not trust the household CA | open http://remotestorage.local/trust on that device and install the CA. |
| Browser: certificate name error on one of the five names | certificate reissued without all names | `mv certs/remotestorage.{crt,key} somewhere-safe/; make certs; make firmware; make firmware-update PORT=COMn` |
| 421 "Unknown host name" | opened by IP address, or a name that is not one of the five | use the names above. |
| 403 "This board requires HTTPS" | opened with `http://` | use `https://`. |
| App says "redirect must use HTTPS…" | a plain-HTTP app whose origin is not allowed | Manager → Household settings → allowed origins (default `http://*.local`). |
| `storage.records` warn/fail in ops health | NVS record partition filling (documents, revisions, sessions) | Server health shows the numbers; delete old documents or discard history. NVS needs free pages to compact: act at the warning. |
| 507 on save | quota, document count or flash full | Manager → account → raise the quota or delete old documents/history; check `/manage/metrics`. |
| `/ops/health` says `warn` | usually Wi-Fi signal (the board sits around −73 dBm) | `curl …/.well-known/ops/health` lists the check; a lone wifi warning needs no action. |
| Sign-in takes a second or two | PBKDF2 on a 240 MHz CPU | expected; if much slower, lower `password_iterations` in `Limits::esp32s3_n16r8` (existing passwords keep their cost). |
| Every first request takes ~1 s | TLS handshake (ECDHE) | expected; browsers then reuse one HTTP/2 connection for 5 minutes. |
| Someone forgot their password | — | Administrator: Household accounts → Manage → Account & security → Reset password, or send an invite link to a new account. Resetting signs them out of every browser and app. |
| "Who connected that app?" / unexpected access | — | Manager → Activity (administrators): every grant, revocation, sign-in and failed sign-in, newest first; filter by name. |
| Many `failed sign-ins` events | someone guessing a password | Ten attempts per username per minute are allowed; consider a longer password for that account. Unknown usernames are logged as such. |
| Log shows `blob_corrupt` | a document's bytes do not match its hash | take a data backup, then restore that document from history in the manager; report it with the log. |

### Reading the boot log

A healthy boot (`scripts/monitor.py COMn 40 --reset`) shows, in order:

```text
wifi:connected with <ssid>, ... rssi: -73
esp_netif_handlers: sta ip: 192.168.1.168 ...
remotestorage_esp32: storage mounted at /data: 7896 KiB free of 7900 KiB
remotestorage_esp32: clock set after 1505 ms
remotestorage_esp32: store open in 431 ms: N accounts, N documents; 0 stale blobs removed
board: mDNS aliases ["rs-storage", "rs-notes", "rs-author", "rs-pages"] -> 192.168.1.168
esp: remotestorage ready at https://remotestorage.local/ (12 TLS + 2 HTTP connections, serving on its own core)
esp: health: psram free 8090008 ... internal free 186859 ...
```

| Instead you see | Meaning | Do this |
|---|---|---|
| repeated `wifi:state: auth -> init`, reason 2/15/201/205 | cannot join Wi-Fi (signal or password) | move the board; check the SSID in `../mastomini/mastomini_rs/.env`. The board retries forever. |
| `Formatting FATFS partition` on a board that had data | the storage partition was unreadable and was reformatted | **stop**: restore the last `board-data-backup` (below). Expected only on the very first boot. |
| `clock not set after 30 s` | no SNTP reply | serving continues; tokens may look expired until the clock is set. Check internet access. |
| `NVS partition rsdb: ...` or `record ... ` error then a fault pattern on the LED | the record database is unreadable | restore the last data backup. Do not erase NVS by hand. |
| `Guru Meditation` / panic, then a reboot | a crash | the next boot logs the backtrace from the coredump partition; save the whole log and file an issue. |

## Procedures

### Set up a new device or person

1. On the device, open **http://remotestorage.local/trust** and install the
   household CA (once per device).
2. The **first** person to open https://remotestorage.local creates the
   administrator. Nobody else can do this step afterwards.
3. The administrator creates other accounts in the manager (Accounts). Passwords
   need four characters, nothing more.
4. People connect apps with the address `<username>@remotestorage.local`; each
   app shows a consent page naming what it may read or change.

### Connect a household board's app (plain HTTP)

Apps served by cheap boards over `http://<name>.local` may connect: the consent
page warns that the connection is unencrypted. Use this only for data you would
not mind a neighbour on the Wi-Fi reading. Change the allowed origins (an IP
address, say, or none at all) in Manager → Household settings; the
build-time `RS_LAN_APP_ORIGINS` only sets the default. Data that must be authoritative (NanaCoin balances, the ledger)
does **not** belong in remoteStorage: anything a person can grant an app, that
app can rewrite.

### Back up household data (do this before every update)

```sh
make board-data-backup PORT=COMn     # ~80 s; the service is down meanwhile
```

Writes `.local/board-backups/rsdb-<stamp>.bin`, `storage-<stamp>.bin` and
`data-<stamp>.sha256`. These contain password hashes and private documents:
copy them somewhere private and off this PC. The board stops serving while
it is read, so the copy is consistent.

### Restore household data

```sh
make board-data-restore PORT=COMn STAMP=20261126T011600Z
```

Checks the checksums, writes both partitions, restarts. Everything written
after that backup is lost. Sessions and app grants come back as they were.
Then run `make board-check`.

### Update the firmware (keeps data)

```sh
make check                           # desktop gate: must pass first
make firmware                        # build; no board access
make board-data-backup PORT=COMn     # safety copy
make update PORT=COMn       # saves the old app, writes the new one, restarts; data kept
make board-check
```

`firmware-update` checks the MAC, clears the boot selection (so the slot it
writes is the one that boots) and writes only `ota_0`. It never touches
`nvs`, `rsdb` or `storage`. In the boot log, the store line should show the
same account and document counts as before, and there must be no
`Formatting FATFS` line.

Network (OTA) updates are not implemented yet; the partition table already has
the second slot and rollback is enabled in the bootloader, so adding them
needs no re-layout.

### Rebuild from scratch (erases everything)

Routine firmware builds stop on a failed storage mount to leave the volume available for recovery. For a blank first install only, build the initialization image with `RS_INITIALIZE_STORAGE=yes make firmware` before the first install. This image can format the volume on every failed mount. After initializing a new volume, rebuild with the variable unset and install the normal app-only update before storing any documents.

Only for a new board or a board whose data is unrecoverable:

```sh
make board-backup PORT=COMn          # full 16 MB image of whatever is there
make flash PORT=COMn ERASE_EVERYTHING=yes
```

A board running someone else's firmware may hold the native USB port: hold
**BOOT**, tap **RESET**, release **BOOT** to enter the loader first. Once this
firmware runs, esptool resets it without buttons. Replacing the board means
editing `BOARD_MAC` in the Makefile, on purpose.

### Fixed address (recommended)

mDNS is the first thing to fail on a weak link. Reserve 192.168.1.168 for MAC
`a4:cb:8f:d3:60:38` in the router, and optionally add to
`C:\Windows\System32\drivers\etc\hosts` on the main PC:

```text
192.168.1.168 remotestorage.local rs-storage.local rs-notes.local rs-author.local rs-pages.local
```

### Go back to the factory demo

```sh
python -m esptool --chip esp32s3 --port COMn write-flash 0 .local/board-backups/flash-20261126T005901Z.bin
```

That image (SHA-256 `cd0f30ac9491da499eaf2167f07b5accf23cf6779c506110431aa766f346273e`)
was verified against the chip before the first install. It is the ESP-IDF
TinyUSB console demo the board shipped with.

## Not verified yet

Say so instead of assuming:

- **Authenticated round trip on the hardware.** It needs an account, and the
  first account is the owner's to create. After the administrator exists, run
  `RS_CHECK_USER=<admin> make board-check` and record the result in the log
  below (it reports sign-in time and upload/download KiB/s).
- **remoteStorage.js against the board** (it passes against the desktop build
  of the same code).
- **Restore with real data.** The backup → restore → boot path was exercised on
  the empty store.
- Power pulled during a write. NVS writes each record atomically and the FAT
  partition sits on wear levelling, but no power-cut drill has been done.
- Mastodon sign-in on the board (not configured), and network updates (not
  implemented).

## Log

### 2026-11-26: first install

- The owner plugged in a new N16R8 and authorized flashing it. Before writing,
  serial showed the ESP-IDF TinyUSB console demo, not the ops-api tracker, and
  esptool reported MAC `a4:cb:8f:d3:60:38`, 16 MB flash, 8 MB PSRAM. The demo
  held the native USB port, so the owner pressed BOOT+RESET once.
- Full 16 MB backup read in 139 s and `verify-flash` matched the chip
  (`flash-20261126T005901Z.bin`, SHA-256 `cd0f30ac…273e`).
- Firmware `20261126005649`: 2,141,056 bytes (68 % of the slot), SHA-256
  `0f01401b07d11207ad7fe3276aefc7f326dc23b3a39a8baa5c24c1e7a6318826`.
  Bootloader `6c67348a…e5ed`, table `4d1e3081…92a3fd`. All write hashes verified.
- A wrong `CONFIRM_MAC` was refused before any write (tested deliberately).
- The RTS reset after flashing left the chip in the ROM loader; a watchdog
  reset started the app. All targets now end with a watchdog reset. A second
  bug (the MAC check's pipe closing early, which killed esptool before its
  reset) was found and fixed; four consecutive checks then returned the
  service each time in 9-37 s.
- First boot: Wi-Fi in 3.5 s (−73 dBm, channel 11), FAT formatted once
  (7.9 MB), clock set in 1.5 s, store open in 675 ms, ready about 8 s after
  reset. Internal heap free 186,859 (min 184,143), PSRAM free 8,090,008.
- `make board-check`: 13/13. Every name answers with a certificate the
  household CA vouches for; unknown host → 421; plain HTTP → trust page only;
  CORS preflight 204; ops health ok/warn (Wi-Fi).
- Manager JS (64,504 bytes gzip) downloaded five times over HTTPS, every copy
  byte-exact, 1.2-1.5 s each including the handshake. Over HTTP/2 (ALPN `h2`)
  five parallel requests on one connection finished in 1.26 s.
- `firmware-update` (same image) kept the data: no reformat, store reopened.
  `board-data-backup` 70 s (service back 12 s later); `board-data-restore`
  checksums OK, both partitions written and verified, back in 28 s.
- No administrator was created: that is the owner's first visit.

### 2026-11-26: manager sprints 1-3 deployed

Three `make board-data-backup` + `make firmware-update` cycles, each followed
by `make board-check` 13/13; data kept every time (no reformat, store
reopened). Backups `*-20261126T034624Z`, `*-20261126T040602Z`,
`*-20261126T043941Z`.

- Sprint 1 (build `20261126034426`, 2,177,168 bytes): restructured manager,
  Server health, Household settings, `storage.records` and
  `storage.documents` in ops health. NVS reports 64,512 record slots.
- Sprint 2 (build `20261126040046`, 2,221,280 bytes): Developer page
  (starter kit, LLM brief, developer tokens, API explorer), per-app view,
  export. `storage.flash` now reported (7.7 MiB FAT); manager CSP allows the
  storage origin for the explorer.
- Sprint 3 (build `20261126043826`, 2,287,792 bytes, 72 % of the slot):
  invites, activity log, request log, trash.

Still not exercised on the hardware: anything signed in (no administrator
exists yet; the owner creates it). After that, run
`RS_CHECK_USER=<admin> make board-check`, try an invite from a phone, and
check Server health's flash and record numbers.

### 2026-12-18: HTTP/2 concurrency and health

COM25, verified MAC a4:cb:8f:d3:60:38. Verified both checksums for backup
20261219T040430Z. App-only update to 20261219040724, 2,385,264 bytes,
SHA-256 1cdfc548240e6fa01ecc9f386857b0d7b5a6b361518b93552acf340aaee9d291.
The board reopened the empty store. Both runs of `make board-check` passed
13/13. The last ops result was OK. No authenticated traffic was tested.

Use `RS_BOARD_IP=192.168.1.168 make -s board-perf` to exclude mDNS while
verifying the household certificate, host name and h2 ALPN. Each line is
JSON. Time is in ms. First send four cold requests, 20 warm probes on
one connection, an eight-stream mix and four attempts at ticket reuse.
For each burst, open all clients together, hold each connection after the
first health reply and probe again on that same session once all arrivals
finish or fail. Finally probe an existing session every 100 ms after the
previous reply for seven seconds while six new clients arrive.

| Measurement | 20261126043826 | 20261219040724 |
| --- | --- | --- |
| Cold connect median | 958 ms (8) | 895.5 ms (12) |
| Warm ops median | 30.5 ms (40) | 55.5 ms (60) |
| Resumed connect median | 68.5 ms (4) | 132 ms (12) |
| 4 arrivals, reusable | 4, 4 | 4, 4, 4 |
| 8 arrivals, reusable | 6, 6 | 6, 8, 8 |
| 12 arrivals, reusable | 6, 6 | 12, 12, 12 |
| Monitor under six arrivals, median / max | 60 / 410 ms (33) | 61 / 1192 ms (111) |

Both old 12-client runs had five resets and one lost session. All 36 new
12-client sessions worked twice. Last first replies took 11.04, 9.89 and
10.05 seconds. A short probe timeout can still expire in that queue.
The first new eight-client run saw two connect timeouts. After testing,
145 TLS handshakes, two TLS failures, zero mux rejections, zero failed
allocations, minimum internal free 63,775 B and minimum PSRAM free 7,460,600 B.
These are idle/light clients, not twelve simultaneous large uploads.

The first baseline used a timed repeat barrier for failed arrivals. The
second baseline and all new runs released it when every arrival settled.
Ticket and monitor measurements began with the second baseline. The old
board lost Wi-Fi during baseline work. After the update, signal reached
−91 dBm and some HTTP 200 replies reported a failing wifi.signal check.
Improve AP placement before attributing the latency differences to code.
The board's health thresholds remain unchanged. Chromium requested three
resources instead of four for each mini app and reached the configured
manager links on both origins.

### 2026-12-19 · Household Documents

Built against the current sibling miniframework after the complete desktop gate passed. The app now includes a paged Shoji view on the manager origin. Hardware on COM25 matched `a4:cb:8f:d3:60:38`. Both checksums in `.local/board-backups/data-20261219T185911Z.sha256` verified before the update. The normal firmware-update target cleared boot selection and wrote the application at 0x10000. No data partitions were written by the updater.

Build `20261219185709` was 2,413,008 bytes. SHA-256 `4dbfe5d7bd2b20e663f85b4b4d3cb852541712a8db602274097f9ad06ffeac5e`. The flash hash verified. The store opened in 427 ms with zero accounts, zero documents and no stale blobs. No FAT formatting was observed. Live checks passed 15/15 with healthy ops status, including the unauthenticated Shoji 401. The native Windows probe verified HTTPS and the version advertisement. The owner still needs to create the first administrator through Angular. Authenticated read/write and conflict tests used the temporary desktop store.

### 2026-12-25: latest framework

Household data backed up first (`20261226T040022Z`). App-only update over COM25, app `75bcfe6513`, framework `460d20df33`,
2,425,456 bytes. `make board-check` passed, without the signed-in round trip.
