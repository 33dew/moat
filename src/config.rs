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
    #[serde(default)]
    pub api_domain: Option<String>,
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

pub fn set(root: &Path, key: &str, value: Option<&str>) -> Result<Config> {
    if key == "token" {
        anyhow::bail!("use `moat token --rotate` to change the node token");
    }
    let (cfg, _) = load_or_create(root)?;
    let mut v = serde_json::to_value(&cfg)?;
    let obj = v.as_object_mut().context("config is not an object")?;
    if !obj.contains_key(key) {
        let known: Vec<&str> = obj.keys().map(String::as_str).filter(|k| *k != "token").collect();
        anyhow::bail!("unknown setting {key}; known: {}", known.join(", "));
    }
    let Some(raw) = value else {
        obj.remove(key);
        let cfg: Config = serde_json::from_value(v)?;
        save(root, &cfg)?;
        return Ok(cfg);
    };
    let mut attempts = Vec::new();
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) {
        attempts.push(parsed);
    }
    attempts.push(serde_json::Value::String(raw.to_string()));
    let mut last = None;
    for a in attempts {
        let mut candidate = v.clone();
        candidate[key] = a;
        match serde_json::from_value::<Config>(candidate) {
            Ok(cfg) => {
                save(root, &cfg)?;
                return Ok(cfg);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(anyhow::anyhow!("invalid value for {key}: {}", last.map(|e| e.to_string()).unwrap_or_default()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_parses_values_and_resets_defaults() {
        let root = std::env::temp_dir().join(format!("moat-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (fresh, created) = load_or_create(&root).unwrap();
        assert!(created);
        assert_eq!(set(&root, "listen", Some("127.0.0.1:8080")).unwrap().listen, "127.0.0.1:8080");
        assert!(set(&root, "block_private", Some("true")).unwrap().block_private);
        assert_eq!(set(&root, "port_range", Some("30000-31000")).unwrap().port_range, "30000-31000");
        assert_eq!(set(&root, "api_domain", Some("node1.example.com")).unwrap().api_domain.as_deref(), Some("node1.example.com"));
        assert!(set(&root, "block_smtp", Some("maybe")).is_err());
        assert!(set(&root, "nope", Some("1")).is_err());
        assert!(set(&root, "token", Some("x")).is_err());
        let reset = set(&root, "listen", None).unwrap();
        assert_eq!(reset.listen, "0.0.0.0:8080");
        assert_eq!(reset.token, fresh.token);
        assert!(reset.block_private);
        let _ = std::fs::remove_dir_all(&root);
    }
}
