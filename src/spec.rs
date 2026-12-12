use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub cpu: f64,
    pub memory: u64,
    pub disk: u64,
    pub inodes: u64,
    pub pids: i64,
    pub nofile: u64,
    pub tmp: u64,
    pub log: u64,
    pub io_read_bps: Option<u64>,
    pub io_write_bps: Option<u64>,
    pub io_read_iops: Option<u64>,
    pub io_write_iops: Option<u64>,
    #[serde(default)]
    pub net_in_bps: Option<u64>,
    #[serde(default)]
    pub net_out_bps: Option<u64>,
    #[serde(default = "default_backups")]
    pub backups: u32,
    #[serde(default)]
    pub backup_space: Option<u64>,
}

fn default_backups() -> u32 {
    3
}

impl Limits {
    pub fn backup_space(&self) -> u64 {
        self.backup_space.unwrap_or(self.disk)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Install {
    pub image: String,
    pub entrypoint: String,
    pub script: String,
    pub timeout: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stop {
    pub signal: String,
    pub command: Option<String>,
    pub timeout: u64,
}

impl Default for Stop {
    fn default() -> Self {
        Self { signal: "SIGTERM".into(), command: None, timeout: 30 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Tcp,
    Udp,
    Both,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    pub host: u16,
    pub container: u16,
    pub protocol: Protocol,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    Auto,
    Manual,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub domain: String,
    pub port: u16,
    pub tls: Tls,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Spec {
    pub id: String,
    pub image: String,
    pub cmd: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub user: String,
    pub mount_path: String,
    pub limits: Limits,
    #[serde(default)]
    pub install: Option<Install>,
    #[serde(default)]
    pub stop: Stop,
    #[serde(default)]
    pub ports: Vec<Port>,
    #[serde(default)]
    pub sites: Vec<Site>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Project,
    Loop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Desired {
    Running,
    #[default]
    Stopped,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Server {
    pub spec: Spec,
    pub backend: Backend,
    pub projid: Option<u32>,
    pub data_dir: String,
    pub io_device: Option<String>,
    pub container_id: Option<String>,
    #[serde(default)]
    pub desired: Desired,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub crashed: bool,
    #[serde(default)]
    pub crashes: Vec<u64>,
    #[serde(default)]
    pub install_error: Option<String>,
}

impl Spec {
    pub fn uid_gid(&self) -> anyhow::Result<(u32, u32)> {
        let (u, g) = self.user.split_once(':').unwrap_or((&self.user, &self.user));
        Ok((u.parse().map_err(|_| anyhow::anyhow!("user must be numeric uid:gid"))?, g.parse().map_err(|_| anyhow::anyhow!("user must be numeric uid:gid"))?))
    }
}

impl Server {
    pub fn config_hash(&self) -> String {
        let s = &self.spec;
        let l = &s.limits;
        let key = serde_json::json!({
            "image": s.image, "cmd": s.cmd, "env": s.env, "user": s.user, "mount": s.mount_path,
            "cpu": l.cpu, "memory": l.memory, "pids": l.pids, "nofile": l.nofile, "tmp": l.tmp, "log": l.log,
            "io": [l.io_read_bps, l.io_write_bps, l.io_read_iops, l.io_write_iops],
            "data": self.data_dir, "dev": self.io_device,
            "ports": s.ports, "net": crate::net::NETWORK,
        });
        format!("{:016x}", fnv1a(key.to_string().as_bytes()))
    }
}

pub fn valid_domain(d: &str) -> bool {
    d.len() <= 253
        && d.contains('.')
        && d.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
}

pub fn fnv1a(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x0100_0000_01b3))
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !id.starts_with('-')
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(valid_id("srv-1"));
        assert!(!valid_id("../etc"));
        assert!(!valid_id(""));
        assert!(!valid_id("-x"));
    }

    #[test]
    fn hash_is_stable() {
        assert_eq!(fnv1a(b"moat"), fnv1a(b"moat"));
        assert_ne!(fnv1a(b"moat"), fnv1a(b"moat2"));
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn old_state_files_still_load() {
        let raw = r#"{"spec":{"id":"a","image":"alpine","cmd":[],"env":{},"user":"1000:1000","mount_path":"/home/container","limits":{"cpu":1.0,"memory":1,"disk":1,"inodes":1,"pids":1,"nofile":1,"tmp":1,"log":1,"io_read_bps":null,"io_write_bps":null,"io_read_iops":null,"io_write_iops":null}},"backend":"loop","projid":null,"data_dir":"/x","io_device":null,"container_id":null}"#;
        let s: Server = serde_json::from_str(raw).unwrap();
        assert_eq!(s.desired, Desired::Stopped);
        assert_eq!(s.spec.stop.signal, "SIGTERM");
    }
}
