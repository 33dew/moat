use crate::storage::{Layout, which};
use crate::sys;
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

pub struct Check {
    pub level: Level,
    pub name: &'static str,
    pub detail: String,
}

fn c(level: Level, name: &'static str, detail: impl Into<String>) -> Check {
    Check { level, name, detail: detail.into() }
}

pub async fn run(layout: &Layout) -> Result<Vec<Check>> {
    let mut out = Vec::new();
    out.push(if sys::is_root() { c(Level::Ok, "root", "running as root") } else { c(Level::Fail, "root", "moat must run as root") });

    match sys::statfs_type(Path::new("/sys/fs/cgroup")) {
        Ok(sys::CGROUP2_MAGIC) => out.push(c(Level::Ok, "cgroup v2", "unified hierarchy mounted")),
        _ => out.push(c(Level::Fail, "cgroup v2", "cgroup v2 is required; boot with systemd.unified_cgroup_hierarchy=1")),
    }
    let ctrl = std::fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").unwrap_or_default();
    let missing: Vec<&str> = ["cpu", "memory", "io", "pids"].into_iter().filter(|k| !ctrl.split_whitespace().any(|x| x == *k)).collect();
    out.push(if missing.is_empty() { c(Level::Ok, "controllers", "cpu memory io pids") } else { c(Level::Fail, "controllers", format!("missing: {}", missing.join(" "))) });

    match crate::docker::connect() {
        Ok(d) => match d.info().await {
            Ok(i) => {
                out.push(c(Level::Ok, "docker", format!("{} ({} cgroup driver)", i.server_version.unwrap_or_default(), i.cgroup_driver.map(|x| x.to_string()).unwrap_or_default())));
                for (ok, name, msg) in [
                    (i.memory_limit.unwrap_or(false), "memory limit", "kernel does not support memory limits"),
                    (i.swap_limit.unwrap_or(false), "swap limit", "swap accounting disabled: containers can use host swap beyond their memory limit"),
                    (i.pids_limit.unwrap_or(false), "pids limit", "pids limit unsupported: fork bombs can exhaust the host"),
                    (i.cpu_cfs_quota.unwrap_or(false), "cpu quota", "CFS quota unsupported: cpu limits will not apply"),
                ] {
                    out.push(if ok { c(Level::Ok, name, "supported") } else { c(Level::Fail, name, msg) });
                }
            }
            Err(e) => out.push(c(Level::Fail, "docker", format!("daemon unreachable: {e}"))),
        },
        Err(e) => out.push(c(Level::Fail, "docker", e.to_string())),
    }

    if let Err(e) = layout.ensure() {
        out.push(c(Level::Fail, "data root", e.to_string()));
        return Ok(out);
    }
    let vols = layout.root.join("volumes");
    let fs = sys::statfs_type(&vols).map(sys::fs_name).unwrap_or("unknown");
    match sys::statvfs(&vols) {
        Ok(v) => out.push(c(Level::Ok, "data root", format!("{} on {fs}, {} free", layout.root.display(), crate::size::human(v.free)))),
        Err(e) => out.push(c(Level::Fail, "data root", e.to_string())),
    }
    let root_dev = std::fs::metadata("/").ok().map(|m| std::os::unix::fs::MetadataExt::dev(&m));
    let data_dev = std::fs::metadata(&vols).ok().map(|m| std::os::unix::fs::MetadataExt::dev(&m));
    if root_dev.is_some() && root_dev == data_dev {
        out.push(c(Level::Warn, "separation", "data root shares the filesystem with /; a separate partition protects the OS even if a quota is misconfigured"));
    } else {
        out.push(c(Level::Ok, "separation", "data root is on its own filesystem"));
    }

    match layout.detect_backend() {
        Some(crate::spec::Backend::Project) => out.push(c(Level::Ok, "disk quota", format!("project quotas ({fs}, kernel-enforced)"))),
        Some(crate::spec::Backend::Loop) => out.push(c(Level::Ok, "disk quota", "per-server ext4 loop images (kernel-enforced); project quotas are not enabled on this filesystem")),
        None => out.push(c(Level::Fail, "disk quota", if which("mkfs.ext4") { "no project quota and no loop devices available".to_string() } else { "no project quota and mkfs.ext4 missing (install e2fsprogs)".to_string() })),
    }

    match sys::block_device_for(&vols) {
        Some(d) => out.push(c(Level::Ok, "io limits", format!("throttling on {d}"))),
        None => out.push(c(Level::Warn, "io limits", "cannot resolve a block device for the data root; project-quota servers will run without io limits")),
    }
    out.push(if which("iptables") {
        c(Level::Ok, "firewall", "iptables found; servers are cut off from each other, the host and cloud metadata")
    } else {
        c(Level::Fail, "firewall", "iptables missing; containers could reach services on the host")
    });
    out.push(if which("tc") { c(Level::Ok, "bandwidth", "tc found; net_in_bps/net_out_bps are enforced") } else { c(Level::Warn, "bandwidth", "tc missing (install iproute2); bandwidth limits cannot be applied") });
    Ok(out)
}
