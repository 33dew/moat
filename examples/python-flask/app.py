import hashlib
import hmac
import json
import os
import re
from pathlib import Path
from urllib.parse import quote

import requests
from flask import Flask, abort, jsonify, make_response, request, send_from_directory

MOAT_URL = os.environ.get("MOAT_URL", "http://127.0.0.1:8080").rstrip("/")
MOAT_PUBLIC_URL = os.environ.get("MOAT_PUBLIC_URL", MOAT_URL).rstrip("/")
MOAT_TOKEN = os.environ["MOAT_TOKEN"]
PORT = int(os.environ.get("PORT", "3000"))

PREFIX = "demo-"
USERS = {"alice": "wonderland"}
EVENTS: list[dict] = []
PUBLIC = Path(__file__).resolve().parent.parent / "public"

APP = """
const http = require('http');
const port = Number(process.env.SERVER_PORT);
http.createServer((req, res) => res.end('hello from ' + process.env.NAME + '\\n')).listen(port, () => console.log('ready on port ' + port));
require('readline').createInterface({ input: process.stdin }).on('line', (line) => {
  if (line.trim() === 'stop') { console.log('bye'); process.exit(0); }
  console.log('you said: ' + line);
});
"""


class MoatError(Exception):
    def __init__(self, status: int, message: str):
        super().__init__(message)
        self.status = status


class Moat:
    def __init__(self, url: str, token: str):
        self.url = url
        self.http = requests.Session()
        self.http.headers["Authorization"] = f"Bearer {token}"

    def request(self, method: str, path: str, body=None):
        r = self.http.request(method, self.url + path, json=body, timeout=60)
        data = r.json() if r.content else None
        if not r.ok:
            raise MoatError(r.status_code, (data or {}).get("error", r.reason))
        return data

    def servers(self):
        return self.request("GET", "/api/servers")["servers"]

    def create(self, spec: dict):
        return self.request("POST", "/api/servers", spec)

    def power(self, server_id: str, action: str):
        return self.request("POST", f"/api/servers/{quote(server_id)}/power", {"action": action})

    def delete(self, server_id: str):
        self.request("DELETE", f"/api/servers/{quote(server_id)}")

    def issue_token(self, server_id: str, scopes: list[str], ttl: int = 900):
        return self.request("POST", f"/api/servers/{quote(server_id)}/tokens", {"scopes": scopes, "ttl": ttl})


def verify(body: bytes, signature: str | None) -> dict | None:
    if not signature or not signature.startswith("sha256="):
        return None
    expected = hmac.new(MOAT_TOKEN.encode(), body, hashlib.sha256).hexdigest()
    if not hmac.compare_digest(expected, signature[7:].lower()):
        return None
    return json.loads(body)


moat = Moat(MOAT_URL, MOAT_TOKEN)
app = Flask(__name__, static_folder=None)


def owned(server_id: str) -> bool:
    return isinstance(server_id, str) and server_id.startswith(PREFIX)


@app.errorhandler(MoatError)
def moat_error(e: MoatError):
    return jsonify(error=str(e)), e.status


@app.url_value_preprocessor
def check_owner(endpoint, values):
    if values and "server_id" in values and not owned(values["server_id"]):
        abort(make_response(jsonify(error="no such server"), 404))


@app.post("/moat/webhook")
def webhook():
    event = verify(request.get_data(), request.headers.get("X-Moat-Signature"))
    if event is None:
        abort(401)
    EVENTS.insert(0, event)
    del EVENTS[50:]
    return "", 204


@app.post("/moat/sftp")
def sftp_login():
    login = verify(request.get_data(), request.headers.get("X-Moat-Signature"))
    if login is None:
        abort(401)
    user, _, server = str(login.get("username", "")).partition(".")
    password = login.get("password")
    if not password or user not in USERS or not hmac.compare_digest(password, USERS[user]) or not owned(server):
        abort(403)
    return jsonify(server=server, scopes=["files"])


@app.get("/api/servers")
def list_servers():
    return jsonify([{"id": s["id"], "status": s["status"], "ports": s["ports"]} for s in moat.servers() if owned(s["id"])])


@app.post("/api/servers")
def create_server():
    name = str((request.get_json(silent=True) or {}).get("name", "")).lower()
    if not re.fullmatch(r"[a-z0-9-]{1,40}", name):
        return jsonify(error="use 1-40 lowercase letters, digits and dashes"), 400
    s = moat.create({
        "id": PREFIX + name,
        "image": "node:22-alpine",
        "cmd": ["node", "-e", APP],
        "env": {"NAME": name},
        "limits": {"cpu": 0.5, "memory": "128M", "disk": "256M", "backups": 2},
        "ports": [{"protocol": "tcp"}],
        "stop": {"command": "stop", "timeout": 10},
        "start": True,
    })
    return jsonify(id=s["id"], status=s["status"], ports=s["ports"]), 201


@app.post("/api/servers/<server_id>/power")
def power(server_id: str):
    action = (request.get_json(silent=True) or {}).get("action")
    if action not in ("start", "stop", "restart", "kill"):
        return jsonify(error="unknown action"), 400
    moat.power(server_id, action)
    return jsonify(accepted=True)


@app.delete("/api/servers/<server_id>")
def delete_server(server_id: str):
    moat.delete(server_id)
    return "", 204


@app.post("/api/servers/<server_id>/console")
def console(server_id: str):
    t = moat.issue_token(server_id, ["console", "command", "power", "stats"])
    ws = MOAT_PUBLIC_URL.replace("http", "ws", 1)
    return jsonify(url=f"{ws}/api/servers/{quote(server_id)}/ws?token={quote(t['token'])}", expires_at=t["expires_at"])


@app.get("/api/events")
def events():
    return jsonify(EVENTS)


@app.get("/")
@app.get("/<path:name>")
def static_files(name: str = "index.html"):
    return send_from_directory(PUBLIC, name)


if __name__ == "__main__":
    print(f"panel on http://localhost:{PORT}, node {MOAT_URL}")
    app.run(host="0.0.0.0", port=PORT)
