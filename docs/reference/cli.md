# CLI reference

Every command accepts `--root <dir>` (or `MOAT_ROOT`) to use a data directory other than `/var/lib/moat`. All commands need root.

## Host

| Command | |
| --- | --- |
| `moat check` | Report what the host supports; exits non-zero if something required is missing |
| `moat daemon [flags]` | Run the supervisor, API, SFTP and proxy; see [daemon flags](/guide/configuration#daemon-flags) |
| `moat config [KEY [VALUE]]` | Show or change node settings; `moat config KEY --unset` restores the default |
| `moat token` | Print the node token |
| `moat token --rotate` | Replace the node token |
| `moat token --server ID [--scopes a,b] [--ttl 900]` | Mint a server token |
| `moat --version` | Version |

## Servers

```
moat create ID --image IMAGE [options] [-- COMMAND ARGS...]
```

| Option | Default | |
| --- | --- | --- |
| `--cpu` | `1` | Cores |
| `--memory` | `512M` | Hard limit, no swap |
| `--disk` | `1G` | Quota |
| `--inodes` | disk / 16 KiB | |
| `--pids` | `256` | |
| `--nofile` | `8192` | |
| `--tmp` | `64M` | `/tmp` size |
| `--log` | `10M` | Container log cap |
| `--io-read`, `--io-write` | | Bytes per second |
| `--iops-read`, `--iops-write` | | |
| `--net-in`, `--net-out` | | Bytes per second |
| `-p`, `--port` | | `25565`, `25565/udp`, `8100:80/tcp`, `auto`; repeatable |
| `-e`, `--env` | | `KEY=VALUE`; repeatable |
| `--user` | `1000:1000` | uid:gid inside the container |
| `--mount-path` | `/home/container` | Where the data is mounted |
| `--backend` | `auto` | `auto`, `loop` or `project` |
| `--install-image`, `--install-script FILE` | | Install script and the image it runs in |
| `--install-entrypoint` | `sh` | |
| `--install-timeout` | `900` | Seconds |
| `--stop-command` | | Written to stdin to stop, e.g. `stop` |
| `--stop-signal` | `SIGTERM` | Used without a stop command |
| `--stop-timeout` | `30` | Seconds before kill |

| Command | |
| --- | --- |
| `moat start ID`, `moat restart ID`, `moat kill ID` | Power |
| `moat stop ID [--timeout S]` | Stop with the stop command or signal, then kill |
| `moat install ID` | Run the install script again |
| `moat set ID [--cpu …] [--memory …] [--disk …] …` | Change limits; the same flags as `create` |
| `moat rm ID` | Delete the container, data and backups |
| `moat status ID` | State, usage and limits |
| `moat list` | All servers |
| `moat path ID` | Data directory on the host |
| `moat wait ID [--timeout 60]` | Wait until the server stops; prints how it exited |

## Console

| Command | |
| --- | --- |
| `moat console ID` | Attach: output streams, typed lines go to stdin. Ctrl-C detaches |
| `moat send ID LINE…` | Write one line to stdin |
| `moat logs ID [--tail 50]` | Recent output |

## Backups

| Command | |
| --- | --- |
| `moat backup ID [--name N] [--ignore PATTERN…]` | Create a backup |
| `moat backups ID` | List backups |
| `moat restore ID BACKUP [--truncate]` | Restore into a stopped server |
