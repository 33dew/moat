# Install

## With the install script

On a fresh VPS or dedicated server with Docker installed:

```sh
curl -fsSL https://github.com/33dew/moat/releases/latest/download/install.sh | sudo sh
```

The script:

1. downloads the static binary for x86_64 or aarch64 and checks its SHA-256 against the release's `SHA256SUMS`,
2. installs missing host tools (`e2fsprogs`, `iptables`, `iproute2`) with apt, dnf, yum, apk or pacman,
3. runs `moat check` and stops if the host lacks something Moat needs,
4. installs and starts the `moat` systemd service,
5. prints the node token for your panel.

| Variable | Effect |
| --- | --- |
| `MOAT_VERSION=0.1.0` | Install a specific release instead of the latest |
| `MOAT_API_DOMAIN=node1.example.com` | Serve the API over HTTPS on that domain from the start (see [TLS for the API](/guide/configuration#tls-for-the-api)) |
| `MOAT_PREFIX=/usr/local/bin` | Where the binary goes |

```sh
curl -fsSL https://github.com/33dew/moat/releases/latest/download/install.sh | sudo MOAT_API_DOMAIN=node1.example.com sh
```

::: tip Docker first
Moat needs Docker Engine running. On most distributions: `curl -fsSL https://get.docker.com | sh`.
:::

## By hand

Download `moat-x86_64-linux` or `moat-aarch64-linux` from the [releases](https://github.com/33dew/moat/releases), then:

```sh
install -m 755 moat-x86_64-linux /usr/local/bin/moat
curl -fsSLo /etc/systemd/system/moat.service https://github.com/33dew/moat/releases/latest/download/moat.service
moat check
systemctl enable --now moat
moat token
```

## From source

You need Docker; the build runs in `rust:1-alpine` and produces a static musl binary.

```sh
git clone https://github.com/33dew/moat && cd moat
./scripts/build-linux.sh        # target/linux/moat
```

## Check the host

```sh
$ moat check
  ok  root         running as root
  ok  cgroup v2    unified hierarchy mounted
  ok  controllers  cpu memory io pids
  ok  docker       29.8.1 (systemd cgroup driver)
  ok  memory limit supported
  ok  swap limit   supported
  ok  pids limit   supported
  ok  cpu quota    supported
  ok  data root    /var/lib/moat on xfs, 412 GiB free
  ok  separation   data root is on its own filesystem
  ok  disk quota   project quotas (xfs, kernel-enforced)
  ok  io limits    throttling on /dev/nvme0n1
  ok  firewall     iptables found; servers are cut off from each other, the host and cloud metadata
  ok  bandwidth    tc found; net_in_bps/net_out_bps are enforced
```

Lines marked `fail` must be fixed before Moat can run; `warn` lines explain what is weaker than it could be.

### Which disk backend?

| | Project quotas | Loop images |
| --- | --- | --- |
| Needs | XFS (or ext4 with the `quota` feature) mounted with `prjquota` | `e2fsprogs` and loop devices |
| Disk space | Used as files are written | Reserved up front for each server |
| Resizing | Instant, online | Grows online, shrinks while stopped |
| Best for | Busy nodes | Any host, no setup |

Moat picks project quotas automatically when `/var/lib/moat` is on a filesystem that has them. To use them on a dedicated disk:

```sh
mkfs.xfs /dev/sdb
echo '/dev/sdb /var/lib/moat xfs defaults,prjquota 0 0' >> /etc/fstab
mkdir -p /var/lib/moat && mount /var/lib/moat
```

## Open the firewall

| Port | For |
| --- | --- |
| 80, 443 | Websites and the API domain (built-in proxy) |
| 2022 | SFTP |
| 25565-28000 (default range) | Game and app ports given to servers |
| 8080 | The API, only if you do not use an API domain; better restricted to your panel's IP |

Next: [Quick start](/guide/quick-start).
