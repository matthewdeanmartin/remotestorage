# Manager sprints, 2026-11

Three sprints of Angular manager features for end users, administrators and
app developers (today LLMs; one day hand-written code). Each sprint ends with
`make check` green, a firmware update to the board, and `make board-check`.
Out of scope by decision: OTA from the UI, and sharing data across apps or
people (not in the remoteStorage draft; too big for now).

Constraints: every page is a lazy route (each 64 KiB costs about a second of
HTTPS on the board); server state is bounded; anything durable is a record.
Existing headings, labels and button names stay, so the browser suite keeps
guarding the flows it covers.

## Results

All three sprints are built, tested and deployed (see the log in
RUNBOOK.md). Acceptance: `make check` with 55 Rust tests and 21 browser
tests, including the generated starter app run end to end against the real
consent page, invites used once, trash restore, request logs, and a
chunk-download failure recovered with "Try again". Each sprint was deployed
with `make board-data-backup` + `make firmware-update` and `make board-check`
13/13. Bugs the tests found on the way: a store-lock deadlock (now a guarded
panic), stale Connected apps after granting in another tab, the starter app
hiding its own conflict message, the manager CSP blocking the API explorer.

## Sprint 1: structure, board health and capacity, settings

- Restructure the single-component manager: hash routes (no server change),
  one shared state service, a shell, a lazy component per page.
- Admin **Board health**: board facts (`/api/v1/sys`), ops checks, and a new
  `GET /manage/capacity`: FAT and NVS-record usage, document caps, sum of
  quotas versus flash (overcommit), per-account live and history bytes.
- Capacity checks in `/.well-known/ops/health` for the SRE bot.
- Admin **Settings** stored as one record: household name, default quota for
  new accounts, allowed household HTTP app origins (was build-time only).

## Sprint 2: developers and per-app view

- **Developer** page: starter kit (a single-file HTML app for a board or any
  static host, using the household address) and an LLM brief (Markdown, every
  fact an agent needs: endpoints, scopes, ETags, CORS, limits, pitfalls).
- **Developer tokens**: scoped, short-lived, own account only, listed with
  connected apps.
- **API explorer**: folder listings, headers, ETags, conditional writes.
- **Per-app view** of connected apps: modules, documents and bytes per app,
  make read-only, disconnect, disconnect and delete its module data.
- **Export**: one zip of an account's documents, streamed.

## Sprint 3: invites, activity log, trash

- **Invite links**: admin creates a one-time link; the person picks their own
  username (or a preset one) and password.
- **Activity log**: a bounded, durable security log (sign-ins, coalesced
  failures, grants, revocations, admin changes, invites, exports). Admins see
  all; everyone sees their own under Account & security.
- **Per-app request log** (RAM only) on the developer and app pages.
- **Trash**: recently deleted documents (from version history), restore,
  delete forever, empty trash; retention stated from the board's limits.
