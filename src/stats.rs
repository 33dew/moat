use serde::Serialize;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Stats {
    pub cpu_percent: f64,
    pub cpu_limit_percent: f64,
    pub memory: u64,
    pub memory_limit: u64,
    pub disk: u64,
    pub disk_limit: u64,
    pub inodes: u64,
    pub inodes_limit: u64,
    pub pids: u64,
    pub pids_limit: i64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub io_read: u64,
    pub io_write: u64,
}

#[derive(Default)]
pub struct Sampler {
    last: Option<(Instant, u64)>,
}

fn read_u64(p: &Path) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

fn keyed(p: &Path, key: &str) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.lines().find_map(|l| l.strip_prefix(key)?.trim().parse().ok())
}

pub fn io_totals(cg: &Path) -> (u64, u64) {
    let raw = std::fs::read_to_string(cg.join("io.stat")).unwrap_or_default();
    raw.lines().flat_map(|l| l.split_whitespace().skip(1)).fold((0, 0), |(r, w), kv| match kv.split_once('=') {
        Some(("rbytes", v)) => (r + v.parse::<u64>().unwrap_or(0), w),
        Some(("wbytes", v)) => (r, w + v.parse::<u64>().unwrap_or(0)),
        _ => (r, w),
    })
}

pub fn net_totals(pid: i64) -> (u64, u64) {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/net/dev")).unwrap_or_default();
    raw.lines().skip(2).filter_map(|l| l.split_once(':')).filter(|(iface, _)| iface.trim() != "lo").fold((0, 0), |(rx, tx), (_, rest)| {
        let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        (rx + f.first().copied().unwrap_or(0), tx + f.get(8).copied().unwrap_or(0))
    })
}

impl Sampler {
    pub fn sample(&mut self, cgroup: Option<&str>, pid: i64, base: Stats) -> Stats {
        let mut s = base;
        let Some(cg) = cgroup.map(Path::new) else {
            self.last = None;
            return s;
        };
        let usage = keyed(&cg.join("cpu.stat"), "usage_usec").unwrap_or(0);
        let now = Instant::now();
        if let Some((t, u)) = self.last {
            let dt = now.duration_since(t).as_micros() as f64;
            if dt > 0.0 && usage >= u {
                s.cpu_percent = ((usage - u) as f64 / dt * 1000.0).round() / 10.0;
            }
        }
        self.last = Some((now, usage));
        s.memory = read_u64(&cg.join("memory.current")).unwrap_or(0);
        s.pids = read_u64(&cg.join("pids.current")).unwrap_or(0);
        (s.io_read, s.io_write) = io_totals(cg);
        (s.net_rx, s.net_tx) = net_totals(pid);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_io_stat() {
        let dir = std::env::temp_dir().join(format!("moat-io-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("io.stat"), "254:0 rbytes=100 wbytes=200 rios=1 wios=2 dbytes=0 dios=0\n7:1 rbytes=5 wbytes=7 rios=1 wios=1\n").unwrap();
        assert_eq!(io_totals(&dir), (105, 207));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
