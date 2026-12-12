# Security

Moat assumes that **the code running inside a server is hostile** and that **players holding a server token are untrusted** beyond the scopes in their token. The panel that holds the node token is trusted: the node token can do everything on the node.

## What Moat defends against

| Attack from a tenant | Defence |
| --- | --- |
| Filling the host disk (data, inodes, logs, `/tmp`, the image layer) | Kernel quotas, read-only root filesystem, tmpfs `/tmp` counted in memory, capped log driver |
| Exhausting memory, CPU, processes, disk IO or bandwidth | cgroup v2 limits per container, swap off, `tc` shaping |
| Escaping through the file manager or SFTP | Jailed helper: chroot into the data, server's uid/gid, no capabilities, `no_new_privs` |
| Loading the host through the file manager | Writes count against the quota, 32 helpers per server, 1 GiB address space per helper, `nice 10` |
| Reaching other servers, the host or cloud metadata | Own bridge with inter-container traffic off, firewall rules, optional private-range block, SMTP blocked |
| Guessing SFTP passwords | 15-minute block per address after 10 failed passwords, 2 s delay after each failure |
| Using a token beyond its server or scopes | Scopes checked on every request; tokens are HMAC-signed and expire |
| Slow or flooding HTTP clients | 30 s header timeout, connection caps, TLS handshake timeout |

## What Moat does not defend against

- **Kernel vulnerabilities.** Containers share the host kernel. Keep it patched. For mutually hostile customers that need stronger isolation, run a node per customer group in its own VM.
- **A leaked node token.** It grants full control of the node. Keep it on your panel's server, send it only over TLS and rotate it with `moat token --rotate` if it leaks; that also invalidates every server token.
- **Revoking one server token.** Server tokens are stateless; keep their TTL short (default 15 minutes).
- **Volumetric DDoS** towards the node. Absorb it upstream.
- **What your images do.** Moat runs the images you choose; it does not scan them.

## Checklist for a node

- Serve the API over HTTPS ([`api_domain`](/guide/configuration#tls-for-the-api)) and set `listen` to `127.0.0.1:8080`.
- In the cloud firewall open only 80, 443, 2022 and your game port range.
- Prefer XFS with `prjquota` for the data root on busy nodes.
- Keep swap accounting enabled (`moat check` reports it), so the memory limit cannot be bypassed through swap.
- Ship `journalctl -u moat` somewhere; failed SFTP logins and address blocks are logged.
- Run `moat check` after kernel or Docker upgrades.

## Reporting a vulnerability

Use [private vulnerability reporting](https://github.com/33dew/moat/security/advisories/new) on GitHub, not a public issue. Include `moat --version`, the kernel and Docker versions and steps to reproduce.
