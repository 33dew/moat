use anyhow::{Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub const SCOPES: [&str; 7] = ["console", "command", "power", "stats", "files", "files.read", "backups"];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub scopes: Vec<String>,
    pub iat: u64,
    pub exp: u64,
}

impl Claims {
    pub fn allows(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope || (scope == "files.read" && s == "files"))
    }
}

pub fn sign_bytes(key: &str, data: &[u8]) -> Vec<u8> {
    let mut m = HmacSha256::new_from_slice(key.as_bytes()).expect("hmac accepts any key length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

pub fn issue(key: &str, c: &Claims) -> Result<String> {
    let header = B64.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = B64.encode(serde_json::to_vec(c)?);
    let input = format!("{header}.{payload}");
    let sig = B64.encode(sign_bytes(key, input.as_bytes()));
    Ok(format!("{input}.{sig}"))
}

pub fn verify(key: &str, token: &str, now: u64) -> Result<Claims> {
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { bail!("malformed token") };
    let header: serde_json::Value = serde_json::from_slice(&B64.decode(h)?)?;
    if header.get("alg").and_then(|a| a.as_str()) != Some("HS256") {
        bail!("unsupported token algorithm");
    }
    let mut m = HmacSha256::new_from_slice(key.as_bytes()).expect("hmac accepts any key length");
    m.update(format!("{h}.{p}").as_bytes());
    m.verify_slice(&B64.decode(s)?).map_err(|_| anyhow::anyhow!("bad token signature"))?;
    let c: Claims = serde_json::from_slice(&B64.decode(p)?)?;
    if c.exp <= now {
        bail!("token expired");
    }
    Ok(c)
}

pub const MAX_FAILURES: u32 = 10;
pub const BLOCK_SECS: u64 = 900;

#[derive(Default)]
pub struct Throttle {
    seen: std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, (u32, u64)>>,
}

impl Throttle {
    pub fn blocked(&self, ip: std::net::IpAddr, now: u64) -> bool {
        self.seen.lock().unwrap().get(&ip).is_some_and(|(n, since)| *n >= MAX_FAILURES && now - since < BLOCK_SECS)
    }

    pub fn fail(&self, ip: std::net::IpAddr, now: u64) -> bool {
        let mut m = self.seen.lock().unwrap();
        if m.len() > 100_000 {
            m.retain(|_, (_, since)| now - *since < BLOCK_SECS);
        }
        let e = m.entry(ip).or_insert((0, now));
        if now - e.1 >= BLOCK_SECS {
            *e = (0, now);
        }
        e.0 += 1;
        e.0 == MAX_FAILURES
    }
}

pub fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(exp: u64) -> Claims {
        Claims { sub: "mc1".into(), scopes: vec!["console".into()], iat: 100, exp }
    }

    #[test]
    fn roundtrip() {
        let t = issue("secret", &claims(200)).unwrap();
        let c = verify("secret", &t, 150).unwrap();
        assert_eq!(c.sub, "mc1");
        assert!(c.allows("console"));
        assert!(!c.allows("power"));
    }

    #[test]
    fn rejects_wrong_key_expired_and_tampered() {
        let t = issue("secret", &claims(200)).unwrap();
        assert!(verify("other", &t, 150).is_err());
        assert!(verify("secret", &t, 200).is_err());
        let mut parts: Vec<&str> = t.split('.').collect();
        let forged = B64.encode(br#"{"sub":"mc2","scopes":["power"],"iat":100,"exp":200}"#);
        parts[1] = &forged;
        assert!(verify("secret", &parts.join("."), 150).is_err());
        let none = format!("{}.{}.", B64.encode(br#"{"alg":"none"}"#), parts[1]);
        assert!(verify("secret", &none, 150).is_err());
    }

    #[test]
    fn throttle_blocks_after_failures_and_expires() {
        let t = Throttle::default();
        let ip: std::net::IpAddr = "203.0.113.7".parse().unwrap();
        let other: std::net::IpAddr = "203.0.113.8".parse().unwrap();
        for i in 1..MAX_FAILURES {
            assert!(!t.fail(ip, 1000 + i as u64));
        }
        assert!(!t.blocked(ip, 1010));
        assert!(t.fail(ip, 1010));
        assert!(t.blocked(ip, 1011));
        assert!(!t.blocked(other, 1011));
        assert!(!t.blocked(ip, 1001 + BLOCK_SECS));
        t.fail(ip, 1000 + BLOCK_SECS);
        assert!(!t.blocked(ip, 1001 + BLOCK_SECS));
    }

    #[test]
    fn constant_time_compare() {
        assert!(constant_eq("abc", "abc"));
        assert!(!constant_eq("abc", "abd"));
        assert!(!constant_eq("abc", "abcd"));
    }
}
