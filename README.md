# Moat

**Docker containers with limits the Linux kernel actually enforces.**

Moat is a node daemon for people who build their own hosting panel: game servers, Discord bots and websites. Install it on a VPS or dedicated server, and every server you create gets hard limits that a misbehaving or malicious tenant cannot get around.

> Status: stage 1 — isolation core, server lifecycle and supervisor daemon. The HTTP/WebSocket API, file manager, SFTP, networking and backups come next.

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
| Privileges | All capabilities dropped, `no-new-privileges`, init process |

## Proof

`tests/abuse.sh` runs hostile workloads against real limits and checks the kernel stops them:

```
PASS  disk-fill: stopped by the kernel: 'ENOSPC po 232 MB', host grew 0 MB during the run
PASS  disk-prealloc: quota space was reserved up front
PASS  tmp-fill: /tmp stopped at 32 MB
PASS  rootfs: writes outside the data dir and /tmp are refused
PASS  inodes: stopped after 2037 files (filesystem limit 2048)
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

Run `moat check` to see what your host supports.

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
| `daemon` | Supervisor: restores servers after a reboot and restarts crashed ones |

### Install scripts

The script runs with the server's data mounted at `/mnt/server`, as the server's user, under the same CPU, memory, disk and IO limits. The image's root filesystem stays read-only, so use an installer image that already has the tools you need (`curl`, `jq`, ...) and download into `/mnt/server` or `/tmp`. Output is kept in `/var/lib/moat/logs/<id>-install.log`.

### The daemon

```sh
install -m 755 moat /usr/local/bin/moat
install -m 644 scripts/moat.service /etc/systemd/system/moat.service
systemctl enable --now moat
```

On start it remounts every server volume, recreates containers whose configuration changed and starts servers that should be running. While running it watches Docker events: a server that exits unexpectedly is restarted with exponential backoff, and after 5 crashes in 10 minutes it is marked as crashed and left stopped. Stopping the daemon never stops servers.

Data lives under `/var/lib/moat` (override with `--root` or `MOAT_ROOT`).

## Development

```sh
./scripts/build-linux.sh
./scripts/vm.sh moat check
./scripts/vm.sh sh /var/lib/moat-dev/tests/abuse.sh
./scripts/vm.sh sh /var/lib/moat-dev/tests/lifecycle.sh
```

On macOS these run inside the Docker Desktop Linux VM.

## License

[MIT](LICENSE) © Michał Romanowski
