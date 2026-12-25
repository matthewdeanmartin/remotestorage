# remoteStorage

Use Git Bash and Makefile targets. Never commit or push without explicit
authorization. Python must run with `python -X utf8`; text files use
explicit UTF-8.

The Angular manager lives in web/manager; `make web` builds production assets.
The first real visitor creates the admin. Never pre-create a default admin or
password in the normal data directory or on the board. Passwords require four
characters with no complexity rules, per the owner. Keep manager permissions
enforced in Rust.

`make check` is the desktop acceptance gate: format, clippy with warnings as
errors, Rust unit/integration tests, real HTTP/restart conformance smoke,
remoteStorage.js interoperability, and browser tests. Keep the protocol
matrix and sprint evidence current. Run it before every firmware build.

The sibling framework is a path dependency that fifteen apps share. A change
there needs their tests too (see its AGENTS.md). Protocol responses must preserve opaque bytes
and strong ETags; never apply dynamic gzip to stored documents.

## The board

`https://remotestorage.local` runs on one ESP32-S3 N16R8 DevKitC-1. Its MAC,
layout and procedures are in [docs/RUNBOOK.md](docs/RUNBOOK.md); read it
before any board work.

- Ask the owner before flashing, erasing or resetting it, unless the current
  request clearly authorizes that specific action. Reading its serial log
  (`make monitor`, which never resets) and `make board-check` are safe.
- `make flash` erases everything, household documents included. A firmware
  update must keep the `rsdb` and `storage` partitions: write only the app
  slot (see the runbook), never `erase-flash`.
- `make update PORT=COMn` installs only the app and saves the old one;
  `make undo` puts it back. Shared commands:
  [board guide](../microcontroller/miniframework/docs/BOARDS.md).
- Never touch other household boards (ops-api.local is also an N16R8; check
  the MAC every time). `make flash` refuses a MAC mismatch.
- Never create a certificate authority. `make certs` uses the household CA.
- Desktop and board share every handler. Board-only code is `src/board.rs`
  (the only place `unsafe` is allowed) and `src/bin/esp32.rs`.
