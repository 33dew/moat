use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Project,
    Loop,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Server {
    pub spec: Spec,
    pub backend: Backend,
    pub projid: Option<u32>,
    pub data_dir: String,
    pub io_device: Option<String>,
    pub container_id: Option<String>,
}

impl Spec {
    pub fn uid_gid(&self) -> anyhow::Result<(u32, u32)> {
        let (u, g) = self.user.split_once(':').unwrap_or((&self.user, &self.user));
        Ok((u.parse().map_err(|_| anyhow::anyhow!("user must be numeric uid:gid"))?, g.parse().map_err(|_| anyhow::anyhow!("user must be numeric uid:gid"))?))
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !id.starts_with('-')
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
}
