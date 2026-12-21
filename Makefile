SHELL := bash
.DEFAULT_GOAL := help
CARGO ?= cargo
PYTHON ?= python
export PYTHONUTF8 := 1

.PHONY: help run build test fmt lint smoke setup client-test browser-test check add-user reset-password web start verify certs bundle-web firmware board-mac board-backup flash monitor board-check board-perf check-mac firmware-update board-data-backup board-data-restore board-reset
help:
	@printf '%s\n' 'make setup        Install locked JS test dependencies' 'make run          Serve on http://127.0.0.1:8095' 'make check        Formatting, clippy, Rust tests, HTTP/restart smoke, JS interoperability, browser tests' 'make smoke        Real local HTTP conformance and mock Mastodon' 'make client-test  remoteStorage.js interoperability' 'make browser-test Two browser contexts and consent flow' 'make fmt          Format Rust code' '' 'Board (ESP32-S3 N16R8, https://remotestorage.local; see docs/RUNBOOK.md):' 'make certs        Board certificate from the household CA (all five host names)' 'make firmware     Build the board image (no board access)' 'make board-mac PORT=COMn     Read the chip and MAC (bootloader mode)' 'make board-backup PORT=COMn  Full 16 MB flash read before a first install' 'make firmware-update PORT=COMn  Update the app, keep all data' 'make board-data-backup PORT=COMn  Copy records + documents off the board' 'make board-data-restore PORT=COMn STAMP=..  Put a data backup back' 'make board-reset PORT=COMn   Restart the board' 'make flash PORT=COMn ERASE_EVERYTHING=yes  First install only (erases the board)' 'make monitor PORT=COMn       Serial log (no reset)' 'make board-check  Live HTTPS checks against remotestorage.local' 'make board-perf   Measure verified HTTP/2 on the board'
setup:
	npm ci
	npx playwright install chromium
add-user:
	bash scripts/password-command.sh add-user "$(ACCOUNT)"
reset-password:
	bash scripts/password-command.sh reset-password "$(ACCOUNT)"
run: web
	$(CARGO) run --locked -- serve
start: build web
	node scripts/start-local.mjs
build:
	$(CARGO) build --locked
web:
	npm run build
test:
	$(CARGO) test --locked --features ops
fmt:
	$(CARGO) fmt
lint:
	$(CARGO) fmt --check
	$(CARGO) clippy --locked --all-targets -- -D warnings
	$(CARGO) clippy --locked --all-targets --features ops -- -D warnings
	node --check web/demo.js
	node --check web/author.js
	node --check web/mini-client.js
	$(PYTHON) -X utf8 -m py_compile scripts/smoke.py
smoke: build
	$(PYTHON) -X utf8 scripts/smoke.py
client-test: build
	node scripts/client-test.mjs
browser-test: build web
	npx playwright test
check:
	"$(MAKE)" web
	"$(MAKE)" lint
	"$(MAKE)" test
	"$(MAKE)" smoke
	"$(MAKE)" client-test
	"$(MAKE)" browser-test

verify: build
	$(CARGO) run --locked -- verify

# ---- ESP32-S3 board -------------------------------------------------------
MFW := ../microcontroller/miniframework
FIRMWARE_DIR ?= C:/tmp/rs-s3
FIRMWARE_OUT := $(FIRMWARE_DIR)/xtensa-esp32s3-espidf/release
ESPTOOL ?= python -m esptool
BAUD ?= 460800

certs:
	MINIFRAMEWORK_CERT_NAMES=rs-storage.local,rs-notes.local,rs-author.local,rs-pages.local \
	  bash $(MFW)/tools/certs.sh . remotestorage

bundle-web: web
	node $(MFW)/tools/bundle-web.mjs web/dist/manager/browser .embuild/web

firmware: certs bundle-web
	CHIP=esp32s3 FLASH_SIZE=16MB APP_LIMIT=0x300000 CARGO_TARGET_DIR=$(FIRMWARE_DIR) \
	  MINIFRAMEWORK_ENV=$(abspath ../mastomini/mastomini_rs/.env) \
	  RS_BUILD=$$(date -u +%Y%m%d%H%M%S) \
	  bash $(MFW)/tools/build-firmware.sh . remotestorage-esp32

board-mac:
	@[ -n "$(PORT)" ] || { echo 'Set PORT=COMn' >&2; exit 2; }
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --after no-reset read-mac

board-backup:
	@[ -n "$(PORT)" ] || { echo 'Set PORT=COMn' >&2; exit 2; }
	mkdir -p .local/board-backups
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --after no-reset read-flash 0 0x1000000 .local/board-backups/flash-$$(date -u +%Y%m%dT%H%M%SZ).bin
	sha256sum .local/board-backups/*.bin

# The one board this repo deploys to. Changing it is a deliberate edit (runbook).
BOARD_MAC ?= a4:cb:8f:d3:60:38
CONFIRM_MAC ?= $(BOARD_MAC)
# On this board's USB-Serial/JTAG an RTS reset can leave the chip in the ROM
# loader; the watchdog reset reliably starts the app.
AFTER := --after watchdog-reset

# Refuses unless the board on PORT has CONFIRM_MAC (default: BOARD_MAC).
check-mac:
	@[ -n "$(PORT)" ] || { echo 'Set PORT=COMn' >&2; exit 2; }
	@mac=$$($(ESPTOOL) --chip esp32s3 --port $(PORT) $(AFTER) read-mac 2>&1 | awk '/^MAC:/ && !m {m = tolower($$2)} END {print m}' | tr -d '\r'); \
	  echo "Board MAC: $$mac"; \
	  [ -n "$$mac" ] && [ "$$mac" = "$$(echo $(CONFIRM_MAC) | tr A-Z a-z)" ] || { echo "MAC mismatch (expected $(CONFIRM_MAC)); nothing written" >&2; exit 1; }

# FIRST INSTALL ONLY: erases the whole flash (household records, documents,
# Wi-Fi state), writes bootloader, partition table and app.
flash:
	@[ "$(ERASE_EVERYTHING)" = yes ] || { echo 'make flash erases all household data. For updates use make firmware-update. Add ERASE_EVERYTHING=yes to proceed.' >&2; exit 2; }
	"$(MAKE)" check-mac
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before default-reset --after no-reset erase-flash
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before no-reset $(AFTER) write-flash \
	  --flash-mode dio --flash-size 16MB \
	  0x0 $(FIRMWARE_OUT)/bootloader.bin 0x8000 $(FIRMWARE_OUT)/partition-table.bin \
	  0x10000 $(FIRMWARE_OUT)/remotestorage-esp32.bin

# Routine update over USB: writes only the app (ota_0) and clears the boot
# selection so ota_0 runs. NVS, rsdb records and storage documents are kept.
firmware-update: check-mac
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before default-reset --after no-reset erase-region 0x610000 0x2000
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before no-reset $(AFTER) write-flash \
	  --flash-mode dio --flash-size 16MB 0x10000 $(FIRMWARE_OUT)/remotestorage-esp32.bin

# Raw copy of the household data (rsdb records + storage documents), taken
# with the app stopped (the chip is in its loader while reading), then restarted.
board-data-backup: check-mac
	mkdir -p .local/board-backups
	stamp=$$(date -u +%Y%m%dT%H%M%SZ); \
	  $(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before default-reset --after no-reset read-flash 0x620000 0x200000 .local/board-backups/rsdb-$$stamp.bin && \
	  $(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before no-reset $(AFTER) read-flash 0x820000 0x7D0000 .local/board-backups/storage-$$stamp.bin && \
	  sha256sum .local/board-backups/*-$$stamp.bin | tee .local/board-backups/data-$$stamp.sha256

# Puts a board-data-backup back (STAMP=yyyymmddThhmmssZ). Replaces all
# current household data on the board.
board-data-restore: check-mac
	@[ -n "$(STAMP)" ] || { echo 'Set STAMP= to a board-data-backup timestamp' >&2; exit 2; }
	sha256sum -c .local/board-backups/data-$(STAMP).sha256
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before default-reset --after no-reset write-flash 0x620000 .local/board-backups/rsdb-$(STAMP).bin
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --baud $(BAUD) --before no-reset $(AFTER) write-flash 0x820000 .local/board-backups/storage-$(STAMP).bin

# Restart the board (watchdog reset).
board-reset: check-mac
	$(ESPTOOL) --chip esp32s3 --port $(PORT) --before default-reset $(AFTER) read-mac

monitor:
	@[ -n "$(PORT)" ] || { echo 'Set PORT=COMn' >&2; exit 2; }
	$(PYTHON) -X utf8 scripts/monitor.py $(PORT)

board-check:
	$(PYTHON) -X utf8 scripts/board_check.py

board-perf:
	node scripts/board-perf.mjs
