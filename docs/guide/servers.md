# Servers and install scripts

A server is an id, an image, a command and [limits](/guide/limits), plus optional ports, websites, an install script and a stop method.

```json
POST /api/servers
{
  "id": "bot1",
  "image": "node:22-alpine",
  "cmd": ["node", "index.js"],
  "env": { "TOKEN": "…" },
  "user": "1000:1000",
  "mount_path": "/home/container",
  "limits": { "cpu": 0.5, "memory": "512M", "disk": "2G" },
  "install": { "image": "node:22-alpine", "script": "cd /mnt/server && npm install" },
  "stop": { "signal": "SIGTERM", "timeout": 30 },
  "start": true
}
```

- `id` is 1–64 letters, digits, `-` and `_`. It names the container, the data directory and the SFTP user.
- The data directory is mounted at `mount_path`; everything else in the container is read-only.
- The process runs as `user` (default `1000:1000`) with no capabilities.

## Install scripts

The script runs once at creation and again on `POST /api/servers/{id}/reinstall` or `moat install`:

- in a throwaway container from `install.image`,
- with the server's data mounted at `/mnt/server`,
- as the server's user, under the same CPU, memory, disk and IO limits,
- with a read-only root filesystem, so use an image that already has the tools you need (`curl`, `wget`, `jq`, `git`) and download into `/mnt/server` or `/tmp`,
- for at most `install.timeout` seconds (default 900).

Output goes to `GET /api/servers/{id}/install-log` and `/var/lib/moat/logs/<id>-install.log`. The result arrives as an `install.finished` or `install.failed` [event](/panel/webhooks). Starting a server whose install failed runs the install again first.

## Power and stopping

`POST /api/servers/{id}/power` with `start`, `stop`, `restart` or `kill`. It answers `202` right away, or waits with `?wait=true`.

Stopping writes `stop.command` to the server's stdin if set (`"stop"` for Minecraft, `"quit"` for many others), otherwise sends `stop.signal`, then kills the server after `stop.timeout` seconds.

## Crashes

When a server exits on its own, the daemon restarts it after 2, 4, 8, 16 and then 30 seconds. After 5 crashes in 10 minutes (`--max-crashes`, `--crash-window`) it gives up, marks the server `crashed` and sends `server.crashed` with `"gave_up": true`. Starting it again clears the counter.

## After a reboot

On start the daemon remounts every server volume, recreates containers whose configuration changed and starts servers that should be running. Stopping or upgrading the daemon never stops servers.

## Status values

| Status | Meaning |
| --- | --- |
| `installing` | Install script running |
| `install_failed` | Last install failed; see the install log |
| `starting` | Container restarting |
| `running` | Running |
| `offline` | Stopped |
| `crashed` | Crashed too often; auto-restart stopped |
