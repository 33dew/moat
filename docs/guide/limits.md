# Limits

Every server has these limits. Sizes accept bytes or a unit (`"512M"`, `"10G"`); responses always use bytes.

| API field | CLI flag | Default | Enforced by | Change while running |
| --- | --- | --- | --- | --- |
| `cpu` | `--cpu` | `1` | cgroup `cpu.max` (cores, e.g. `0.5`) | yes |
| `memory` | `--memory` | `512M` | cgroup `memory.max`, swap off | yes |
| `disk` | `--disk` | `1G` | project quota or ext4 loop image | grow yes, shrink when stopped (loop) |
| `inodes` | `--inodes` | disk / 16 KiB, at least 4096 | quota | like disk |
| `pids` | `--pids` | `256` | cgroup `pids.max` | yes |
| `nofile` | `--nofile` | `8192` | ulimit | next start |
| `tmp` | `--tmp` | `64M` | tmpfs size, counts towards memory | next start |
| `log` | `--log` | `10M` | Docker `local` log driver cap | next start |
| `io_read_bps`, `io_write_bps` | `--io-read`, `--io-write` | none | cgroup `io.max` | yes |
| `io_read_iops`, `io_write_iops` | `--iops-read`, `--iops-write` | none | cgroup `io.max` | yes |
| `net_in_bps`, `net_out_bps` | `--net-in`, `--net-out` | none | `tc` on the server's veth | yes |
| `backups` | — | `3` | backup count, `0` disables backups | yes |
| `backup_space` | — | disk limit | total size of the server's backups | yes |

Change limits with `PATCH /api/servers/{id}` or `moat set`:

```sh
moat set mc1 --cpu 3 --memory 6G --disk 20G --io-write 100M --net-out 10M
```

```json
PATCH /api/servers/mc1
{ "limits": { "cpu": 3, "memory": "6G", "disk": "20G" } }
```

The response lists anything that applies only on the next start in `notes`. A value of `0` removes an optional limit (`io_*`, `net_*`).

## What a tenant sees

- Writing past the disk quota fails with `ENOSPC` or `EDQUOT`; the host never fills up.
- `/` is read-only; only the data directory (mounted at `/home/container` by default) and `/tmp` are writable.
- Going over memory kills the process inside the container (`server.oom` event); with the server's crash policy it is restarted.
- `fork()` fails with `EAGAIN` at the pids limit.
- CPU, disk IO and bandwidth are throttled, not killed.

## Fair defaults for common workloads

| Workload | cpu | memory | disk | pids | Notes |
| --- | --- | --- | --- | --- | --- |
| Discord bot (Node.js, Python) | 0.25–0.5 | 256M–512M | 1G | 128 | |
| Small website | 0.5 | 512M | 2G | 256 | add a [site](/guide/networking#websites-and-tls) |
| Minecraft (Paper, 10 players) | 2 | 4G | 10G | 512 | `-Xmx` about 75% of memory |
| Rust / Valheim / ARK | 2–4 | 8G–16G | 20G–40G | 1024 | |
