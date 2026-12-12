# Moat

**Docker containers with limits the Linux kernel actually enforces.**

Moat is a node daemon for people who build their own hosting panel: game servers, Discord bots and websites. Install it on a VPS or dedicated server, and every server you create gets hard limits that a misbehaving or malicious tenant cannot get around.

> Status: stage 0 — the isolation core and CLI. The HTTP/WebSocket API, file manager, SFTP, networking and backups come next.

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
moat create mc1 --image itzg/minecraft-server --cpu 2 --memory 4G --disk 10G \
    --pids 512 --io-write 50M -e EULA=TRUE
moat start mc1
moat status mc1
moat logs mc1
moat stop mc1
moat rm mc1
```

Data lives under `/var/lib/moat` (override with `--root` or `MOAT_ROOT`).

## Development

```sh
./scripts/build-linux.sh
./scripts/vm.sh moat check
./scripts/vm.sh sh /var/lib/moat-dev/tests/abuse.sh
```

On macOS these run inside the Docker Desktop Linux VM.

## License

[MIT](LICENSE) © Michał Romanowski
