# Protocol implementation and evidence

## Shoji manager extension

The manager catalogue advertises `rel=shoji` at `/manage/shoji` and `rel=shoji-files` at the existing file manager endpoint. The generic Shoji screen shows a sign-in form to guests. `POST /api/v1/shoji/login` uses the manager's Origin check, password verifier, rate limit and session cookie. Document and quota screens always use the session owner, even if a user query parameter is supplied. They send metadata only. The HTTP smoke test covers cross-origin rejection, guest and signed-in views, isolation and quota.

The manager exposes the optional `shoji` version on `GET /manage/status`. A manager session may read `GET /manage/shoji/v1` with a relative `path`, name `filter` and zero-based `page`. The same owner and administrator checks apply as for summary. The result is a private, uncached Shoji view with up to 64 direct children, folders first, quota and supported operations. Version values are opaque. The native display uses the existing document endpoint for streaming, with CSRF, exact If-Match on delete and If-None-Match on create. This extension has no effect on WebFinger discovery, app bearer scopes or the public remoteStorage protocol. The view types come from `../microcontroller/thumbos/shoji-model`.

## remoteStorage

Target: [remoteStorage draft 27](https://datatracker.ietf.org/doc/html/draft-dejong-remotestorage-27),
published June 12, 2026. The document is an active Internet-Draft, not an RFC.
Discovery support follows [WebFinger, RFC 7033](https://www.rfc-editor.org/rfc/rfc7033).

| Area | Behavior | Acceptance evidence |
| --- | --- | --- |
| Tree / item names (§3–4) | Implicit folders, arbitrary byte documents, UTF-8 names, strict segment decoding; no empty/dot/NUL/slash names | Rust malformed-path, conflict and byte tests |
| GET document | Exact bytes and MIME type, length, strong ETag, modification date, no dynamic compression | Rust + HTTP smoke + remoteStorage.js |
| GET folder | `application/ld+json`, canonical folder-description context and items metadata | Rust listings + remoteStorage.js parser |
| Empty folders | Empty descriptions; never listed in parents | Rust ancestor/subtree tests |
| HEAD | GET headers and length with no body, using framework HEAD support | Rust + real HTTP smoke |
| PUT / DELETE | Documents only; atomic replacement/removal, implicit ancestor updates | Rust conditional/delete/conflict tests |
| Versions (§6) | New random document version per write; folder versions derived from (relative path, version) of every descendant, so any change below changes every ancestor; ETag on successful GET/HEAD/PUT/DELETE, DELETE returns deleted version | Rust derivation test + JS conditional operations |
| Conditional operations | Strong If-Match, If-None-Match including `*`, 304 and 412; serialized precondition + mutation | Rust concurrency + JS stale update |
| Cache control | `no-cache`; public subtree `no-cache, public` | Rust private/public tests |
| HTTP/1.1, HTTP/2 | Desktop: bounded Content-Length and chunked requests, Expect: 100-continue, close after each response. Board: HTTPS with HTTP/2 (ALPN), uploads streamed to flash with Content-Length, never buffered whole | Chunk parser + socket smoke; `make board-perf` verified ALPN, multiplexing and ticket reuse; optional authenticated `make board-check` 512 KiB round trip |
| Error status (§5) | 400/401/403/404/405/409/412/413/414/415/417/429/431/500/503/507 as applicable | Rust + HTTP smoke |
| CORS (§7) | Wildcard noncredentialed storage/discovery/token API, preflight, conditional headers exposed, errors readable cross-origin | Rust CORS + HTTP smoke |
| Bearer tokens | `Authorization` scheme matched case-insensitively (RFC 9110 §11.1) | Rust unit test; board check sends `bearer` |
| Scopes (§9) | Module `:r` / `:rw`, wildcard scopes, per-user isolation; public document reads anonymous, public listings protected | Rust isolation/scope tests |
| WebFinger (§10) | acct:user@configured-host, JRD subject and remoteStorage link, exact revision and endpoint properties | Rust + remoteStorage.js own discovery |
| Implicit grant (§10) | Explicit authenticated consent, redirect fragment token, preserved state, deny path | HTTP smoke |
| PKCE (§10.1) | Advertised authorization/token endpoints and S256; expiring, one-use, bound codes | Rust expiration/redirect tests + HTTP + Chromium |
| Client identity | No registration; redirect origin identifies app, never client-supplied display identity. HTTPS or loopback redirects only, plus explicitly allowed household HTTP origins (`RS_LAN_APP_ORIGINS`; the board allows `http://*.local`) with an unencrypted-connection warning on the consent page | Consent UI + grant fields; allowlist unit test |
| Storage-first launch (§11) | Per-user saved app dashboard, account-only fragment hint, mini-app confirmation followed by normal authorization | Rust URL/ownership/persistence + three browser flow tests |
| Persistence | One record per account/document/grant/session (files on desktop, NVS on the board), written only when changed; content-addressed blobs; exclusive lock; length checked on open, hash checked while reading and by `verify`; GC offline / at board boot; schema-1 manifests migrate | Rust failure/reopen/GC/migration + real restart smoke |

## Explicit boundaries

The runnable desktop server is an **HTTP loopback development profile**. The
specification's HTTPS storage-root deployment form will require household TLS
before LAN deployment; this profile is not presented as an HTTPS-certified or
externally certified remoteStorage service. The test matrix is local evidence,
not a third-party conformance certification.

Storage-first app launching is implemented through the Angular launcher and
account-hint confirmation in both included mini apps (see
LAUNCHING_AND_AUTHORING.md). A separate local publisher serves the authoring
mini app's public HTML; this is not the full historical web-authoring extension.

Optional Range requests, query-string bearer tokens,
refresh tokens, server-side conflict merging and revision rollback are not offered or
advertised. App tokens expire after 30 days; reconnect to renew access. The
server does not promise cross-document transactions or merge application data.
Clients resolve conflicts after a 412 response.

Section 13, "Distributed versioning", is non-normative guidance explaining
client conflict detection/resolution. Its server mechanisms (conditional
requests and ancestor folder versions) are implemented; it does not require a
server replication engine. The current evidence establishes tested features,
not an exhaustive audit of every MUST/SHOULD in the draft or its HTTP references.
The draft recommends separating storage and account/authorization origins;
the desktop profile currently shares an origin and sandboxes stored content.

Module scope names currently follow the specification's recommended lowercase
ASCII alphanumeric form (plus the reserved wildcard); `public` is reserved.
Usernames allow lowercase letters, digits and hyphens. Document names are not
restricted to host filesystem names: storage files use content hashes instead.

Stored documents are served with a sandbox CSP so uploaded HTML cannot become
an authenticated script on the account-management origin. The one-page website
mini app uses a separate local publishing origin; it does not advertise the
complete historical web-authoring extension (domains and per-folder ports).

Owner sign-in is separate from storage-app authorization. Password accounts and
the configured Mastodon provider establish household identity; scoped bearer
tokens grant apps storage access. Mastodon uses its documented
[authorization-code endpoints](https://docs.joinmastodon.org/methods/oauth/)
and [account verification](https://docs.joinmastodon.org/methods/accounts/#verify_credentials).

Cache isolation: only anonymously readable public documents use `no-cache, public`.
Authenticated documents and folder listings (including public subtrees) use
`no-cache, private`, including conditional 304 responses. Covered by
`public_folder_listings_remain_private_even_when_not_modified`.


Developer tokens (`POST /manage/tokens`) are ordinary grants for the
signed-in owner's own account, created in the manager instead of through the
consent page; their client is `developer: <label>`. Owners can narrow any
grant (`POST /manage/grant`, e.g. `rw` to `r`) but never widen one: wider
access always goes through the consent page. These are household additions;
remoteStorage clients see ordinary bearer tokens.

Recovery APIs are manager-only: GET /manage/history; POST /manage/restore with
path, version and current_version (empty for deleted files); DELETE
/manage/history. Mutations require session ownership/admin access and CSRF.
App grants do not grant recovery privileges. Protocol PUT/DELETE retain previous
versions without changing their response contracts.
