# Changelog

## 0.1.0

First release.

### Isolation

- Kernel-enforced disk and inode quotas per server: XFS/ext4 project quotas when the filesystem has them, otherwise a preallocated ext4 image per server on a loop device.
- Read-only root filesystem, size-capped `/tmp`, capped container logs, hard memory limit without swap, `pids` and `nofile` limits, CFS CPU quota, cgroup v2 disk IO limits.
- All capabilities dropped, `no-new-privileges`, an init process in every container.

### Daemon and API

- Supervisor that remounts volumes and restores servers after a reboot, restarts crashed servers with backoff and gives up after repeated crashes.
- Install scripts that run under the server's own limits.
- HTTP and WebSocket API with node tokens and short-lived server tokens (HS256 JWT with scopes), signed webhooks, an OpenAPI 3.1 spec and a dependency-free TypeScript SDK.

### Files and SFTP

- File manager API and an SFTP server. Every file operation runs in a helper chrooted into the server's data as the server's uid/gid with no capabilities.

### Network

- Own bridge with inter-container traffic disabled; firewall rules that block the host, cloud metadata, outbound SMTP and optionally private networks.
- Port allocation from a range, `tc` bandwidth limits per server.
- Built-in reverse proxy for websites with HTTP/2, WebSockets and Let's Encrypt certificates over HTTP-01.

### Backups and metrics

- tar.gz backups made by the jailed helper, with `.moatignore`, count and size limits, locking, rotation and SHA-256-checked restores, stored on the node or in S3-compatible storage.
- Usage history (1 h and 24 h) and Prometheus metrics.

### Hardening

- SFTP addresses are blocked for 15 minutes after 10 failed passwords.
- At most 32 file operations or SFTP sessions per server at a time; helpers are limited to 1 GiB of address space and never dump core.
- The API drops clients that do not send their headers within 30 s and caps concurrent connections.
- `api_domain` serves the API over HTTPS through the built-in proxy with a Let's Encrypt certificate.
- `moat config` reads and changes node settings with validation.
- systemd unit with `UMask=0077`, a high file limit, OOM protection for the daemon and cleanup of leftover helpers on stop.
- Install script for x86_64 and aarch64 with checksum verification; static musl binaries built by CI.
