use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub token: String,
    #[serde(default = "default_listen")]
    pub listen: String,
    #[serde(default)]
    pub webhook_url: Option<String>,
    #[serde(default = "default_sftp_listen")]
    pub sftp_listen: String,
    #[serde(default)]
    pub sftp_auth_url: Option<String>,
}

fn default_sftp_listen() -> String {
    "0.0.0.0:2022".into()
}

fn default_listen() -> String {
    "0.0.0.0:8080".into()
}

pub fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).context("read /dev/urandom")?;
    Ok(hex::encode(buf))
}

pub fn load_or_create(root: &Path) -> Result<(Config, bool)> {
    let p = root.join("config.json");
    if let Ok(raw) = std::fs::read(&p) {
        return Ok((serde_json::from_slice(&raw).with_context(|| format!("parse {}", p.display()))?, false));
    }
    let cfg = Config { token: random_hex(32)?, listen: default_listen(), webhook_url: None, sftp_listen: default_sftp_listen(), sftp_auth_url: None };
    save(root, &cfg)?;
    Ok((cfg, true))
}

pub fn save(root: &Path, cfg: &Config) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let p = root.join("config.json");
    let tmp = p.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new().create(true).truncate(true).write(true).mode(0o600).open(&tmp)?;
    std::io::Write::write_all(&mut f, &serde_json::to_vec_pretty(cfg)?)?;
    std::fs::rename(tmp, p)?;
    Ok(())
}
