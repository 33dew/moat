# Security

## Reporting a vulnerability

Please do not open a public issue for a security problem. Use GitHub's private vulnerability reporting on this repository (Security → Report a vulnerability) and include the Moat version (`moat --version`), the host's kernel and Docker versions, and steps to reproduce. You will get an answer within a week.

## Threat model

Moat assumes that **the code running inside a server is hostile**, and that **players holding a server token are untrusted** beyond the scopes in their token. The panel that holds the node token is trusted: the node token can do everything on the node.

### What Moat defends against

| Attack from a tenant | Defence |
| --- | --- |
| Filling the host disk (data, inodes, logs, `/tmp`, the image layer) | Kernel quotas on the data volume, read-only root filesystem, tmpfs `/tmp` counted in the memory limit, capped log driver |
| Exhausting memory, CPU, processes, disk IO or bandwidth | cgroup v2 limits per container (`memory.max` without swap, `cpu.max`, `pids.max`, `io.max`), `tc` shaping |
| Escaping through the file manager or SFTP (`..`, symlinks to `/etc/shadow` or the node config) | Every file operation runs in a helper that is chrooted into the server's data and runs as the server's uid/gid with no capabilities, `no_new_privs`, not dumpable |
| Abusing the file manager to load the host (archive bombs, many parallel operations) | Writes count against the server's quota, 32 helpers per server, 1 GiB address space per helper, `nice 10` |
| Reaching other servers, the host or cloud metadata over the network | Own bridge with inter-container traffic off, iptables drops new connections to the host and 169.254.0.0/16, optional block of private ranges, outbound SMTP blocked by default |
| Guessing SFTP passwords | 15-minute block per address after 10 failed passwords, 2 s delay after each failure |
| Using a server token beyond its scope or server | Scopes are checked on every request; tokens are HMAC-signed with the node token and expire |
| Slow or flooding HTTP clients against the API and proxy | 30 s header timeout, connection caps, TLS handshake timeout |

### What Moat does not defend against

- **Kernel vulnerabilities.** Containers share the host kernel. Keep the kernel patched; for mutually hostile tenants that need stronger isolation, run Moat inside a VM per customer group or use a sandboxed runtime.
- **A leaked node token.** It grants full control of the node. Keep it on the panel's server, send it only over TLS (`api_domain`, a VPN or a private network) and rotate it with `moat token --rotate` if it leaks; that also invalidates every server token.
- **Revoking a single server token.** Server tokens are stateless; keep their TTL short (the default is 15 minutes).
- **Volumetric DDoS.** Bandwidth limits shape what a server sends and receives, but a flood towards the node has to be absorbed upstream.
- **What your images do.** Moat runs the images you choose; it does not scan them.

## Hardening checklist for a node

- Serve the API over HTTPS: `moat config api_domain node1.example.com`, `moat config listen 127.0.0.1:8080`, `systemctl restart moat`.
- Open only the ports you need in the cloud firewall: 80 and 443 for websites and the API domain, 2022 for SFTP, and the game port range.
- Use XFS with `prjquota` for the data root on busy nodes, so quotas do not need a preallocated image per server.
- Keep swap accounting enabled (`moat check` reports it) so the memory limit cannot be bypassed through swap.
- Ship the daemon log (`journalctl -u moat`) somewhere; failed SFTP logins and blocks are logged there.
