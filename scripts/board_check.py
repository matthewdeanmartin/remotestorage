"""Live checks against the board (make board-check).

Read-only by default: every host name answers over HTTPS with a
certificate the household CA vouches for, plain HTTP serves only the trust
page, unknown host names are refused, CORS and WebFinger behave.

With RS_CHECK_USER set (password from RS_CHECK_PASSWORD or a hidden
prompt), it also signs in, authorizes a throwaway `boardcheck:rw` grant,
writes, reads, lists, conflicts, streams a 512 KiB upload, deletes
everything it wrote and revokes the grant. Nothing else is touched.

The board's address is resolved once (mDNS is the first thing to fail on
a weak signal) or taken from RS_BOARD_IP; TLS still checks the name.
"""
import base64
import getpass
import hashlib
import http.client
import json
import os
import re
import socket
import ssl
import sys
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

ROOT = Path(__file__).resolve().parent.parent
MANAGER = "remotestorage.local"
STORAGE = "rs-storage.local"
HOSTS = [MANAGER, STORAGE, "rs-notes.local", "rs-author.local", "rs-pages.local"]
CA = ROOT / "certs" / "household-ca.crt"
FAILURES = []


def check(name, ok, detail=""):
    print(f"{'PASS' if ok else 'FAIL'}  {name}{('  ' + detail) if detail else ''}")
    if not ok:
        FAILURES.append(name)


class Pinned(http.client.HTTPSConnection):
    """HTTPS to a fixed address, verifying the certificate for `host`."""

    def __init__(self, host, address, context):
        super().__init__(host, 443, timeout=30, context=context)
        self.address = address

    def connect(self):
        sock = socket.create_connection((self.address, 443), timeout=self.timeout)
        self.sock = self._context.wrap_socket(sock, server_hostname=self.host)


def request(address, host, method, path, body=None, headers=None, secure=True, sni_host=None):
    started = time.monotonic()
    if secure:
        context = ssl.create_default_context(cafile=str(CA))
        conn = Pinned(sni_host or host, address, context)
    else:
        conn = http.client.HTTPConnection(address, 80, timeout=30)
    headers = dict(headers or {})
    headers.setdefault("Host", host)
    try:
        conn.putrequest(method, path, skip_host=True, skip_accept_encoding=True)
        for k, v in headers.items():
            conn.putheader(k, v)
        if body is not None:
            conn.putheader("Content-Length", str(len(body)))
        conn.endheaders(body)
        response = conn.getresponse()
        data = response.read()
        headers = {k.lower(): v for k, v in response.getheaders()}
        return response.status, headers, data, time.monotonic() - started
    finally:
        conn.close()


def public_checks(ip):
    for host in HOSTS:
        # Published pages have no /health: a 404 from them over a verified
        # TLS connection still proves the name, certificate and routing.
        expected = 404 if host == "rs-pages.local" else 200
        try:
            status, _, body, took = request(ip, host, "GET", "/health")
            check(f"https://{host}/health -> {expected}", status == expected, f"{status}, {took * 1000:.0f} ms")
        except (OSError, ssl.SSLError) as e:
            check(f"https://{host}/health", False, str(e))
    status, headers, body, took = request(ip, MANAGER, "GET", "/", headers={"Accept-Encoding": "gzip"})
    check("manager page (gzip from flash)", status == 200 and headers.get("content-encoding") == "gzip",
          f"{len(body)} bytes in {took * 1000:.0f} ms")
    status, _, body, _ = request(ip, MANAGER, "GET", "/manage/status")
    setup = json.loads(body).get("setup_required") if status == 200 else None
    check("manager status", status == 200, f"setup_required={setup}")
    check("Shoji advertised", status == 200 and json.loads(body).get("shoji") == 1)
    status, _, _, _ = request(ip, MANAGER, "GET", "/manage/shoji/v1")
    check("Shoji requires sign-in", status == 401, str(status))
    status, _, _, _ = request(ip, "192.0.2.1", "GET", "/health", sni_host=MANAGER)
    check("unknown host name refused (421)", status == 421, str(status))
    status, _, _, _ = request(ip, MANAGER, "GET", "/trust", secure=False)
    check("plain HTTP serves the trust page", status == 200, str(status))
    status, _, _, _ = request(ip, MANAGER, "GET", "/manage/status", secure=False)
    check("plain HTTP refuses the manager", status == 403, str(status))
    status, headers, _, _ = request(ip, MANAGER, "GET", "/.well-known/webfinger?resource=acct:nobody@remotestorage.local")
    check("WebFinger: unknown account 404, readable cross-origin",
          status == 404 and headers.get("access-control-allow-origin") == "*", str(status))
    status, headers, _, _ = request(ip, STORAGE, "OPTIONS", "/storage/nobody/notes/x", headers={
        "Origin": "http://chores.local", "Access-Control-Request-Method": "PUT",
        "Access-Control-Request-Headers": "authorization, content-type, if-match"})
    check("storage CORS preflight", status == 204 and headers.get("access-control-allow-origin") == "*", str(status))
    status, _, body, _ = request(ip, MANAGER, "GET", "/.well-known/ops/health")
    summary = json.loads(body).get("status") if status == 200 else None
    check("ops health", status == 200 and summary in ("ok", "warn"), f"status={summary}")
    status, _, body, _ = request(ip, MANAGER, "GET", "/api/v1/sys")
    if status == 200:
        sys_info = json.loads(body)
        heap = sys_info.get("heap", {})
        print(f"      build {sys_info.get('build')}, uptime {sys_info.get('uptime_ms', 0) // 1000} s, "
              f"internal free {heap.get('internal_free')}, PSRAM free {heap.get('psram_free')}")


def authenticated_checks(ip, user, password):
    form = {"Content-Type": "application/x-www-form-urlencoded", "Origin": f"https://{MANAGER}"}
    status, headers, _, took = request(ip, MANAGER, "POST", "/login",
                                       urlencode({"username": user, "password": password}).encode(), form)
    check("sign in", status == 303, f"{took * 1000:.0f} ms (PBKDF2 on the board)")
    if status != 303:
        return
    cookie = headers["set-cookie"].split(";", 1)[0]
    params = dict(redirect_uri="https://rs-notes.local/demo", response_type="token",
                  client_id="board-check", scope="boardcheck:rw", state="board-check")
    status, _, _, _ = request(ip, MANAGER, "GET", f"/oauth/{user}?{urlencode(params)}", headers={"Cookie": cookie})
    check("consent page", status == 200, str(status))
    _, _, page, _ = request(ip, MANAGER, "GET", "/account", headers={"Cookie": cookie})
    csrf = re.search(r"name=csrf value='([^']+)'", page.decode("utf-8"))[1]
    params.update(csrf=csrf, decision="allow")
    status, headers, _, _ = request(ip, MANAGER, "POST", f"/oauth/{user}", urlencode(params).encode(),
                                    dict(form, Cookie=cookie))
    fragment = parse_qs(urlsplit(headers.get("location", "")).fragment)
    token = fragment.get("access_token", [None])[0]
    check("token issued", status == 303 and token is not None, str(status))
    if not token:
        return
    auth = {"Authorization": f"bearer {token}"}  # lower-case scheme on purpose
    base = f"/storage/{user}/boardcheck"
    try:
        status, headers, _, _ = request(ip, STORAGE, "PUT", f"{base}/small", b"hello board",
                                        dict(auth, **{"Content-Type": "text/plain", "If-None-Match": "*"}))
        etag = headers.get("etag")
        check("create document", status == 201 and etag, str(status))
        status, headers, body, _ = request(ip, STORAGE, "GET", f"{base}/small", headers=auth)
        check("read back exact bytes", status == 200 and body == b"hello board" and headers.get("etag") == etag)
        status, _, _, _ = request(ip, STORAGE, "GET", f"{base}/small", headers=dict(auth, **{"If-None-Match": etag}))
        check("conditional GET 304", status == 304, str(status))
        status, _, _, _ = request(ip, STORAGE, "PUT", f"{base}/small", b"stale",
                                  dict(auth, **{"Content-Type": "text/plain", "If-Match": '"stale"'}))
        check("stale write refused (412)", status == 412, str(status))
        big = os.urandom(512 * 1024)
        status, _, _, took = request(ip, STORAGE, "PUT", f"{base}/big", big,
                                     dict(auth, **{"Content-Type": "application/octet-stream"}))
        check("512 KiB streamed upload", status == 201, f"{status}, {len(big) / 1024 / took:.0f} KiB/s")
        status, _, body, took = request(ip, STORAGE, "GET", f"{base}/big", headers=auth)
        check("512 KiB download intact", status == 200 and hashlib.sha256(body).digest() == hashlib.sha256(big).digest(),
              f"{len(body) / 1024 / took:.0f} KiB/s")
        status, headers, body, _ = request(ip, STORAGE, "GET", f"{base}/", headers=auth)
        items = json.loads(body).get("items", {}) if status == 200 else {}
        check("folder listing", status == 200 and set(items) == {"small", "big"}, str(sorted(items)))
        status, _, _, _ = request(ip, STORAGE, "GET", f"/storage/{user}/", headers=auth)
        check("root listing outside scope refused (403)", status == 403, str(status))
    finally:
        for name in ("small", "big"):
            request(ip, STORAGE, "DELETE", f"{base}/{name}", headers=auth)
        grant = base64.urlsafe_b64encode(hashlib.sha256(token.encode()).digest()).decode().rstrip("=")
        status, _, _, _ = request(ip, MANAGER, "POST", "/account/revoke",
                                  urlencode({"csrf": csrf, "id": grant}).encode(), dict(form, Cookie=cookie))
        check("grant revoked", status == 303, str(status))
        status, _, _, _ = request(ip, STORAGE, "GET", f"{base}/", headers=auth)
        check("revoked token refused (401)", status == 401, str(status))
        request(ip, MANAGER, "POST", "/logout", urlencode({"csrf": csrf}).encode(), dict(form, Cookie=cookie))


def main():
    ip = os.environ.get("RS_BOARD_IP")
    if not ip:
        try:
            ip = socket.getaddrinfo(MANAGER, 443, socket.AF_INET)[0][4][0]
        except OSError as e:
            sys.exit(f"Cannot resolve {MANAGER} ({e}); set RS_BOARD_IP")
    print(f"Board at {ip} (pinned; certificates still checked by name)")
    public_checks(ip)
    user = os.environ.get("RS_CHECK_USER")
    if user:
        password = os.environ.get("RS_CHECK_PASSWORD") or getpass.getpass(f"Password for {user}: ")
        authenticated_checks(ip, user, password)
    else:
        print("      (set RS_CHECK_USER for the write/read/stream/revoke round trip)")
    if FAILURES:
        sys.exit(f"{len(FAILURES)} check(s) failed: {', '.join(FAILURES)}")
    print("All board checks passed.")


if __name__ == "__main__":
    main()
