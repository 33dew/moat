# Configuration

Node settings live in `/var/lib/moat/config.json` (mode 0600). Read and change them with `moat config`, then restart the daemon:

```sh
moat config                                  # everything except the token
moat config api_domain                       # one value
moat config api_domain node1.example.com     # set
moat config block_private true
moat config listen --unset                   # back to the default
systemctl restart moat
```

Values are validated before they are saved: an invalid domain or port range is refused and the file stays as it was. Flags of `moat daemon` (for example `--listen`) override the file for one run.

| Key | Default | Meaning |
| --- | --- | --- |
| `listen` | `0.0.0.0:8080` | Address of the HTTP API |
| `api_domain` | — | Also serve the API at `https://<domain>` through the built-in proxy |
| `webhook_url` | — | Where to POST [events](/panel/webhooks) |
| `sftp_listen` | `0.0.0.0:2022` | SFTP server address |
| `sftp_auth_url` | — | Your panel's [SFTP login callback](/panel/sftp) |
| `port_range` | `25565-28000` | Range automatic ports are taken from |
| `block_private` | `false` | Also block servers from reaching private networks (10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10) |
| `block_smtp` | `true` | Block outbound connections to port 25 |
| `proxy_http` | `0.0.0.0:80` | Reverse proxy, HTTP |
| `proxy_https` | `0.0.0.0:443` | Reverse proxy, HTTPS |
| `acme_email` | — | Contact for Let's Encrypt expiry notices |
| `acme_directory` | Let's Encrypt production | Another ACME CA |
| `acme_ca` | — | PEM of the ACME CA's root, for private CAs |
| `s3` | — | Store [backups](/guide/backups#s3) in S3-compatible storage |

The node token is also in this file. Show it with `moat token`, replace it with `moat token --rotate` (this invalidates every server token; update your panel and restart the daemon).

## Daemon flags

```
moat daemon [--listen ADDR] [--no-api] [--webhook-url URL]
            [--sftp-listen ADDR] [--no-sftp] [--sftp-auth-url URL]
            [--proxy-http ADDR] [--proxy-https ADDR] [--no-proxy]
            [--acme-email EMAIL] [--acme-directory URL] [--acme-ca FILE]
            [--port-range A-B] [--api-domain DOMAIN]
            [--max-crashes 5] [--crash-window 600] [--once]
```

`--root` or `MOAT_ROOT` moves the data directory away from `/var/lib/moat`.

## TLS for the API

The API speaks plain HTTP, and the daemon warns when it listens on a public address. Let the built-in proxy serve it over HTTPS:

```sh
moat config api_domain node1.example.com
moat config listen 127.0.0.1:8080
systemctl restart moat
```

Point the domain's DNS at the node and keep ports 80 and 443 open. Moat gets a Let's Encrypt certificate over HTTP-01, renews it 30 days before it expires and forwards `https://node1.example.com`, WebSockets included, to the API. No server can claim that domain as a website.

A reverse proxy of your own (Caddy, nginx) or a private network (`listen` on a WireGuard or Tailscale address) work as well. Never send the node token over plain HTTP.
