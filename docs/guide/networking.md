# Ports, websites and TLS

## Network isolation

Servers sit on Moat's own Docker bridge (`moat0`) with traffic between containers disabled. Firewall rules installed by the daemon:

- drop new connections from servers to the host itself,
- drop traffic to cloud metadata (169.254.0.0/16),
- reject outbound SMTP (port 25) unless `block_smtp` is `false`,
- with `block_private` set, drop traffic to private ranges.

Servers can still reach the internet and anything you publish on the node's public address.

## Ports

Ask for ports when you create or update a server. Leave `host` out and Moat picks a free one from `port_range` (default `25565-28000`). `container` defaults to the host port.

```json
"ports": [
  { "protocol": "both" },
  { "host": 24454, "protocol": "udp" },
  { "host": 8100, "container": 80, "protocol": "tcp", "ip": "203.0.113.10" }
]
```

The first port is passed to the server as `SERVER_PORT`. Moat refuses a port another server has, one in use on the host, or one Moat listens on itself. Port changes apply on the next start.

From the CLI: `-p 25565`, `-p 25565/udp`, `-p 8100:80/tcp`, `-p auto`.

## Bandwidth

`limits.net_in_bps` and `limits.net_out_bps` (bytes per second) shape the server's traffic with `tc`: a token bucket for downloads and a policer for uploads. They apply live.

## Websites and TLS

The daemon is a reverse proxy on ports 80 and 443. Give a server sites and point the domains' DNS at the node:

```json
"sites": [
  { "domain": "shop.example.com", "port": 3000 },
  { "domain": "legacy.example.com", "port": 8080, "tls": "off" }
]
```

| `tls` | Behaviour |
| --- | --- |
| `auto` (default) | Let's Encrypt certificate over HTTP-01, renewed 30 days before expiry, HTTP redirected to HTTPS |
| `manual` | Waits for your certificate: `PUT /api/servers/{id}/sites/{domain}/certificate` with PEM `certificate` and `key` |
| `off` | Plain HTTP only |

The proxy:

- speaks HTTP/1.1 and HTTP/2 and passes WebSockets through,
- adds `X-Forwarded-For`, `X-Real-IP`, `X-Forwarded-Proto` and `X-Forwarded-Host`,
- reaches the container over the internal network, so websites need no published port,
- answers `502` with a short page while the server is offline.

Certificate status is in `GET /api/servers/{id}/sites`, and changes arrive as `site.certificate_issued`, `site.certificate_failed` and `site.certificate_installed` events. A failed issuance is retried after an hour.

`acme_email` sets the contact for expiry notices; `acme_directory` and `acme_ca` point Moat at another ACME CA.
