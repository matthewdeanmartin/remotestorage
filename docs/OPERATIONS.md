# Desktop operations

## Password accounts

The Angular manager at `/` supports first-run admin setup, account management,
and password changes. Passwords require four characters with no complexity
rules. See MANAGER.md. Stop the server before operator CLI commands. The default data directory is
`.local/data`; consistently set `RS_DATA` if you choose a different one.

```sh
make add-user ACCOUNT=alice
cargo run --locked -- users
make reset-password ACCOUNT=alice
```

The password prompt does not echo. Password reset invalidates that user's
browser sessions and all connected-app grants, leaving other users alone.
Accounts are administrator-created in the manager or through the offline CLI.
Anonymous account creation is restricted to first-run administrator setup.
Passwords use PBKDF2-HMAC-SHA256 with an independent random 256-bit salt:
600,000 iterations on the desktop. A board profile sets a lower cost for new
passwords (recorded in the salt, so existing passwords keep working); see
`Limits` in `src/lib.rs` and RUNBOOK.md.

Browser sessions last 12 hours; app tokens last 30 days. Users revoke grants
on `/account`. Session and app-token secrets are stored as SHA-256 digests.
Token expiry is checked on every access. Authorization codes last two minutes,
are single use, and do not survive a restart. Mastodon login state lasts ten
minutes, is browser-bound and also does not survive a restart.

## Mastodon sign-in

Password sign-in works without Mastodon. To enable Mastodon, register an app
on the household instance (Development / New application), with scope
`read:accounts` and this exact redirect URI at the default origin:

```text
http://127.0.0.1:8095/auth/callback
```

Use the real configured origin if different. The instance must permit the
registered loopback callback. Set these environment variables in Git Bash:

```sh
export RS_MASTODON_ORIGIN=https://your-household-instance.example
read -r -p 'Mastodon client ID: ' RS_MASTODON_CLIENT_ID
read -r -s -p 'Mastodon client secret: ' RS_MASTODON_CLIENT_SECRET
printf '\n'
export RS_MASTODON_CLIENT_ID RS_MASTODON_CLIENT_SECRET
```

With the server stopped, assign the person's **numeric account ID** from
that instance's API, then start the server with the same provider settings:

```sh
RS_MASTODON_ACCOUNT_ID=42 cargo run --locked -- link-mastodon alice
make run
```

Alternatively set `RS_MASTODON_ACCOUNT_ID` during `make add-user`. Mappings
include both instance origin and ID. Changing the trusted instance does not
let an identically numbered account on another instance inherit storage.
Usernames, display names and emails are never used for automatic linking.
Unassigned Mastodon identities cannot create or access a household account.

The login page offers Mastodon only when configured. Sign-in uses a random
state and S256 PKCE, exchanges the code server-side, and verifies the account
with `/api/v1/accounts/verify_credentials`. The upstream access token is not
stored or passed to remoteStorage apps. It remains an upstream token until
Mastodon expires it or the user revokes the registered application there.

Outbound HTTPS uses the framework's rustls/public roots and optional
`RS_MASTODON_CA_DER`. No CA or certificate is generated. No real household
Mastodon credentials were available during implementation: the full network
flow is tested with a local mock, and actual deployment certificate/proxy
behavior still needs verification against your instance.

## Backup and recovery

Ctrl+C stops accepting connections and drains bounded in-flight workers before
releasing the store lock. An ordinary completed write is already synced before
its success response; no separate shutdown flush is required.

1. Stop the server.
2. Use the verified backup command described below.
3. Restart the server. Restore into a new directory and select it with `RS_DATA`.

Data lives in `records/` (one small file per account, document, revision
list, launcher list, session and grant; the board keeps the same records in
NVS) and `blobs/` (document bytes, named by SHA-256, fanned out by the first
two hex digits). A write syncs the blob first, then writes only the records
that changed, each through a synced temporary file and an atomic rename. An
interrupted write may leave an orphan blob, a `.part` upload or a `.tmp`
record; none is ever read as data, and `gc` removes them. Records of an
account whose deletion was interrupted are discarded at the next start.

Startup does not hash every blob (slow on a board). A blob's length is checked
when it is opened and its hash while it is read (a mismatch is logged as
`blob_corrupt`). `make verify` checks every referenced blob completely; run it
after restoring a backup or when a corrupt-blob event appears.

A schema-1 `manifest.json` from earlier versions is migrated on first start
(blobs are moved and checked) and kept as `manifest.migrated.json`.

Windows sudden-power-loss guarantees depend on filesystem/device behavior;
the restart and failed-publication tests do not simulate a physical power cut.
On Unix the parent directories are synced as well. Keep backups outside the
active data directory. Stored documents are ordinary unencrypted local files;
the data directory needs the same privacy protections as other household data.

Retained history survives garbage collection; only unreferenced blobs are removed:

```sh
# Server stopped; only unreferenced files inside this store's blobs/ are removed.
cargo run --locked -- gc
```

GC is not a rollback API. Logical account quota counts current documents;
disk space also includes bounded history and unreferenced blobs pending maintenance. Do not run a generic
recursive cleanup against a running data directory.

## Desktop limits and framework boundary

- 1 MiB maximum document upload; 16 MiB logical account quota by default.
- 4,096 documents per account; 64 accounts.
- 16 active sessions and 64 app grants per user.
- 128 pending authorization codes; 64 pending Mastodon logins.
- Ten password attempts per username per minute, with a bounded bucket map.
- Eight HTTP workers plus a queue of 16 connections. Header limit 16 KiB,
  request URI limit 4 KiB, idle read timeout five seconds, total ingress
  deadline 15 seconds. One request per connection, with `Connection: close`.

The app implements miniframework `Service`, uses `Site::respond` for routing,
CORS, HEAD semantics and response serialization, streams downloaded files
through `Reply::stream`, and uses framework `Fetch` for Mastodon HTTPS.
It disables framework gzip so stored document bytes and strong ETags remain
consistent. Incoming chunked bodies are bounded and decoded by the app's
desktop adapter before the framework HTTP parser sees the request.

## The household board

The board deployment (`https://remotestorage.local`) has its own runbook:
[RUNBOOK.md](RUNBOOK.md).

Public internet hosting and a public signup service are out of scope.

The later one-page authoring mini app adds a loopback-only publishing listener
on port 8096, distinct from the manager origin. It serves each account's public
www/default subtree. See LAUNCHING_AND_AUTHORING.md for the layout, additional
environment variables and the difference from the complete historical
web-authoring extension proposal.


## Recovery and lifecycle operations

All successful overwrites and deletions retain prior bytes transactionally,
including changes through the manager and remoteStorage protocol. Each account
retains at most 20 revisions for 30 days, with historical bytes capped at that
account's live quota (desktop profile; the board keeps 5 for 7 days). Oldest revisions are evicted first. Live data plus history
can therefore consume twice the quota, plus uncollected blobs and backups.

The Documents screen offers revision restore and permanent history discard.
Restore enforces current-version preconditions, quotas and path conflicts and
creates a fresh ETag. Account deletion removes history too. No inactive account
or live document is automatically deleted. External backups are independent and
must be expired separately by the operator.

Stop the server before these commands (use the correct RS_DATA):

- cargo run --locked -- maintain: expire sessions, grants and revisions, then
  garbage-collect unreferenced blobs. Run periodically for idle stores.
- make verify: hash every referenced blob; lists any missing or corrupt one.
- cargo run --locked -- stats: JSON counts of accounts, documents, live bytes,
  historical bytes, revisions and credentials.
- cargo run --locked -- backup /c/backups/rs-snapshot: copy to a NEW directory,
  sync blobs and records, then reopen and `verify` every blob before success.
- cargo run --locked -- restore-backup /c/backups/rs-snapshot /c/recovered/rs:
  verify and copy into a NEW directory. Start with RS_DATA=/c/recovered/rs after
  checking the result. The current store is never overwritten.

Failed backup/restore operations may leave partial destinations; only use a
snapshot after successful completion. Snapshots include password hashes and
private documents: protect them as sensitive data. Sessions and app grants are
excluded so recovery cannot resurrect old access. Users sign in and reconnect
apps after restore. This application does not encrypt or schedule backups.
Keep copies on separate storage, test restores and set backup retention.
Windows sudden-power-loss durability remains filesystem/OS dependent.

Successful transactions prune expired sessions, grants and history. Plain gc
preserves retained revisions; maintain first expires them. Physical reclamation
is offline and does not run automatically. There is no automatic inactivity
account deletion or removal of live files.

## Observability

JSON lines on stderr report http_response (status, send_duration_ms, send_ok)
store_commit (records written, accounts, documents) and blob_corrupt (a
blob whose length or hash does not match on read). They omit URLs,
bodies, cookies, credentials and tokens. Send duration covers transmission,
not total processing time. Collect stderr with external rotation/retention;
there is no internal log-file accumulation or tamper-proof audit trail.
Offline stats exposes aggregate usage; credential counts include expired entries
until maintenance runs.

Administrators can GET /manage/metrics while the server is running for live and
historical usage, document/revision counts, and active session/grant counts.
