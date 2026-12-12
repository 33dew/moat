use crate::events::Bus;
use crate::spec::now;
use crate::stats::Sampler;
use crate::storage::Layout;
use bollard::Docker;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const INTERVAL: u64 = 10;
const FINE: usize = 360;
const COARSE_EVERY: u64 = 300;
const COARSE: usize = 288;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Point {
    pub t: u64,
    pub cpu: f64,
    pub memory: u64,
    pub disk: u64,
    pub pids: u64,
    pub net_rx: f64,
    pub net_tx: f64,
    pub io_read: f64,
    pub io_write: f64,
}

#[derive(Default)]
struct Series {
    sampler: Sampler,
    last: Option<(u64, u64, u64, u64, u64)>,
    fine: VecDeque<Point>,
    coarse: VecDeque<Point>,
    bucket: Vec<Point>,
    crashes: u64,
    ooms: u64,
}

pub struct Metrics {
    layout: Arc<Layout>,
    docker: Docker,
    series: Mutex<HashMap<String, Series>>,
}

fn rate(now: u64, prev: u64, dt: u64) -> f64 {
    if dt == 0 || now < prev { 0.0 } else { (now - prev) as f64 / dt as f64 }
}

fn average(points: &[Point]) -> Point {
    let n = points.len().max(1) as f64;
    let last = points.last().copied().unwrap_or_default();
    Point {
        t: last.t,
        cpu: (points.iter().map(|p| p.cpu).sum::<f64>() / n * 10.0).round() / 10.0,
        memory: (points.iter().map(|p| p.memory as f64).sum::<f64>() / n) as u64,
        disk: last.disk,
        pids: (points.iter().map(|p| p.pids as f64).sum::<f64>() / n) as u64,
        net_rx: points.iter().map(|p| p.net_rx).sum::<f64>() / n,
        net_tx: points.iter().map(|p| p.net_tx).sum::<f64>() / n,
        io_read: points.iter().map(|p| p.io_read).sum::<f64>() / n,
        io_write: points.iter().map(|p| p.io_write).sum::<f64>() / n,
    }
}

impl Metrics {
    pub fn new(layout: Arc<Layout>, docker: Docker) -> Arc<Self> {
        Arc::new(Metrics { layout, docker, series: Default::default() })
    }

    pub fn history(&self, id: &str, range: &str) -> Option<(u64, Vec<Point>)> {
        let m = self.series.lock().unwrap();
        let s = m.get(id);
        match range {
            "1h" => Some((INTERVAL, s.map(|s| s.fine.iter().copied().collect()).unwrap_or_default())),
            "24h" => Some((COARSE_EVERY, s.map(|s| s.coarse.iter().copied().collect()).unwrap_or_default())),
            _ => None,
        }
    }

    pub fn counters(&self, id: &str) -> (u64, u64) {
        self.series.lock().unwrap().get(id).map(|s| (s.crashes, s.ooms)).unwrap_or_default()
    }

    async fn tick(&self) {
        let servers = self.layout.load_all().unwrap_or_default();
        let ids: Vec<String> = servers.iter().map(|s| s.spec.id.clone()).collect();
        self.series.lock().unwrap().retain(|k, _| ids.contains(k));
        for s in servers {
            let id = s.spec.id.clone();
            let st = crate::docker::state(&self.docker, &crate::docker::container_name(&id)).await.ok().flatten().filter(|x| x.status == "running");
            let pid = st.as_ref().map(|x| x.pid).unwrap_or(0);
            let cg = st.and_then(|x| crate::docker::cgroup_of(x.pid));
            let disk = self.layout.usage(&s).map(|u| u.used).unwrap_or(0);
            let mut map = self.series.lock().unwrap();
            let e = map.entry(id).or_default();
            let st = e.sampler.sample(cg.as_deref(), pid, Default::default());
            let t = now();
            let counters = (t, st.net_rx, st.net_tx, st.io_read, st.io_write);
            let (rx, tx, rd, wr) = match e.last {
                Some((t0, a, b, c, d)) if cg.is_some() => {
                    let dt = t - t0;
                    (rate(st.net_rx, a, dt), rate(st.net_tx, b, dt), rate(st.io_read, c, dt), rate(st.io_write, d, dt))
                }
                _ => (0.0, 0.0, 0.0, 0.0),
            };
            e.last = cg.is_some().then_some(counters);
            let p = Point { t, cpu: st.cpu_percent, memory: st.memory, disk, pids: st.pids, net_rx: rx, net_tx: tx, io_read: rd, io_write: wr };
            e.fine.push_back(p);
            while e.fine.len() > FINE {
                e.fine.pop_front();
            }
            e.bucket.push(p);
            if e.bucket.first().is_some_and(|f| t - f.t >= COARSE_EVERY - INTERVAL) {
                let avg = average(&e.bucket);
                e.bucket.clear();
                e.coarse.push_back(avg);
                while e.coarse.len() > COARSE {
                    e.coarse.pop_front();
                }
            }
        }
    }

    pub fn spawn(self: Arc<Self>, bus: Bus) {
        let m = self.clone();
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_secs(INTERVAL));
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                iv.tick().await;
                m.tick().await;
            }
        });
        let mut rx = bus.subscribe();
        tokio::spawn(async move {
            while let Ok(e) = rx.recv().await {
                let mut map = self.series.lock().unwrap();
                match e.kind.as_str() {
                    "server.crashed" => map.entry(e.server).or_default().crashes += 1,
                    "server.oom" => map.entry(e.server).or_default().ooms += 1,
                    _ => {}
                }
            }
        });
    }

    pub async fn prometheus(&self, cfg: &crate::config::Config) -> String {
        fn help(out: &mut String, name: &str, kind: &str, text: &str) {
            let _ = writeln!(out, "# HELP {name} {text}\n# TYPE {name} {kind}");
        }
        let mut out = String::new();
        let servers = self.layout.load_all().unwrap_or_default();
        let mut rows: Vec<(String, Vec<(&str, f64)>)> = Vec::new();
        let mut running = 0;
        for s in &servers {
            let id = &s.spec.id;
            let st = crate::docker::state(&self.docker, &crate::docker::container_name(id)).await.ok().flatten().filter(|x| x.status == "running");
            let up = st.is_some();
            running += up as u32;
            let pid = st.as_ref().map(|x| x.pid).unwrap_or(0);
            let cg = st.and_then(|x| crate::docker::cgroup_of(x.pid)).map(std::path::PathBuf::from);
            let read = |f: &str| cg.as_ref().and_then(|c| std::fs::read_to_string(c.join(f)).ok());
            let cpu_usec = read("cpu.stat").and_then(|t| t.lines().find_map(|l| l.strip_prefix("usage_usec ")?.trim().parse::<f64>().ok())).unwrap_or(0.0);
            let memory = read("memory.current").and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0);
            let pids = read("pids.current").and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0);
            let (io_r, io_w) = cg.as_ref().map(|c| crate::stats::io_totals(c)).unwrap_or_default();
            let (rx, tx) = if up { crate::stats::net_totals(pid) } else { (0, 0) };
            let u = self.layout.usage(s).ok();
            let (crashes, ooms) = self.counters(id);
            let store = crate::backups::Store { layout: &self.layout, cfg };
            let backups = store.list(id).into_iter().filter(|b| b.status == crate::backups::Status::Ok).collect::<Vec<_>>();
            let l = &s.spec.limits;
            rows.push((
                id.clone(),
                vec![
                    ("up", up as u8 as f64),
                    ("cpu_seconds_total", cpu_usec / 1e6),
                    ("cpu_limit_cores", l.cpu),
                    ("memory_bytes", memory),
                    ("memory_limit_bytes", l.memory as f64),
                    ("disk_bytes", u.as_ref().map(|u| u.used as f64).unwrap_or(0.0)),
                    ("disk_limit_bytes", l.disk as f64),
                    ("inodes", u.as_ref().map(|u| u.inodes_used as f64).unwrap_or(0.0)),
                    ("inodes_limit", l.inodes as f64),
                    ("pids", pids),
                    ("pids_limit", l.pids as f64),
                    ("network_receive_bytes_total", rx as f64),
                    ("network_transmit_bytes_total", tx as f64),
                    ("io_read_bytes_total", io_r as f64),
                    ("io_write_bytes_total", io_w as f64),
                    ("crashes_total", crashes as f64),
                    ("oom_kills_total", ooms as f64),
                    ("backups", backups.len() as f64),
                    ("backup_bytes", backups.iter().map(|b| b.size as f64).sum()),
                    ("backup_limit_bytes", l.backup_space() as f64),
                ],
            ));
        }
        let names: [(&str, &str, &str); 20] = [
            ("up", "gauge", "1 if the server's container is running"),
            ("cpu_seconds_total", "counter", "CPU time used by the running container"),
            ("cpu_limit_cores", "gauge", "CPU limit in cores"),
            ("memory_bytes", "gauge", "Memory used, including page cache charged to the server"),
            ("memory_limit_bytes", "gauge", "Memory limit"),
            ("disk_bytes", "gauge", "Disk space used"),
            ("disk_limit_bytes", "gauge", "Disk quota"),
            ("inodes", "gauge", "Inodes used"),
            ("inodes_limit", "gauge", "Inode quota"),
            ("pids", "gauge", "Processes and threads"),
            ("pids_limit", "gauge", "Process limit"),
            ("network_receive_bytes_total", "counter", "Bytes received by the running container"),
            ("network_transmit_bytes_total", "counter", "Bytes sent by the running container"),
            ("io_read_bytes_total", "counter", "Bytes read from disk by the running container"),
            ("io_write_bytes_total", "counter", "Bytes written to disk by the running container"),
            ("crashes_total", "counter", "Unexpected exits seen by this daemon"),
            ("oom_kills_total", "counter", "Out-of-memory kills seen by this daemon"),
            ("backups", "gauge", "Completed backups"),
            ("backup_bytes", "gauge", "Size of completed backups"),
            ("backup_limit_bytes", "gauge", "Backup space limit"),
        ];
        for (i, (name, kind, text)) in names.iter().enumerate() {
            let full = format!("moat_server_{name}");
            help(&mut out, &full, kind, text);
            for (id, vals) in &rows {
                let _ = writeln!(out, "{full}{{server=\"{id}\"}} {}", vals[i].1);
            }
        }
        let mem_total = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| m.lines().find_map(|l| l.strip_prefix("MemTotal:").and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()))).unwrap_or(0) * 1024;
        let vfs = crate::sys::statvfs(&self.layout.root).ok();
        let node: [(&str, &str, f64); 7] = [
            ("servers", "Servers on this node", servers.len() as f64),
            ("running", "Running servers", running as f64),
            ("memory_total_bytes", "Host memory", mem_total as f64),
            ("memory_allocated_bytes", "Sum of server memory limits", servers.iter().map(|s| s.spec.limits.memory as f64).sum()),
            ("disk_total_bytes", "Size of the filesystem holding the data root", vfs.as_ref().map(|v| v.total as f64).unwrap_or(0.0)),
            ("disk_free_bytes", "Free space on that filesystem", vfs.as_ref().map(|v| v.free as f64).unwrap_or(0.0)),
            ("disk_allocated_bytes", "Sum of server disk quotas", servers.iter().map(|s| s.spec.limits.disk as f64).sum()),
        ];
        for (name, text, v) in node {
            let full = format!("moat_node_{name}");
            help(&mut out, &full, "gauge", text);
            let _ = writeln!(out, "{full} {v}");
        }
        help(&mut out, "moat_build_info", "gauge", "Moat version");
        let _ = writeln!(out, "moat_build_info{{version=\"{}\"}} 1", env!("CARGO_PKG_VERSION"));
        out
    }
}
