# Four desktop sprints

**Follow-up on 2026-12-19.** Household Documents added the Shoji manager view, isolation and path tests in the HTTP smoke suite, capability and authentication probes in board-check and the native round trip in the sibling thumbOS workspace. The desktop gate passed 55 Rust tests, restart and remoteStorage.js checks and 21 browser tests. The Playwright expectation timeout is now 15 seconds and the case limit 60 seconds after a first-run setup timeout under load. The original sprint record follows.

Target: remoteStorage 1.0, draft-dejong-remotestorage-27 (2026-06-12).
Household accounts; desktop first; a future separate ESP32 with storage.
No attached-board operations, commits, pushes, or external deployment.

## Sprint 1 — durable storage and framework integration

- Separate Rust project depending on the sibling miniframework crate.
- Immutable blobs, atomic metadata publication, exclusive store lock.
- Opaque document bytes, MIME metadata, strong versions, implicit folders.
- Desktop HTTP adapter, bounded requests and chunked PUT decoding.
- Gate: persistence/reopen, invalid paths, conflicts, byte preservation,
  interrupted writes, quota and HTTP framing tests.

Status: **complete**. The app uses miniframework `Service`, `Site`, raw replies,
streamed downloads and `Fetch`; shared framework files were not modified.
The desktop adapter supplies chunk decoding. Rust tests cover reopen/integrity,
failed manifest publication, exclusive locks, GC, byte/HEAD behavior, malformed
paths and HTTP framing. `make test` and `make smoke` pass.

## Sprint 2 — protocol and household isolation

- WebFinger discovery, GET/HEAD/PUT/DELETE/OPTIONS, JSON-LD listings.
- Conditional operations, ancestor versions, public documents, scoped tokens.
- Multiple isolated accounts; quota and upload limits; CORS on errors.
- Gate: protocol matrix and real socket conformance, cross-user denial,
  concurrent conditional writes and restart persistence.

Status: **complete**. WebFinger, implicit folders, all storage verbs, scoped
grants and per-user quota are implemented. Tests verify ancestors, empty subtree
removal, scope boundaries, public document exceptions, CORS/error exposure and
document/folder conflicts. Competing conditional writers produce exactly one
200 and one 412. The real HTTP suite verifies restart persistence.

## Sprint 3 — passwords, consent and Mastodon

- Operator-created accounts, salted password hashes, login/logout sessions.
- Consent UI; implicit grant and authorization code with S256 PKCE.
- Hashed/revocable app tokens and single-use authorization codes.
- Configured trusted Mastodon instance, state/browser binding, code exchange,
  verified account ID mapping to pre-provisioned household accounts.
- Gate: CSRF, redirect validation, replay, invalid verifier and mock Mastodon
  full-network login tests. Real household Mastodon configuration is optional.

Status: **complete**. Password accounts, operator password reset, browser
sessions, explicit allow/deny consent, app revocation, implicit authorization
and S256 PKCE work. Unit tests cover code expiry, redirect mismatch, salted
passwords, owner-only reset invalidation, session expiry and login throttling.
The HTTP suite exercises wrong verifiers, replay, CSRF, revocation after restart
and a real socket exchange with a mock Mastodon provider. Mastodon mappings bind
both instance origin and stable account ID. Real household instance credentials
remain operator configuration, not a prerequisite for the local test suite.

## Sprint 4 — clients, quality gates and handover

- Account/token management and local demo UI, remoteStorage.js integration.
- Makefile gates modeled on miniframework and NanaCoin.
- Real HTTP/restart tests, browser tests, independent JS client tests.
- Runbook, compliance matrix, backup and future board constraints.
- Gate: `make check`, clean shutdown, documentation matching tested behavior.

Status: **complete**. `make check` passed on Windows from Git Bash on
2026-11-24: formatting, clippy `-D warnings`, JS/Python syntax checks, **20 Rust
tests**, real HTTP/restart/mock-Mastodon smoke, independent
**remoteStorage.js 2.0.0-beta.10** discovery/storage interoperability, and
**three Chromium tests**. Browser coverage includes two independent contexts,
PKCE login/consent, sync, stale writes, revocation, consent denial and a separate
website origin's real preflight/ETag/error access. The demo screenshot was
visually reviewed. A shutdown test verifies workers join and release the store
lock. See README, PROTOCOL and OPERATIONS for the runbook and boundaries.

## Acceptance notes

- Browser testing caught and fixed the initial referrer policy suppressing
  same-origin form Origin headers. The passing browser tests cover this flow.
- The full gate caught and fixed Windows accepted sockets inheriting
  nonblocking mode from the graceful-shutdown listener. Real HTTP smoke covers
  the corrected accepted-socket setup.
- Desktop HTTP loopback is deliberate. Household HTTPS, the ESP32 ingress and
  filesystem port, board memory budgets and power-cut testing remain future
  deployment work. No attached board was accessed.
- A fresh local Git repository exists; all project files are uncommitted. No
  commits, pushes, upstream reports or public deployments were performed.

## Angular manager follow-up

Completed the requested standalone Angular owner/administrator manager. Owner
actions include document search/create/edit/upload/download/delete, grant
revocation, password changes and session management. Administrators can act
on any user's storage, create/delete accounts, reset passwords, set quotas and
change roles. Role and ownership checks run on the Rust server for every
management action. First-run admin setup is one-time and atomic. Passwords
require four characters without complexity rules, matching the updated owner
requirement.

The updated `make check` passes: production Angular 22.3 build with strict
template checks (about 214 kB initial output), clippy/format/syntax gates,
**21 Rust tests**, extended HTTP/restart/Mastodon smoke, remoteStorage.js, and
**five browser tests**. Browser coverage verifies actual admin setup, editing
another user's documents, user isolation despite direct API calls, reset and
deletion, CSRF, last-admin protection, desktop and mobile layouts. The running
normal instance is left without a pre-created administrator so the operator
can choose their own username/password. See MANAGER.md.

## Launch dashboard and web-authoring mini app follow-up

Completed the requested storage-first app launcher and small authoring demo.
The launcher persists each person's shortcuts and opens apps with only their
account-address hint. Both included mini apps confirm the hint before normal
PKCE authorization. The one-page authoring app edits, previews, loads and saves
HTML through the remoteStorage API with www:rw scope. A distinct loopback web
origin serves the public www/default subtree, with no private-data publishing.

`make check` passes with **24 Rust tests**, publisher restart/persistence smoke,
remoteStorage.js interoperability and **eight browser tests**. The added browser
flows cover save/edit/remove shortcuts, account confirmation and cancellation,
ignoring supplied tokens/codes on a storage-first launch, www scope enforcement,
anonymous published rendering with executable local scripts, origin isolation,
private-file exclusion and stale-write conflicts. Launcher and authoring UI
screenshots were visually reviewed. The real local server was updated after a
data backup; its existing account/document manifest was verified unchanged.

This is a small local publishing adapter, not an assertion of implementing the
complete historical custom-domain/numeric-port web-authoring proposal. See
LAUNCHING_AND_AUTHORING.md for the specific boundaries and new settings.

## Review fixes — 2026-11-25

Corrected shared-cache eligibility for authenticated public-subtree listings;
private responses now explicitly carry private cache control, including 304s.
Added a regression test. Document/folder conflict lookup now seeks into the
ordered map instead of scanning and allocating a prefix for every document.
Fixed the raw-socket smoke probe to use the configured manager host.

Validation: production Angular build, formatting and clippy passed; 26 Rust
tests, HTTP/restart smoke, remoteStorage.js interoperability and 10 browser
tests passed. Used CARGO_TARGET_DIR=target/review because the running local
server locked the default executable. No live user data or sibling framework
changes were made. This is a bounded review, not exhaustive security certification.


## Recovery and operations — 2026-11-25

Implemented atomic prior-version retention for both document mutation APIs,
manager revision restore/purge with CSRF, access and stale-write checks,
verified offline snapshot and restore into new directories, bounded retention
and expired credential maintenance, history-aware garbage collection, aggregate
live admin metrics, offline stats and credential-free JSON stderr logs.
Account deletion removes history. Fixed stale launcher state during sign-in.
The smoke harness captures stderr in a temporary file to avoid log backpressure.

Acceptance: CARGO_TARGET_DIR=target/review make check passed: production web
build, format/clippy, 28 Rust tests, HTTP/restart smoke, remoteStorage.js
interoperability and 11 browser tests. New coverage verifies backup integrity,
retention limits, expiry, deletion cleanup, stale restore, CSRF, cross-account
history denial, admin-only metrics and the manager recovery/purge flow.
No live data was migrated or changed; running server not replaced. Windows
power-cut behavior and ESP32 deployment remain untested. Backup scheduling,
log rotation, off-site copies and backup expiry are operator responsibilities.

## Board sprint: storage engine and ESP32-S3 deployment (2026-11-26)

Storage: the single rewritten manifest became per-record storage (files on the
desktop, an NVS partition on the board) written only when changed; per-account
document maps are shared so a transaction copies one account. Folder versions
are derived from descendants instead of stored. Uploads stream to flash
outside the store lock. Startup no longer hashes every blob: length on open,
hash while reading, full `make verify`. Schema-1 manifests migrate on start.
Protocol: `Authorization` scheme is case-insensitive. Household plain-HTTP app
origins can be allowed (`RS_LAN_APP_ORIGINS`; the board allows
`http://*.local`) with an unencrypted warning on consent. Machine profiles
(`Limits::desktop`, `esp32s3_n16r8`, `small_board`) replace fixed limits; new
passwords on a board use a lower PBKDF2 cost recorded in the salt.

Board: one HTTPS/HTTP-2 listener routes five origins by Host
(`HostRouter`, unit-tested on desktop), mDNS aliases for four of them, the
manager bundled gzip into flash, FAT blobs, NVS records, partition table with
a spare OTA slot. Makefile targets for build, MAC-checked install, data-keeping
update, data backup/restore, reset, serial monitor and live checks.

Acceptance: `make check` passed (format, clippy for desktop and bundled-web,
37 Rust tests including migration, failed-write, record-diff, derived-version,
host-routing and LAN-origin tests, HTTP/restart smoke, remoteStorage.js and 11
browser tests). On the board (MAC a4:cb:8f:d3:60:38): `make board-check` 13/13,
byte-exact asset downloads, HTTP/2 multiplexing, data-keeping update, data
backup and restore. Evidence and the open items (authenticated round trip on
hardware after the owner creates the administrator, power-cut drill) are in
RUNBOOK.md.

## Manager sprints 1-3 (2026-11-26)

Restructure, health/capacity/settings; developer kit, tokens, explorer,
per-app view, export; invites, activity log, request log, trash. Plan,
acceptance and the bugs the tests caught: [sprints/manager-2026-11.md](sprints/manager-2026-11.md).

## HTTP/2 and health checks (2026-12-18)

The board now uses separate cores for TLS and the request loop. The TLS
task can interleave three sessions while waiting for packets. It still does
cryptographic work on one core. Allow 12 established TLS connections and
queue 16 TCP arrivals. Keep the 1 MiB response budget, eight HTTP/2 streams
per connection, certificate, TLS session tickets and existing health thresholds.

Notes and Author preload their shared module alongside the entry script.
That module includes the same public origins as /config.json. This removes
a sequential fetch and the gap when a click could arrive before the handlers
were installed. The separate JSON route remains available.

Ops checks read the two capacity counters and sum per-account map lengths.
The manager still has the detailed report. To compare the two paths, run
`cargo test --locked --features ops --test health_perf -- --ignored --nocapture`.
On a Windows desktop test build, 2,000 calls per case, the report took
8.7 µs empty and 344 µs at 3,000 documents. The new checks took 1.7 and
1.8 µs respectively. The benchmark uses a fixed free-space result and
file-backed records. It excludes network, NVS, FAT and framework checks.

Acceptance passed with `make check` (55 Rust tests, HTTP/restart smoke,
remoteStorage.js interoperability and 21 browser tests). See the
[runbook](RUNBOOK.md) for hardware measurements.

## December 20, 2026 · Board-served Shoji

COM25 matched `a4:cb:8f:d3:60:38`. The installed layout matched the generated partition table byte for byte. The boot selector held a confirmed ota_0 with sequence 1 and an empty second entry. The USB update preserved both entries and wrote only the 2,423,952-byte application at 0x10000. SHA-256 was `12221b35b0a65214372a0a7f7dadbf827663d441b31238f8b502d9f0d11f6167`. The board returned with setup complete, health OK and Morse advertised. Desktop checks including 21 browser tests, the additional manager login smoke, public board checks and the Windows viewer's read-only tests passed. The normal image has automatic formatting disabled.
