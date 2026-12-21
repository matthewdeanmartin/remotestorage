# Household remoteStorage

The board also serves an authenticated [Shoji directory view](docs/PROTOCOL.md#shoji-manager-extension). From the sibling `microcontroller/thumbos` checkout run `make storage` in Git Bash to open the native Documents window. Angular remains the household UI for phones, first-run setup, account administration and history. Builds use the local miniframework and the small Rust `thumbos/shoji-model` crate.

A local, multi-user remoteStorage server built on the Rust framework at
`../microcontroller/miniframework/crates/miniframework`. Each household member
has a separate document tree. Compatible websites request permission to read
or change specific modules, then use standard HTTP requests to sync data.

Implemented against **remoteStorage 1.0, draft-dejong-remotestorage-27**.
remoteStorage is still an Internet-Draft, not a published RFC. See the
[protocol matrix](docs/PROTOCOL.md) for implemented requirements and boundaries,
and the [four completed sprints](docs/SPRINTS.md) for acceptance evidence.

The manager now opens on an **App launcher**, with saved app shortcuts and two
working mini apps. **One-page website** lets you edit HTML, preview it, and
publish from storage onto a separate local origin. See
[launching and authoring](docs/LAUNCHING_AND_AUTHORING.md).

## Start locally

Use Git Bash. Prerequisites: Rust stable 1.88 or newer with the desktop linker,
GNU Make, Node.js 20 or newer, npm, and Python 3 (smoke tests only). The sibling
microcontroller checkout is required; Cargo uses its local framework source.

```sh
cd /c/github/remotestorage
make setup
make build
make run
```

Create the first administrator in the Angular manager. Passwords require only
four characters, with no complexity rules. No default accounts are installed.
Open **http://127.0.0.1:8095** to create the admin, manage household accounts and
documents, and visit the notes demo. See [the manager guide](docs/MANAGER.md). Open it in
another browser or private window, connect the same account, and use **Save
note** / **Load latest**. A stale write shows a conflict instead of overwriting
the other browser's edit. Accounts and app grants survive server restarts.

The Angular administrator console manages accounts while the server runs.
Offline CLI account maintenance requires the server to be stopped. An exclusive data-directory lock prevents concurrent processes from
silently overwriting each other's manifests.

The desktop runner binds loopback only. It intentionally uses HTTP on loopback
for local development and simulation. The household deployment is an
ESP32-S3 board at **https://remotestorage.local**, built from the same code
(`make firmware`); operating it is covered by the [runbook](docs/RUNBOOK.md).

`make start` builds and starts the server in the background with logs in
`.local/server.log` and its PID in `.local/server.pid`. It leaves first-run
administrator creation to the browser.

## Connect another app

The default account address is `alice@127.0.0.1:8095`. WebFinger advertises the
storage root, consent endpoint, protocol revision and S256 PKCE endpoint.
Apps may use implicit authorization for compatibility or authorization code
with S256 PKCE. The supplied demo uses PKCE. App identity is the redirect
URI's origin, following the protocol's unregistered-client rules.

For remoteStorage.js clients that restrict discovery of private addresses:

```js
const rs = new RemoteStorage({
  discovery: { allowPrivateAddresses: true }
});
rs.access.claim('notes', 'rw');
rs.connect('alice@127.0.0.1:8095');
```

The independent interoperability gate uses the pinned npm client
`remotestoragejs@2.0.0-beta.10`, including its own WebFinger discovery. npm
dependencies are test tooling; the server and bundled demo do not need npm at
runtime. This service doesn't transparently replace arbitrary websites'
`localStorage`: apps must integrate the protocol or a compatible client.

## Quality gates

```sh
make setup          # locked npm dependencies + Chromium for browser tests
make check          # every desktop acceptance gate
```

`make check` runs Rust formatting and clippy with warnings as errors, Rust
unit/integration tests, real HTTP and restart smoke, a mock Mastodon network
exchange, remoteStorage.js interoperability, and two-context Chromium tests.
Tests allocate their own ports and temporary data; they do not use your normal
accounts. Python runs in UTF-8 mode. Useful individual targets are `test`,
`smoke`, `client-test`, `browser-test`, `lint`, and `fmt`.

## Configuration

| Variable | Default / purpose |
| --- | --- |
| `RS_ADDR` | `127.0.0.1:8095`; desktop socket binding, loopback only |
| `RS_ORIGIN` | `http://127.0.0.1:8095`; canonical browser origin and WebFinger host |
| `RS_DATA` | `.local/data`; private server data directory |
| `RS_PUBLISH_ADDR` | `127.0.0.1:8096`; loopback-only published websites |
| `RS_PUBLISH_ORIGIN` | `http://127.0.0.1:8096`; distinct from the manager origin |
| `RS_PASSWORD` | Required for CLI account creation/reset; prefer the hidden prompt targets |
| `RS_QUOTA_BYTES` | `16777216` per new account (16 MiB) |
| `RS_MASTODON_ORIGIN` | Optional trusted household instance, normally HTTPS |
| `RS_MASTODON_CLIENT_ID` | Registered Mastodon application's client ID |
| `RS_MASTODON_CLIENT_SECRET` | Registered application's client secret |
| `RS_MASTODON_ACCOUNT_ID` | Numeric Mastodon ID for CLI create/link operations |
| `RS_MASTODON_CA_DER` | Optional extra DER CA certificate for the upstream HTTPS client |

Keep `RS_ADDR` and `RS_ORIGIN` consistent, including the port and hostname.
The server validates Host against the configured origin. Choose one origin;
`localhost` and `127.0.0.1` have separate browser cookies and storage.

See [OPERATIONS.md](docs/OPERATIONS.md) for Mastodon setup, account maintenance,
backup/recovery, limits and the future board port.
