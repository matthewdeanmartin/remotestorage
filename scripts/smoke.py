"""Real desktop HTTP, restart, OAuth, and configured Mastodon conformance.

No third-party Python dependencies. No board or external network access.
"""
from __future__ import annotations

import base64
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import threading
import time
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlsplit

ROOT = Path(__file__).resolve().parents[1]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
BINARY = TARGET / "debug" / ("remotestorage.exe" if os.name == "nt" else "remotestorage")
PASSWORD = "household-smoke-password-42"


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Harness:
    def __init__(self, data, provider=None):
        self.port = free_port()
        self.base = f"http://127.0.0.10:{self.port}"
        self.storage_port = free_port()
        self.notes_port = free_port()
        self.author_port = free_port()
        self.legacy_port = free_port()
        self.storage_base = f"http://127.0.0.2:{self.storage_port}"
        self.notes_base = f"http://127.0.0.3:{self.notes_port}"
        self.publish_port = free_port()
        self.env = dict(os.environ, RS_DATA=str(data), RS_ORIGIN=self.base,
                        RS_ADDR=f"127.0.0.10:{self.port}", RS_QUOTA_BYTES="32768",
                        RS_STORAGE_ADDR=f"127.0.0.2:{self.storage_port}", RS_STORAGE_ORIGIN=self.storage_base,
                        RS_NOTES_ADDR=f"127.0.0.3:{self.notes_port}", RS_NOTES_ORIGIN=self.notes_base,
                        RS_AUTHOR_ADDR=f"127.0.0.4:{self.author_port}", RS_AUTHOR_ORIGIN=f"http://127.0.0.4:{self.author_port}",
                        RS_LEGACY_ADDR=f"127.0.0.1:{self.legacy_port}", RS_LEGACY_ORIGIN=f"http://127.0.0.1:{self.legacy_port}",
                        RS_PUBLISH_ADDR=f"127.0.0.1:{self.publish_port}", RS_PUBLISH_ORIGIN=f"http://127.0.0.1:{self.publish_port}")
        for name in list(self.env):
            if name.startswith("RS_MASTODON_"):
                del self.env[name]
        if provider:
            self.env.update(RS_MASTODON_ORIGIN=provider,
                            RS_MASTODON_CLIENT_ID="mock-client",
                            RS_MASTODON_CLIENT_SECRET="mock-secret")
        self.process = None

    def add(self, name, mastodon_id=None):
        env = dict(self.env, RS_PASSWORD=PASSWORD)
        if mastodon_id:
            env["RS_MASTODON_ACCOUNT_ID"] = mastodon_id
        subprocess.run([str(BINARY), "add-user", name], env=env, check=True,
                       capture_output=True, text=True, encoding="utf-8")

    def start(self):
        self.server_log = tempfile.TemporaryFile()
        self.process = subprocess.Popen([str(BINARY), "serve"], env=self.env,
                                        stdout=subprocess.DEVNULL, stderr=self.server_log)
        for _ in range(100):
            if self.process.poll() is not None:
                self.server_log.seek(0)
                raise AssertionError(self.server_log.read().decode("utf-8"))
            try:
                if self.request("GET", "/health")[0] == 200:
                    return
            except OSError:
                pass
            time.sleep(0.05)
        raise AssertionError("server did not start")

    def stop(self):
        if self.process:
            self.process.terminate()
            self.process.wait(timeout=10)
            self.server_log.close()
            self.process = None

    def request(self, method, path, body=None, headers=None, chunked=False):
        is_storage = path.startswith("/storage/") or path == "/oauth/token"
        conn = http.client.HTTPConnection("127.0.0.2" if is_storage else "127.0.0.10", self.storage_port if is_storage else self.port, timeout=10)
        try:
            conn.request(method, path, body, headers or {}, encode_chunked=chunked)
            response = conn.getresponse()
            return response.status, {k.lower(): v for k, v in response.getheaders()}, response.read()
        finally:
            conn.close()

    def post(self, path, data, cookie=None, origin=True):
        headers = {"Content-Type": "application/x-www-form-urlencoded"}
        if origin:
            headers["Origin"] = self.base
        if cookie:
            headers["Cookie"] = cookie
        return self.request("POST", path, urlencode(data), headers)

    def login(self, user="alice"):
        result = self.post("/login", {"username": user, "password": PASSWORD})
        assert result[0] == 303, result
        return result[1]["set-cookie"].split(";", 1)[0]

    def csrf(self, cookie):
        result = self.request("GET", "/account", headers={"Cookie": cookie})
        assert result[0] == 200
        return re.search(r"name=csrf value='([^']+)'", result[2].decode("utf-8"))[1]

    def authorize(self, cookie, scope="notes:rw", kind="token", **extra):
        params = dict(redirect_uri=f"{self.notes_base}/demo", response_type=kind,
                      client_id="ignored-unregistered-client", scope=scope, state="opaque-state")
        params.update(extra)
        response = self.request("GET", "/oauth/alice?" + urlencode(params), headers={"Cookie": cookie})
        assert response[0] == 200, response
        params.update(csrf=self.csrf(cookie), decision="allow")
        response = self.post("/oauth/alice", params, cookie)
        assert response[0] == 303, response
        target = urlsplit(response[1]["location"])
        values = parse_qs(target.fragment if kind == "token" else target.query)
        assert values["state"] == ["opaque-state"]
        return values


class MockMastodon(BaseHTTPRequestHandler):
    verifier = None
    identity = "42"
    exchanges = 0

    def log_message(self, *_):
        pass

    def reply(self, data, status=200):
        body = json.dumps(data).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        params = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode("utf-8"))
        assert self.path == "/oauth/token"
        assert params["client_secret"] == ["mock-secret"]
        assert params["code"] == ["mock-code"]
        challenge = base64.urlsafe_b64encode(hashlib.sha256(params["code_verifier"][0].encode("utf-8")).digest()).decode("ascii").rstrip("=")
        assert challenge == self.verifier
        type(self).exchanges += 1
        self.reply({"access_token": "upstream-token-not-for-apps"})

    def do_GET(self):
        assert self.path == "/api/v1/accounts/verify_credentials"
        assert self.headers["Authorization"] == "Bearer upstream-token-not-for-apps"
        self.reply({"id": self.identity, "acct": "household-person"})


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), MockMastodon)
    thread = threading.Thread(target=mock.serve_forever, daemon=True)
    thread.start()
    with tempfile.TemporaryDirectory(prefix="remotestorage-smoke-") as data:
        h = Harness(data, f"http://127.0.0.1:{mock.server_port}")
        try:
            h.add("alice", "42")
            h.add("bob")
            h.start()
            # The Angular manager can bootstrap an admin even with older member accounts.
            setup_headers = {"Origin": h.base, "Content-Type": "application/json"}
            admin = h.request("POST", "/manage/setup", json.dumps({"username": "admin", "password": "1234"}), setup_headers)
            assert admin[0] == 200, admin
            admin_cookie = admin[1]["set-cookie"].split(";", 1)[0]
            admin_me = h.request("GET", "/manage/me", headers={"Cookie": admin_cookie})
            admin_csrf = json.loads(admin_me[2])["csrf"]
            assert json.loads(admin_me[2])["admin"] is True
            assert h.request("POST", "/manage/setup", json.dumps({"username": "another", "password": "abcd"}), setup_headers)[0] == 409
            assert h.post("/login", {"username": "alice", "password": PASSWORD}, origin=False)[0] == 403
            assert h.post("/login", {"username": "alice", "password": "wrong"})[0] == 401
            cookie = h.login()
            csrf = h.csrf(cookie)
            website_token = h.authorize(cookie, scope="www:rw")["access_token"][0]
            website = b"<!doctype html><h1>A persistent household website</h1>"
            assert h.request("PUT", "/storage/alice/public/www/default/index.html", website,
                             {"Authorization": f"Bearer {website_token}", "Content-Type": "text/html"})[0] == 201
            def published():
                connection = http.client.HTTPConnection("127.0.0.1", h.publish_port, timeout=5)
                try:
                    connection.request("GET", "/alice/")
                    response = connection.getresponse()
                    return response.status, response.read()
                finally:
                    connection.close()
            assert published() == (200, website)
            assert h.post("/logout", {"csrf": "wrong"}, cookie)[0] == 403
            assert h.request("GET", "/oauth/alice?" + urlencode(dict(redirect_uri="javascript:alert(1)", scope="notes:rw", response_type="token")), headers={"Cookie": cookie})[0] == 400
            token = h.authorize(cookie)["access_token"][0]
            headers = {"Authorization": f"Bearer {token}", "Origin": "https://other-app.example"}
            put = dict(headers, **{"Content-Type": "application/octet-stream", "If-None-Match": "*"})
            blob = b"\x00\xff\x80household bytes"
            result = h.request("PUT", "/storage/alice/notes/a", iter([blob[:3], blob[3:]]), dict(put, **{"Transfer-Encoding": "chunked"}), chunked=True)
            assert result[0] == 201, result
            tag = result[1]["etag"]
            # Generic board screens use the manager's session and cannot switch identity.
            view = "/manage/shoji"
            accept = {"Accept": "application/json"}
            guest = json.loads(h.request("GET", view, headers=accept)[2])
            assert guest["schema"] == "shoji.ui/1" and not guest["account"]
            login = next(c["target"] for c in guest["controls"] if c["kind"] == "submit")
            credentials = json.dumps({"username": "alice", "password": PASSWORD})
            assert h.request("POST", login, credentials, dict(setup_headers, Origin="https://other-app.example"))[0] == 403
            signed = h.request("POST", login, credentials, setup_headers)
            assert signed[0] == 200
            signed_headers = dict(accept, Cookie=signed[1]["set-cookie"].split(";", 1)[0])
            listing = json.loads(h.request("GET", view + "?user=bob", headers=signed_headers)[2])
            assert listing["account"] == "alice" and any("notes/" in c["label"] for c in listing["controls"])
            quota = json.loads(h.request("GET", view + "?page=storage", headers=signed_headers)[2])
            assert any(c["label"] == "Bytes used" for c in quota["controls"])
            shoji = "/manage/shoji/v1"
            owner = {"Cookie": cookie}
            assert h.request("GET", shoji)[0] == 401
            assert h.request("GET", shoji + "?user=bob", headers=owner)[0] == 403
            assert h.request("GET", shoji + "?path=..", headers=owner)[0] == 400
            root = json.loads(h.request("GET", shoji, headers=owner)[2])
            assert root["type"] == "view" and root["version"] == 1
            assert any(r["folder"] and r["name"] == "notes" for r in root["rows"])
            snapshot = json.loads(h.request("GET", shoji + "?path=notes&filter=A&page=100", headers=owner)[2])
            assert snapshot["breadcrumbs"] == ["alice", "notes"] and snapshot["page"] == 0
            assert snapshot["rows"][0]["revision"] == tag.strip('"')
            assert snapshot["rows"][0]["bytes"] == len(blob)
            get = h.request("GET", "/storage/alice/notes/a", headers=headers)
            assert get[0] == 200 and get[2] == blob and get[1]["etag"] == tag
            assert get[1]["access-control-allow-origin"] == "*"
            assert "sandbox" in get[1]["content-security-policy"]
            head = h.request("HEAD", "/storage/alice/notes/a", headers=headers)
            assert head[2] == b"" and int(head[1]["content-length"]) == len(blob)
            assert h.request("GET", "/storage/bob/notes/a", headers=headers)[0] == 403
            assert h.request("GET", "/storage/alice/public/notes/", headers={})[0] == 401
            assert h.request("PUT", "/storage/alice/notes/a", b"overwrite", put)[0] == 412
            assert h.request("PUT", "/storage/alice/notes/big", b"x" * 32768, put)[0] == 507
            assert h.request("GET", "/storage/alice/notes/a", headers=dict(headers, **{"If-None-Match": tag}))[0] == 304
            # Authorization codes are bound to redirect, client, S256 and one use.
            verifier = "a" * 43
            challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode("ascii")).digest()).decode("ascii").rstrip("=")
            code = h.authorize(cookie, kind="code", code_challenge=challenge, code_challenge_method="S256")["code"][0]
            exchange = dict(grant_type="authorization_code", code=code, code_verifier=verifier, client_id="ignored-unregistered-client", redirect_uri=f"{h.notes_base}/demo")
            assert h.post("/oauth/token", exchange)[0] == 200
            assert h.post("/oauth/token", exchange)[0] == 400
            bad = h.authorize(cookie, kind="code", code_challenge=challenge, code_challenge_method="S256")["code"][0]
            assert h.post("/oauth/token", dict(exchange, code=bad, code_verifier="b" * 43))[0] == 400
            assert h.post("/oauth/token", dict(exchange, code=bad))[0] == 400
            # The browser state cookie binds Mastodon login, with real network exchange.
            start = h.request("GET", "/auth/mastodon")
            assert start[0] == 303
            params = parse_qs(urlsplit(start[1]["location"]).query)
            MockMastodon.verifier = params["code_challenge"][0]
            bound = start[1]["set-cookie"].split(";", 1)[0]
            callback = "/auth/callback?" + urlencode(dict(state=params["state"][0], code="mock-code"))
            assert h.request("GET", callback)[0] == 403
            signed_in = h.request("GET", callback, headers={"Cookie": bound})
            assert signed_in[0] == 303 and "rs_session=" in signed_in[1]["set-cookie"], signed_in
            assert h.request("GET", callback, headers={"Cookie": bound})[0] == 403
            assert MockMastodon.exchanges == 1
            # Reject ambiguous framing at the real socket boundary.
            with socket.create_connection((urlsplit(h.base).hostname, h.port), timeout=5) as sock:
                sock.sendall(f"PUT /storage/alice/notes/a HTTP/1.1\r\nHost: 127.0.0.10:{h.port}\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n0\r\n\r\n".encode("ascii"))
                assert b" 400 " in sock.recv(4096).split(b"\r\n", 1)[0]
            h.stop()
            records = "".join(p.read_text(encoding="utf-8") for p in (Path(data) / "records").iterdir())
            assert '"k":"meta"' in records
            assert PASSWORD not in records and token not in records and "upstream-token-not-for-apps" not in records
            # Leftovers of an interrupted record write or upload are ignored.
            (Path(data) / "records" / "uinterrupted.tmp").write_text("not committed", encoding="utf-8")
            (Path(data) / "blobs" / "interrupted.part").write_text("not committed", encoding="utf-8")
            h.start()
            assert h.request("GET", "/storage/alice/notes/a", headers=headers)[2] == blob
            assert published() == (200, website)
            assert h.request("GET", "/account", headers={"Cookie": cookie})[0] == 200
            # The account export is a valid zip over a real socket, read by a real unzip.
            exported = h.request("GET", "/manage/export", headers={"Cookie": cookie})
            assert exported[0] == 200 and int(exported[1]["content-length"]) == len(exported[2]), exported[:2]
            with zipfile.ZipFile(io.BytesIO(exported[2])) as archive:
                assert archive.testzip() is None
                listing = json.loads(archive.read("remotestorage-export.json"))
                assert listing["documents"], listing
                for item in listing["documents"]:
                    assert len(archive.read(item["file"])) == item["length"]
            assert json.loads(h.request("GET", "/manage/status")[2])["setup_required"] is False
            assert json.loads(h.request("GET", "/manage/me", headers={"Cookie": admin_cookie})[2])["admin"] is True
            # Revoke one app grant, then verify revocation survives restart.
            grant_id = base64.urlsafe_b64encode(hashlib.sha256(token.encode("ascii")).digest()).decode("ascii").rstrip("=")
            assert h.post("/account/revoke", {"csrf": csrf, "id": grant_id}, cookie)[0] == 303
            assert h.request("GET", "/storage/alice/notes/a", headers=headers)[0] == 401
            pending = h.authorize(cookie, kind="code", code_challenge=challenge, code_challenge_method="S256")["code"][0]
            manager_headers = dict(setup_headers, Cookie=admin_cookie, **{"X-CSRF-Token": admin_csrf})
            assert h.request("POST", "/manage/password?user=alice", json.dumps({"password": "abcd"}), manager_headers)[0] == 200
            assert h.post("/oauth/token", dict(exchange, code=pending))[0] == 401
            assert h.request("GET", "/account", headers={"Cookie": cookie})[0] == 303
            cookie = h.post("/login", {"username": "alice", "password": "abcd"})[1]["set-cookie"].split(";", 1)[0]
            csrf = h.csrf(cookie)
            h.stop()
            h.start()
            assert h.request("GET", "/storage/alice/notes/a", headers=headers)[0] == 401
            assert h.post("/logout", {"csrf": csrf}, cookie)[0] == 303
            assert h.request("GET", "/account", headers={"Cookie": cookie})[0] == 303
            print("PASS: real HTTP/chunking, account isolation, PKCE, Mastodon state + network, persistence, revocation")
        finally:
            h.stop()
            mock.shutdown()
            mock.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
