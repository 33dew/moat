# Quick start

This page creates a Minecraft server from the command line and then does the same through the API.

## From the command line

```sh
cat > install-paper.sh <<'EOF'
cd /mnt/server
wget -qO server.jar "https://api.papermc.io/v2/projects/paper/versions/1.21.4/builds/232/downloads/paper-1.21.4-232.jar"
echo eula=true > eula.txt
EOF

moat create mc1 --image eclipse-temurin:21-jre \
    --cpu 2 --memory 4G --disk 10G --pids 512 --io-write 50M \
    -p 25565 \
    --install-image alpine:3.20 --install-script ./install-paper.sh \
    --stop-command stop --stop-timeout 30 \
    -- java -Xmx3G -jar server.jar nogui

moat start mc1
moat console mc1        # Ctrl-C detaches, the server keeps running
moat send mc1 say hello
moat status mc1
```

`moat status` shows the state, the usage and the limits:

```
id          mc1
image       eclipse-temurin:21-jre
state       running (exit 0)
cgroup      /sys/fs/cgroup/system.slice/docker-3f1c….scope
desired     Running
installed   true
crashes     0
backend     Loop
disk        412.3 MiB / 10.0 GiB
inodes      1834 / 655360
cpu         2 cores
memory      4.0 GiB (no swap)
pids        512
tmp         64.0 MiB
log         10.0 MiB
io device   7:3
data        /var/lib/moat/mounts/mc1
```

Change limits while it runs, or stop and remove it:

```sh
moat set mc1 --memory 6G --disk 20G
moat stop mc1
moat rm mc1
```

## From your panel

The same server through the API, with the node token from `moat token`:

```sh
curl -X POST https://node1.example.com/api/servers \
  -H "Authorization: Bearer $MOAT_TOKEN" -H 'content-type: application/json' \
  -d '{
    "id": "mc1",
    "image": "eclipse-temurin:21-jre",
    "cmd": ["java", "-Xmx3G", "-jar", "server.jar", "nogui"],
    "limits": { "cpu": 2, "memory": "4G", "disk": "10G", "pids": 512, "io_write_bps": "50M" },
    "ports": [{ "host": 25565 }],
    "install": { "image": "alpine:3.20", "script": "cd /mnt/server && wget -qO server.jar https://… && echo eula=true > eula.txt" },
    "stop": { "command": "stop", "timeout": 30 },
    "start": true
  }'
```

The request returns `201` at once; the install and the first start run in the background and are reported through [webhooks](/panel/webhooks) and the [WebSocket](/panel/console).

```sh
curl -X POST https://node1.example.com/api/servers/mc1/power?wait=true \
  -H "Authorization: Bearer $MOAT_TOKEN" -d '{"action": "restart"}'
```

From here:

- [Limits](/guide/limits) lists every limit and how to change it.
- [Build a panel](/panel/overview) shows how players get a console in their browser.
- The [API reference](/api/){target="_self"} documents every endpoint.
