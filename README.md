# Moat

**Docker containers with limits the Linux kernel actually enforces.**

Moat is a node daemon for people who build their own hosting panel: game servers, Discord bots and websites. Install it on a VPS or dedicated server, and every server you create gets hard limits that a misbehaving or malicious tenant cannot get around.

> Status: 0.1.0 — isolation core, supervisor daemon, HTTP/WebSocket API with a TypeScript SDK, file manager, SFTP, networking, a TLS reverse proxy, backups (local or S3) and metrics. See the [changelog](CHANGELOG.md) and the [security model](SECURITY.md).

**[Documentation](https://33dew.github.io/moat)** · [API reference](https://33dew.github.io/moat/api/) · [Example panels](examples) in Node.js, Python and PHP

## The problem

Most Docker-based hosting advertises "0.5 vCPU, 1 GB disk", but the disk limit is a number in a database. A daemon polls the size of each server directory now and then, and data lives in plain bind mounts with no quota. A 40-line Node.js script that writes a 2 GB file fills the host disk before the next poll — and takes down every other server on the machine.

The same goes for container logs, `/tmp`, the writable image layer, fork bombs and swap.

## What Moat enforces

| Resource | How |
| --- | --- |
| Disk space and inodes | Kernel quota per server: project quotas on XFS/ext4 when enabled, otherwise a preallocated ext4 image per server mounted through a loop device |
| Everything outside the data dir | Read-only root filesystem, `/tmp` as a size-capped tmpfs |
| Logs | `local` log driver with a size cap |
| Memory | Hard limit with swap disabled; the OOM killer acts inside the container's cgroup only |
| Processes | `pids` limit, `nofile` ulimit |
| CPU | CFS quota |
| Disk IO | cgroup v2 `io.max` (bytes/s and IOPS), which also throttles buffered writes |
| Network bandwidth | `tc` on the server's interface: a token bucket for downloads, a policer for uploads |
| Network reach | Own bridge (`moat0`) with inter-container traffic disabled; iptables drop new connections to the host, cloud metadata (169.254.0.0/16) and outbound SMTP |
| Privileges | All capabilities dropped, `no-new-privileges`, init process |
| Backups | Count and total size per server (`limits.backups`, `limits.backup_space`); archives are made and restored by the same jailed helper |
| File manager and SFTP | Every operation runs in a helper chrooted into the server's data, as the server's uid/gid, with no capabilities: symlinks and `..` cannot reach the host and uploads count against the quota |

## Proof

`tests/abuse.sh` runs hostile workloads against real limits and checks the kernel stops them:

```
PASS  disk-fill: stopped by the kernel: 'ENOSPC po 232 MB', host grew 0 MB during the run
PASS  disk-prealloc: quota space was reserved up front
PASS  tmp-fill: /tmp stopped at 32 MB
PASS  rootfs: writes outside the data dir and /tmp are refused
PASS  inodes: stopped after 2037 files (limit 2048)
PASS  log-spam: container log stays under the cap
PASS  fork-bomb: peaked at 64 pids, 230 forks refused, host responsive
PASS  memory: OOM-killed inside its own cgroup
PASS  cpu: used 0.50 cores with 4 spinning processes
PASS  io: 100 MB took 10 s (about 10 MB/s)
```

## Requirements

- Linux with cgroup v2 (`cpu`, `memory`, `io`, `pids` controllers)
- Docker Engine
- `e2fsprogs` (for the loop-image backend), or an XFS/ext4 filesystem mounted with `prjquota`
- Root
- `iptables`, and `tc` from iproute2 for bandwidth limits

Run `moat check` to see what your host supports.

## Install

```sh
curl -fsSL https://github.com/33dew/moat/releases/latest/download/install.sh | sudo sh
```

The script downloads the static binary for x86_64 or aarch64, checks its SHA-256, installs missing host tools (`e2fsprogs`, `iptables`, `iproute2`), runs `moat check`, installs the systemd unit and prints the node token. Run it again to upgrade: servers keep running while the daemon restarts. Set `MOAT_VERSION=0.1.0` to pin a version and `MOAT_API_DOMAIN=node1.example.com` to serve the API over HTTPS from the start.

To build from source you need Docker: `./scripts/build-linux.sh` produces a static binary in `target/linux/moat`.

## Usage

```sh
moat check

moat create mc1 --image eclipse-temurin:21-jre --cpu 2 --memory 4G --disk 10G --pids 512 --io-write 50M \
    -e EULA=TRUE \
    --install-image alpine:3.20 --install-script ./install-paper.sh \
    --stop-command stop --stop-timeout 30 \
    -- java -Xmx3G -jar server.jar nogui

moat start mc1
moat console mc1
moat send mc1 say hello
moat set mc1 --memory 6G --disk 20G
moat stop mc1
moat rm mc1
```

| Command | What it does |
| --- | --- |
| `create` | Provisions the quota'd volume, runs the install script, creates the container |
| `start` / `stop` / `restart` / `kill` | Lifecycle; `stop` sends the stop command (or signal) and waits, then kills |
| `install` | Re-runs the install script in a throwaway container with the same limits |
| `set` | Changes limits: CPU, memory, pids and IO live; disk grows online and shrinks while stopped |
| `console` / `send` / `logs` | Talk to the server's stdin and read its output |
| `status` / `list` / `path` | Inspect servers, usage and their data directory |
| `daemon` | Supervisor and API: restores servers after a reboot, restarts crashed ones, serves the panel API |
| `token` | Prints the node token or mints a server token |
| `config` | Shows or changes node settings (`moat config api_domain node1.example.com`, `moat config block_private true`, `moat config listen --unset`) |
| `backup` / `backups` / `restore` | Archive a server's data (`--name`, `--ignore`), list its backups, restore one into a stopped server (`--truncate` empties the data first) |

### Install scripts

The script runs with the server's data mounted at `/mnt/server`, as the server's user, under the same CPU, memory, disk and IO limits. The image's root filesystem stays read-only, so use an installer image that already has the tools you need (`curl`, `jq`, ...) and download into `/mnt/server` or `/tmp`. Output is kept in `/var/lib/moat/logs/<id>-install.log`.

### The daemon

The install script sets it up as a systemd service. By hand:

```sh
install -m 755 moat /usr/local/bin/moat
install -m 644 scripts/moat.service /etc/systemd/system/moat.service
systemctl enable --now moat
```

Settings live in `/var/lib/moat/config.json` and are changed with `moat config <key> <value>` followed by `systemctl restart moat`. Command-line flags of `moat daemon` override them for one run.

On start it remounts every server volume, recreates containers whose configuration changed and starts servers that should be running. While running it watches Docker events: a server that exits unexpectedly is restarted with exponential backoff, and after 5 crashes in 10 minutes it is marked as crashed and left stopped. Stopping the daemon never stops servers.

Data lives under `/var/lib/moat` (override with `--root` or `MOAT_ROOT`).

## API for your panel

The daemon serves an HTTP API on `0.0.0.0:8080` (`--listen` to change, `--no-api` to turn off). The full spec is in [`docs/openapi.yaml`](docs/openapi.yaml).

```sh
moat token                                        # node token for your panel
moat token --rotate                               # new node token (invalidates all server tokens)
moat token --server mc1 --scopes console,stats --ttl 600
```

The panel authenticates with the node token: `Authorization: Bearer <token>`. It is stored in `/var/lib/moat/config.json` (mode 0600) together with `listen` and `webhook_url`.

| Endpoint | |
| --- | --- |
| `GET /api/system` | CPUs, memory and disk of the node, how much is allocated |
| `GET /api/servers`, `POST /api/servers` | List, create (install and optional start run in the background) |
| `GET`, `PATCH`, `DELETE /api/servers/{id}` | Inspect, change limits or config, delete with data |
| `POST /api/servers/{id}/power` | `{"action": "start" \| "stop" \| "restart" \| "kill"}`, `?wait=true` to block |
| `POST /api/servers/{id}/command` | Write a line to stdin |
| `POST /api/servers/{id}/reinstall` | Run the install script again |
| `GET /api/servers/{id}/logs`, `/install-log`, `/stats` | Console history, install output, live usage |
| `POST /api/servers/{id}/tokens` | Mint a short-lived token for a player |
| `GET /api/servers/{id}/ws` | WebSocket: console, status, stats, events |
| `GET /api/servers/{id}/files`, `/files/stat`, `GET`/`PUT /files/content` | List, stat, download, upload (streamed) |
| `POST /api/servers/{id}/files/{mkdir,rename,delete,chmod,compress,decompress}` | Manage files; archives are `.zip`, `.tar`, `.tar.gz` |

### Player tokens

Your users' browsers can talk to the node directly, so console traffic never goes through your panel. The panel mints a token limited to one server and a set of scopes (`console`, `command`, `power`, `stats`, `files`, `files.read`) and hands it to the browser:

```ts
const { token } = await moat.issueToken("mc1", { scopes: ["console", "command", "stats"], ttl: 900 });
```

Tokens are HS256 JWTs signed with the node token, so a panel can also sign them itself: `{"sub": "mc1", "scopes": [...], "iat": ..., "exp": ...}`.

### WebSocket

`GET /api/servers/{id}/ws?token=...`. Every frame is JSON `{"event": ..., "data": ...}`.

- From the node: `console` (output, starting with the last 100 lines), `status`, `stats` every 2 s, events such as `server.crashed`, and `error`.
- From the client: `{"event": "command", "data": "say hi"}` and `{"event": "power", "data": "restart"}`, if the token allows it.

### Webhooks

Start the daemon with `--webhook-url https://panel.example/moat` and it POSTs every event (`server.created`, `server.status`, `server.crashed`, `server.oom`, `install.finished`, `install.failed`, ...) as JSON with `X-Moat-Event` and `X-Moat-Signature: sha256=<HMAC-SHA256 of the body, keyed with the node token>`. Failed deliveries are retried 3 times.

### Files and SFTP

The file API and the SFTP server (port 2022, `--sftp-listen` to change, `--no-sftp` to turn off) see the same data the server sees at its mount path.

```sh
sftp -P 2022 mc1@node1.example
```

The user name is the server id, optionally prefixed (`alice.mc1`). The password is a server token with the `files` scope (read and write) or `files.read` (read-only), or the node token. For permanent credentials or SSH keys, start the daemon with `--sftp-auth-url https://panel.example/moat/sftp`: Moat POSTs `{"username", "password" | "public_key", "ip"}` signed like a webhook, and your panel answers `200 {"server": "mc1", "scopes": ["files"]}` to let the user in.

The host key is generated on first start in `/var/lib/moat/ssh_host_ed25519_key`; the daemon logs its fingerprint.

### Ports

Ask for ports when you create or update a server. Leave `host` out and Moat picks a free one from the node range (`--port-range`, default `25565-28000`); `container` defaults to the host port, and the first one is passed to the server as `SERVER_PORT`.

```json
"ports": [{ "protocol": "both" }, { "host": 24454, "protocol": "udp" }]
```

Moat refuses a port another server has, one in use on the host, or one Moat listens on itself. Port changes apply on the next start.

### Websites and TLS

The daemon is also a reverse proxy on ports 80 and 443 (`--proxy-http`, `--proxy-https`, `--no-proxy`). Give a server sites and point the domains' DNS at the node:

```json
"sites": [{ "domain": "shop.example.com", "port": 3000 }]
```

With `"tls": "auto"` (the default) Moat gets a Let's Encrypt certificate over HTTP-01, renews it 30 days before expiry and redirects HTTP to HTTPS. `"manual"` waits for your own certificate (`PUT /api/servers/{id}/sites/{domain}/certificate`), `"off"` serves plain HTTP. The proxy speaks HTTP/1.1 and HTTP/2, passes WebSockets through, adds `X-Forwarded-For`, `X-Forwarded-Proto` and `X-Forwarded-Host`, and answers 502 while the server is offline. Websites need no published port: the proxy reaches the container over the internal network.

Use `--acme-email` for expiry notices; `--acme-directory` and `--acme-ca` point Moat at another ACME CA.

### Backups

```sh
curl -X POST "$NODE/api/servers/mc1/backups?wait=true" -H "Authorization: Bearer $TOKEN" \
    -d '{"name": "before update", "ignore": ["logs/", "*.tmp"], "rotate": true}'
```

A backup is a tar.gz of the data directory, written by a helper chrooted into it, so it works while the server runs and never follows symlinks out. Paths in `ignore` and in `/.moatignore` inside the data are skipped, using gitignore syntax (`*`, `?`, `**`, `!negation`, trailing `/` for directories, leading `/` to anchor).

Each server may keep `limits.backups` backups (default 3, `0` turns backups off) taking at most `limits.backup_space` bytes together (default: its disk limit). At the count limit a new backup fails with 409, or with `"rotate": true` replaces the oldest unlocked one. Locked backups are never rotated and need `?force=true` to delete. Moat also stops writing a backup when the node has less than 1 GiB free.

Restoring needs the server stopped, checks the archive's SHA-256 while it reads it and marks the server busy until it ends. By default files from the backup overwrite existing ones; `{"truncate": true}` empties the data directory first. Backups can be downloaded (`GET .../backups/{bid}/download`, also with a `?token=` server token with the `backups` scope) and are deleted with their server unless you pass `?keep_backups=true`.

Backups are stored in `/var/lib/moat/backups/<server>/`. To send them to S3 or any S3-compatible storage (Backblaze B2, Cloudflare R2, Wasabi, MinIO, SeaweedFS) add `s3` to `/var/lib/moat/config.json`:

```json
"s3": {
  "endpoint": "https://s3.eu-central-1.amazonaws.com",
  "bucket": "moat-backups",
  "region": "eu-central-1",
  "access_key": "...",
  "secret_key": "...",
  "prefix": "node1"
}
```

Archives stream straight into a multipart upload (16 MB parts) without touching the node's disk, under `<prefix>/<server>/<backup>.tar.gz`. The bucket is addressed path-style.

### Metrics

- `GET /api/servers/{id}/stats/history?range=1h|24h` returns CPU, memory, disk, pids, network and disk IO rates: a point every 10 s for the last hour and a 5-minute average for the last day. History is kept in memory.
- `GET /metrics` (node token) serves Prometheus metrics: `moat_server_*` gauges and counters with a `server` label (CPU, memory, disk, inodes, network, IO, crashes, OOM kills, backups) and `moat_node_*` for the host.

```yaml
scrape_configs:
  - job_name: moat
    authorization: { credentials: <node token> }
    static_configs: [{ targets: ["node1.example:8080"] }]
```

### TypeScript SDK

[`sdk/ts`](sdk/ts) has no dependencies and works in Node 22+ and browsers.

```ts
import { Moat, verifyWebhook } from "@moat/sdk";

const moat = new Moat({ url: "https://node1.example:8080", token: process.env.MOAT_TOKEN! });

await moat.create({
  id: "bot1",
  image: "node:22-alpine",
  cmd: ["node", "index.js"],
  limits: { cpu: 0.5, memory: "512M", disk: "2G" },
  start: true,
});

const con = moat.console("bot1", {
  output: (chunk) => process.stdout.write(chunk),
  stats: (s) => console.log(s.cpu_percent, s.memory),
});
con.send("help");

await moat.upload("bot1", "/config.json", JSON.stringify({ prefix: "!" }));
const files = await moat.listFiles("bot1", "/");

const backup = await moat.createBackup("bot1", { ignore: ["node_modules/"], rotate: true, wait: true });
await moat.stop("bot1");
await moat.restoreBackup("bot1", backup.id, { wait: true });
const { points } = await moat.history("bot1", "24h");

const event = await verifyWebhook(rawBody, req.headers["x-moat-signature"], process.env.MOAT_TOKEN!);
```

### TLS for the API

The API itself speaks plain HTTP, and the daemon warns when it listens on a public address. Let the built-in proxy serve it over HTTPS instead:

```sh
moat config api_domain node1.example.com
moat config listen 127.0.0.1:8080
systemctl restart moat
```

Point the domain's DNS at the node and keep ports 80 and 443 open: Moat gets a Let's Encrypt certificate, renews it and forwards `https://node1.example.com` (WebSockets included) to the API. No server can claim that domain as a site. A reverse proxy of your own (Caddy, nginx) or a private network (`--listen 10.0.0.5:8080`, WireGuard, Tailscale) work as well. Never send the node token over plain HTTP.

### Limits that protect the node

- An address that sends 10 wrong SFTP passwords is blocked for 15 minutes.
- A server can have at most 32 file operations and SFTP sessions at a time; more get `429`. Each helper is limited to 1 GiB of address space.
- The API and the proxy drop clients that do not send their request headers within 30 s and cap concurrent connections.

See [SECURITY.md](SECURITY.md) for the threat model and how to report a vulnerability.

## Development

```sh
./scripts/build-linux.sh
./scripts/vm.sh moat check
./scripts/vm.sh sh /var/lib/moat-dev/tests/abuse.sh
./scripts/vm.sh sh /var/lib/moat-dev/tests/lifecycle.sh

./scripts/vm-tools.sh
./scripts/vm-acme.sh start
./scripts/vm-daemon.sh start --webhook-url http://127.0.0.1:9099/ --sftp-listen 127.0.0.1:2022 \
    --proxy-http 127.0.0.1:18081 --proxy-https 127.0.0.1:18443 --port-range 25600-25700 \
    --acme-directory https://127.0.0.1:14000/dir --acme-ca /var/lib/moat-dev/pebble.minica.pem \
    --api-domain api.moat.test
export MOAT_TOKEN=$(./scripts/vm-daemon.sh token | tail -1)
./scripts/vm-node.sh /tests/api.mjs
./scripts/vm-node.sh /tests/files.mjs
docker run --rm --network host -v "$PWD/tests":/tests:ro -e MOAT_TOKEN -e ACME=1 -e MOAT_URL=http://127.0.0.1:18080 node:22-alpine node /tests/net.mjs
docker run --rm --network host -v "$PWD/tests":/tests:ro -e MOAT_TOKEN -e API_DOMAIN=api.moat.test -e MOAT_URL=http://127.0.0.1:18080 node:22-alpine node /tests/hardening.mjs
(cd sdk/ts && npm i && npm run build) && ./scripts/vm-node.sh /tests/sdk.mjs
./scripts/vm-node.sh /tests/backups.mjs
docker run --rm --network host -v "$PWD/tests":/tests:ro -e MOAT_TOKEN -e MOAT_URL=http://127.0.0.1:18080 alpine:3.20 sh /tests/sftp.sh
./scripts/vm-daemon.sh stop

./scripts/vm-s3.sh start
./scripts/vm-daemon.sh start
S3=1 ./scripts/vm-node.sh /tests/backups.mjs
./scripts/vm-s3.sh stop
./scripts/vm-daemon.sh stop
```

On macOS these run inside the Docker Desktop Linux VM. `vm-tools.sh` adds `tc` to the VM and `vm-acme.sh` runs Pebble, Let's Encrypt's test CA, so certificates are issued over a real HTTP-01 challenge. `vm-s3.sh` runs SeaweedFS as a local S3 endpoint and points the dev config at it. `sftp.sh` ends with a brute-force test that blocks 127.0.0.1 from SFTP for 15 minutes, so run it last or restart the daemon before running it again.

CI (`.github/workflows/ci.yml`) runs clippy, the unit tests, the SDK type check and every suite above on a GitHub runner, once with loop images and once on XFS with project quotas. Pushing a `v*` tag builds static x86_64 and aarch64 binaries and publishes them with `install.sh` and `SHA256SUMS` as a GitHub release.

## License

[MIT](LICENSE) © Michał Romanowski
