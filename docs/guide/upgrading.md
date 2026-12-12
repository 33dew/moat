# Upgrading

Run the install script again:

```sh
curl -fsSL https://github.com/33dew/moat/releases/latest/download/install.sh | sudo sh
```

It replaces the binary, runs `moat check` and restarts the daemon. Servers keep running while the daemon restarts; on start it adopts them again, so players do not notice the upgrade. Pin a version with `MOAT_VERSION=0.1.0`.

Your data, configuration, certificates and backups in `/var/lib/moat` are kept. Read the [changelog](https://github.com/33dew/moat/blob/main/CHANGELOG.md) before upgrading across minor versions.

## Moving a node's data

1. Stop the panel from scheduling new work on the node.
2. `systemctl stop moat`, then stop the containers with `docker stop $(docker ps -q --filter name=^moat-)`. Stopping them through Docker rather than `moat stop` keeps each server's desired state, so the new node starts the ones that were running.
3. Copy `/var/lib/moat` with `rsync -aHAX --sparse` (loop images are sparse files).
4. Start `moat` on the new machine; it remounts volumes and starts servers that should be running.

## Uninstall

```sh
for id in $(moat list | awk '{print $1}'); do moat rm "$id"; done
systemctl disable --now moat
rm /etc/systemd/system/moat.service /usr/local/bin/moat
rm -rf /var/lib/moat
```

`moat rm` deletes the server's container, data and backups. Firewall chains (`MOAT-INPUT`, `MOAT-FORWARD`) and the `moat` Docker network go away with a reboot or with `docker network rm moat`.
