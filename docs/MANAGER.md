# Angular manager and administrator console

Run `make setup` once for dependencies, then `make run`. The production Angular
manager is served by the Rust server at http://127.0.0.1:8095/ (also `/manager`).
No separate development server or external CDN is required. `make web` builds
the Angular app; `make check` includes that production build and browser tests.

On first visit, create the administrator account in the browser. Passwords have
a minimum of **four characters**, with **no complexity rules**. This policy
applies to setup, account creation, password changes, resets, and the CLI.
The 1,024-byte upper bound is a request/resource limit, not a complexity rule.
No default password or administrator is created automatically. First setup is
an atomic one-time operation; it remains closed across restarts. If older local
accounts already exist without an administrator, choose a new admin username.

## Everyday users

The initial page is **App launcher**. Save/edit/remove app shortcuts and open
the included notes or one-page website mini app. Launching passes your account
address as a hint; the destination still confirms the account and requests its
own permissions. See LAUNCHING_AND_AUTHORING.md for the publishing walkthrough.

- Browse and search their documents, create/edit text, upload binary files,
  download documents, and delete documents without using a storage client app.
- See their usage and quota, inspect connected app scopes, and revoke access.
- Change their password and sign out other browser sessions.

Writes use document versions to avoid silently overwriting another app's edits.
New documents and uploads are create-only; existing text documents use their
loaded ETag. Password changes revoke sessions and app grants. Sign in again
after changing your own password.

## Administrators

The Household accounts section creates members or additional administrators.
Select an account to manage its documents, connected apps, browser sessions and
password. Administrators can reset passwords, change roles and quotas, and
delete an account with all its documents, sessions and grants. Account deletion
requires typing the username in the UI. Deleted historical blobs are removed
by the existing offline `gc` command; they are no longer addressable through
the server after account deletion.

The last administrator cannot be deleted or demoted. Create another admin
first to transfer responsibility. Regular users cannot list users, read another
account, reset its password, change their own role, or invoke admin endpoints.
Permissions are enforced in Rust; hiding Angular navigation is not the guard.
Management uses HttpOnly browser session cookies and CSRF tokens, independently
of third-party apps' scoped bearer tokens. Existing remoteStorage clients and
the notes sync demo continue to use the protocol endpoints.

**Server health** (administrators) shows storage capacity against every limit
of the machine it runs on: flash for documents, NVS record slots (board),
household document and account caps, the sum of quotas against the flash
size, and per-account live and history bytes. Below it are the server's own
facts (`/api/v1/sys`: memory, Wi-Fi, connections) and, on the board, the same
health checks the SRE bot reads, including `storage.flash`,
`storage.records` and `storage.documents`. Facts the platform does not
measure are left out rather than shown as zero.

**Household settings** (administrators) hold the household name, the quota
for new accounts and the plain-HTTP app origins allowed to ask for access
(`http://*.local`, or exact `http://host:port` origins). Each falls back to
the machine default when cleared. They are stored as one record and take
effect immediately; the allowlist no longer needs a firmware rebuild.

**Connected apps** shows, per app: its scopes, when it was allowed, when it
expires, when it last used storage (since the server started; kept in RAM to
spare the flash), and the documents and bytes in each module it can reach,
naming other apps that share a module. Actions: **Make read-only** (narrows
the grant; the manager can never widen one), **Revoke access**, and **Revoke
and delete its data** (removes the module's private and `public/` documents;
they stay restorable from version history until it expires).

**Developer** (everyone) is for building apps against this household:

- *Connection facts*: user address, storage root, consent page, allowed
  plain-HTTP origins.
- *Starter kit*: pick a module and a name; download `index.html` (a complete
  dependency-free app: connect, list, add, edit, delete JSON items, with 401,
  412 and 507 handled; serve it from any static host, a small board included)
  and `BRIEF.md`, a self-contained brief for an LLM or a person: endpoints,
  auth flow, ETag rules, status codes, limits, what not to store, curl tests.
  The browser suite runs the generated app end to end.
- *Developer tokens*: personal (own account only, even for administrators),
  scoped, 1-30 days, at most 10; shown once; listed in Connected apps with a
  "developer token" badge and revocable there.
- *API explorer*: send GET/HEAD/PUT/DELETE with `If-Match`/`If-None-Match` to
  the storage API as an app would; folder items are clickable; a GET fills
  `If-Match` with the ETag it saw, so a conflict is one click away.

**Take your data with you** (Account & security) downloads one zip of every
document in the account, in original bytes, with `remotestorage-export.json`
listing paths, content types, sizes and ETags. It is streamed: the board holds
one 4 KiB chunk however large the account is.

**Trash** (everyone) lists recently deleted documents: the newest retained
version of every path that no longer exists, built from version history. It
offers Restore, Delete forever (that path's whole history) and Empty trash
(history of deleted documents only; live documents keep theirs). It empties
itself as history expires; the page states the household's retention.

**Invites** (Household accounts, administrators): a one-time link, valid 1-30
days, optionally for a preset username and with or without administrator
access. The invited person opens it, chooses a password (and a username if
none was preset) and is signed in. Links are 256-bit random, stored as
digests, single use, at most 16 open at once; pending ones can be revoked.
The "Create an account" form still works for setting a password yourself.

**Activity** is a durable security log: setup, sign-ins (manager, app
sign-in page, Mastodon), failed sign-ins, password changes and resets,
account creation, changes and deletion, apps allowed, narrowed and revoked,
developer tokens, module data deleted, exports, restores, history discarded,
settings and invites. It is a ring of 256 records, so its flash use is fixed;
deleting an account keeps its entries. Failed sign-ins are coalesced per
username in 10-minute windows (logged at the 1st, 10th, 100th...), so
guessing cannot wear the flash. Members see entries about their own account
under Account & security; administrators see the household under Activity,
with a filter. An event is written right after its action succeeds; a power
cut between the two can lose the entry, never the action.

**Recent requests** (Connected apps, per app) shows the last 25 storage
requests of each grant with method, path and status, kept in RAM (since the
server started, at most 64 grants): the quickest way to see why an app gets
401, 403, 404 or 412.

## Structure

`web/manager/src/main.ts` boots `app/shell.ts` (top bar, sign-in, navigation).
Pages live in `app/pages/` and are loaded on first use, each its own small
chunk; a page that fails to download shows a retry instead of a blank area.
Addresses are hash routes (`/#/health`), so the server serves one page and
reloads keep the current page. Shared signals and the API client are in
`app/state.ts` (`ManagerState.perform` handles busy, error and notice).
Administration pages are hidden from members, and every endpoint checks
permission in Rust regardless.

Mastodon provider registration and certificate configuration remain operator
environment settings, as described in OPERATIONS.md. Account linking is also
available through the existing offline CLI. The manager does not expose secrets
or the data filesystem as a general-purpose terminal.

## Desktop hosting

The desktop runner still binds loopback only. User-initiated `make run` serves
the production manager and API together. Build output lives under
`web/dist/manager/browser`; override `RS_WEB_DIR` if moving it alongside a
desktop binary. Durable accounts and roles are in `RS_DATA` (default
`.local/data`). Session/grant invalidation also prevents pending OAuth codes
from reauthorizing an account after a password reset or delete/recreate cycle.

The initial manager development session leaves the normal data directory
uninitialized so its first browser visit can create the real administrator.
Test administrators and test passwords exist only in disposable test stores.
