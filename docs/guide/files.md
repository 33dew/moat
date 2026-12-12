# Files and SFTP

The file API and the SFTP server see the same files the server sees at its mount path.

## How it is kept safe

Every file operation runs in a short-lived helper process that:

- is chrooted into the server's data directory, so `..` and symlinks resolve inside it,
- runs as the server's uid/gid with an empty capability set, `no_new_privs` and not dumpable,
- writes count against the server's disk quota,
- is limited to 1 GiB of address space, runs at `nice 10` and never dumps core.

A server can have at most 32 helpers at a time (file operations, downloads, uploads, backups and SFTP sessions together); above that the API answers `429`.

A symlink to `/etc/shadow` or the node's config inside a server's data points at a path inside the jail, which does not exist there.

## File API

| Endpoint | |
| --- | --- |
| `GET /files?path=/` | List a directory |
| `GET /files/stat?path=` | One entry |
| `GET /files/content?path=` | Download (streamed) |
| `PUT /files/content?path=` | Upload the request body (streamed, written atomically) |
| `POST /files/mkdir`, `/rename`, `/delete`, `/chmod` | Manage files |
| `POST /files/compress`, `/decompress` | `.zip`, `.tar`, `.tar.gz`; unsafe archive entries are skipped |

All under `/api/servers/{id}`. Server tokens need the `files.read` scope to read and `files` to write. For a download link a browser can open, mint a `files.read` token and use `?token=`.

## SFTP

```sh
sftp -P 2022 mc1@node1.example.com
```

- The user name is the server id, optionally prefixed: `alice.mc1` logs in to `mc1`.
- The password is a server token with the `files` scope (read and write) or `files.read` (read-only), or the node token.
- For permanent passwords or SSH keys managed by your panel, set `sftp_auth_url`; see [SFTP logins](/panel/sftp).
- Shell and exec requests are refused; only the `sftp` subsystem is served.
- An address that sends 10 wrong passwords is blocked for 15 minutes.

The host key is generated on first start in `/var/lib/moat/ssh_host_ed25519_key`; the daemon logs its fingerprint. Show it to your users so they can verify it.
