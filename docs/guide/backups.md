# Backups

```sh
curl -X POST "https://node1.example.com/api/servers/mc1/backups?wait=true" \
  -H "Authorization: Bearer $MOAT_TOKEN" -H 'content-type: application/json' \
  -d '{"name": "before update", "ignore": ["logs/", "*.tmp"], "rotate": true}'
```

A backup is a tar.gz of the data directory written by the [jailed helper](/guide/files#how-it-is-kept-safe), so it works while the server runs and never follows symlinks out.

## Ignoring files

Paths in the request's `ignore` and in `/.moatignore` inside the server's data are skipped. The syntax is gitignore's:

```
logs/
*.tmp
/cache
**/node_modules/
!logs/keep.log
```

## Limits

- `limits.backups`: how many backups a server may keep (default 3, `0` turns backups off).
- `limits.backup_space`: their total size (default: the server's disk limit).

At the count limit a new backup fails with `409`, or, with `"rotate": true`, replaces the oldest unlocked one. Locked backups (`"locked": true` or `PATCH .../backups/{bid}`) are never rotated and need `?force=true` to delete. Moat also stops writing a backup when the node has less than 1 GiB free.

## Restoring

```sh
curl -X POST "https://node1.example.com/api/servers/mc1/backups/$BID/restore?wait=true" \
  -H "Authorization: Bearer $MOAT_TOKEN" -d '{"truncate": true}'
```

- The server must be stopped; it is marked busy until the restore ends.
- The archive's SHA-256 is checked while it is read; a corrupted backup fails with `checksum mismatch`.
- By default files from the backup overwrite existing ones and other files stay. `"truncate": true` empties the data directory first.

Backups can be downloaded with `GET .../backups/{bid}/download` (also with a `?token=` server token that has the `backups` scope) and are deleted with their server unless you pass `?keep_backups=true` to the delete.

Events: `backup.started`, `backup.completed`, `backup.failed`, `backup.deleted`, `restore.started`, `restore.completed`, `restore.failed`.

## CLI

```sh
moat backup mc1 --name nightly --ignore logs/
moat backups mc1
moat restore mc1 6b1cfcb9ff76a281 --truncate
```

## S3

Backups are stored in `/var/lib/moat/backups/<server>/` unless `s3` is set. It works with AWS S3, Backblaze B2, Cloudflare R2, Wasabi, MinIO and SeaweedFS:

```json
"s3": {
  "endpoint": "https://s3.eu-central-1.amazonaws.com",
  "bucket": "moat-backups",
  "region": "eu-central-1",
  "access_key": "…",
  "secret_key": "…",
  "prefix": "node1"
}
```

```sh
moat config s3 '{"endpoint": "https://…", "bucket": "moat-backups", "region": "auto", "access_key": "…", "secret_key": "…", "prefix": "node1"}'
systemctl restart moat
```

Archives stream into a multipart upload (16 MB parts) without touching the node's disk, under `<prefix>/<server>/<backup>.tar.gz`. The bucket is addressed path-style. Use one prefix per node.
