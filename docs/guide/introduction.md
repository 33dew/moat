# Introduction

Moat is a daemon you install on every machine that runs your customers' servers. Your panel tells it what to run over an HTTP API; Moat runs each server in a Docker container whose limits are enforced by the Linux kernel, not by a number in a database.

## The problem

Most Docker-based hosting advertises "0.5 vCPU, 1 GB disk", but the disk limit is a number in a database. A daemon polls the size of each server directory now and then, and the data lives in plain bind mounts with no quota. A 40-line Node.js script that writes a 2 GB file fills the host disk before the next poll, and takes down every other server on the machine.

The same goes for container logs, `/tmp`, the writable image layer, fork bombs and swap.

## What Moat enforces

| Resource | How |
| --- | --- |
| Disk space and inodes | Kernel quota per server: project quotas on XFS/ext4 when enabled, otherwise a preallocated ext4 image per server on a loop device |
| Everything outside the data dir | Read-only root filesystem, `/tmp` as a size-capped tmpfs |
| Logs | `local` log driver with a size cap |
| Memory | Hard limit with swap disabled; the OOM killer acts inside the container's cgroup only |
| Processes | `pids` limit, `nofile` ulimit |
| CPU | CFS quota |
| Disk IO | cgroup v2 `io.max` (bytes/s and IOPS), which also throttles buffered writes |
| Network bandwidth | `tc` on the server's interface |
| Network reach | Own bridge with inter-container traffic disabled; no new connections to the host, cloud metadata or outbound SMTP |
| Privileges | All capabilities dropped, `no-new-privileges`, init process |
| File manager and SFTP | Every operation runs chrooted into the server's data, as the server's user, with no capabilities |

## Proof

The repository ships `tests/abuse.sh`, which runs hostile workloads against real limits and checks that the kernel stops them. CI runs it on every push, with loop images and with XFS project quotas:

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

## How it fits together

```
  your panel ──── node token ────► moat daemon ──► Docker ──► servers
      │                              ▲   │
      │ mints a 15-min token         │   └── webhooks ──► your panel
      ▼                              │
  player's browser ─── WebSocket ────┘   (console, stats, power, files)
```

- **The panel** holds the node token and decides who may do what. Moat has no users or billing; that is your panel's job.
- **The node** runs servers and enforces limits. One Moat daemon per machine.
- **Players' browsers** can talk to the node directly with short-lived tokens your panel mints, so console traffic never passes through your panel.

Moat is not compatible with Pterodactyl or Pelican; it has its own, smaller API. See [Build a panel](/panel/overview) for how to integrate it.

## Requirements

- Linux with cgroup v2 (`cpu`, `memory`, `io`, `pids` controllers)
- Docker Engine
- `e2fsprogs` for the loop-image backend, or XFS/ext4 mounted with `prjquota`
- Root
- `iptables`, and `tc` from iproute2 for bandwidth limits

`moat check` tells you what your host supports. Continue with [Install](/guide/install).
