# Metrics

## Live

- `GET /api/servers/{id}/stats`: current CPU, memory, disk, inodes, pids, network and disk IO with their limits. Takes about half a second to measure CPU.
- The [WebSocket](/panel/console) sends the same as a `stats` frame every 2 seconds.

## History

`GET /api/servers/{id}/stats/history?range=1h` or `range=24h` returns points for charts:

```json
{
  "range": "1h",
  "interval": 10,
  "points": [
    { "t": 1797062630, "cpu": 12.5, "memory": 412090368, "disk": 1073741824, "pids": 41,
      "net_rx": 1520.4, "net_tx": 980.1, "io_read": 0, "io_write": 40960 }
  ]
}
```

`1h` has a point every 10 seconds; `24h` a 5-minute average. Network and IO values are rates in bytes per second. History is kept in memory and starts empty after a daemon restart; store it in your panel if you need it longer.

## Prometheus

`GET /metrics` with the node token:

```yaml
scrape_configs:
  - job_name: moat
    scheme: https
    authorization: { credentials: <node token> }
    static_configs: [{ targets: ["node1.example.com"] }]
```

| Metric | Labels | |
| --- | --- | --- |
| `moat_server_up` | `server` | 1 while the container runs |
| `moat_server_cpu_seconds_total`, `moat_server_cpu_limit_cores` | `server` | |
| `moat_server_memory_bytes`, `moat_server_memory_limit_bytes` | `server` | |
| `moat_server_disk_bytes`, `moat_server_disk_limit_bytes`, `moat_server_inodes`, `moat_server_inodes_limit` | `server` | |
| `moat_server_pids`, `moat_server_pids_limit` | `server` | |
| `moat_server_network_receive_bytes_total`, `moat_server_network_transmit_bytes_total` | `server` | |
| `moat_server_io_read_bytes_total`, `moat_server_io_write_bytes_total` | `server` | |
| `moat_server_crashes_total`, `moat_server_oom_kills_total` | `server` | since the daemon started |
| `moat_server_backups`, `moat_server_backup_bytes`, `moat_server_backup_limit_bytes` | `server` | |
| `moat_node_servers`, `moat_node_running`, `moat_node_memory_total_bytes`, `moat_node_memory_allocated_bytes`, `moat_node_disk_total_bytes`, `moat_node_disk_free_bytes`, `moat_node_disk_allocated_bytes` | | |
| `moat_build_info` | `version` | |
