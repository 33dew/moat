---
layout: home

hero:
  name: Moat
  text: Limits the kernel actually enforces
  tagline: A node daemon for people who build their own hosting panel. Game servers, Discord bots and websites in Docker, with hard limits a hostile tenant cannot get around.
  image:
    src: /logo.svg
    alt: Moat
  actions:
    - theme: brand
      text: Get started
      link: /guide/introduction
    - theme: alt
      text: Build a panel
      link: /panel/overview
    - theme: alt
      text: API reference
      link: /api/
      target: _self

features:
  - title: Real disk quotas
    details: Every server gets a kernel quota, project quotas on XFS/ext4 or a preallocated ext4 image. A script that writes 2 GB stops at the limit, not at the host's last byte.
  - title: Everything else capped too
    details: Read-only root filesystem, size-limited /tmp, capped logs, memory without swap, pids, CPU, disk IO and network bandwidth, all through cgroup v2 and tc.
  - title: Made for your panel
    details: HTTP and WebSocket API, short-lived player tokens, signed webhooks, an OpenAPI spec and a dependency-free TypeScript SDK. Browsers talk to the node directly.
  - title: Files, SFTP and backups
    details: File manager API and SFTP where every operation is jailed into the server's data, plus tar.gz backups on the node or in S3 with checked restores.
  - title: Websites with TLS
    details: A built-in reverse proxy with HTTP/2, WebSockets and Let's Encrypt certificates, so a server becomes a website by adding a domain.
  - title: One static binary
    details: x86_64 and aarch64, installed with one command. Prometheus metrics, usage history and a supervisor that brings everything back after a reboot.
---

## Install

```sh
curl -fsSL https://github.com/33dew/moat/releases/latest/download/install.sh | sudo sh
```

Then create a server:

```sh
moat create bot1 --image node:22-alpine --cpu 0.5 --memory 512M --disk 2G -- node index.js
moat start bot1
```

Or from your panel:

```ts
import { Moat } from "@moat/sdk";

const moat = new Moat({ url: "https://node1.example.com", token: process.env.MOAT_TOKEN! });
await moat.create({ id: "bot1", image: "node:22-alpine", cmd: ["node", "index.js"], limits: { cpu: 0.5, memory: "512M", disk: "2G" }, start: true });
```
