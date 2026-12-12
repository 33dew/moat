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
    #[serde(default = "default_port_range")]
    pub port_range: String,
    #[serde(default)]
    pub block_private: bool,
    #[serde(default = "yes")]
    pub block_smtp: bool,
    #[serde(default = "default_proxy_http")]
    pub proxy_http: String,
    #[serde(default = "default_proxy_https")]
    pub proxy_https: String,
    #[serde(default)]
    pub acme_email: Option<String>,
    #[serde(default = "default_acme_directory")]
    pub acme_directory: String,
    #[serde(default)]
    pub acme_ca: Option<String>,
    #[serde(default)]
    pub s3: Option<S3Config>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    #[serde(default = "default_region")]
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    #[serde(default)]
    pub prefix: String,
}

fn default_region() -> String {
    "us-east-1".into()
}

fn default_port_range() -> String {
    "25565-28000".into()
}

fn yes() -> bool {
    true
}

fn default_proxy_http() -> String {
    "0.0.0.0:80".into()
}

fn default_proxy_https() -> String {
    "0.0.0.0:443".into()
}

fn default_acme_directory() -> String {
    "https://acme-v02.api.letsencrypt.org/directory".into()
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
    let cfg: Config = serde_json::from_value(serde_json::json!({ "token": random_hex(32)? }))?;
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
