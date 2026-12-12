use crate::config::S3Config;
use anyhow::{Context, Result, bail};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PART_SIZE: usize = 16 << 20;

pub struct S3 {
    cfg: S3Config,
    http: reqwest::Client,
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn encode(s: &str, slash: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b'/' if !slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub fn amz_date(unix: u64) -> (String, String) {
    let (y, m, d) = civil((unix / 86_400) as i64);
    let s = unix % 86_400;
    let date = format!("{y:04}{m:02}{d:02}");
    (format!("{date}T{:02}{:02}{:02}Z", s / 3600, (s / 60) % 60, s % 60), date)
}

impl S3 {
    pub fn new(cfg: S3Config) -> Result<Self> {
        Ok(S3 { cfg, http: reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).build()? })
    }

    pub fn key(&self, server: &str, backup: &str) -> String {
        let p = self.cfg.prefix.trim_matches('/');
        if p.is_empty() { format!("{server}/{backup}.tar.gz") } else { format!("{p}/{server}/{backup}.tar.gz") }
    }

    fn request(&self, method: reqwest::Method, key: &str, query: &[(&str, String)]) -> Result<reqwest::RequestBuilder> {
        let endpoint = self.cfg.endpoint.trim_end_matches('/');
        let url = reqwest::Url::parse(endpoint).context("parse s3 endpoint")?;
        let host = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_string(),
        };
        let path = format!("/{}/{}", encode(&self.cfg.bucket, true), encode(key, false));
        let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (encode(k, true), encode(v, true))).collect();
        q.sort();
        let qs = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let (stamp, date) = amz_date(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs());
        let payload = "UNSIGNED-PAYLOAD";
        let canonical = format!("{}\n{path}\n{qs}\nhost:{host}\nx-amz-content-sha256:{payload}\nx-amz-date:{stamp}\n\nhost;x-amz-content-sha256;x-amz-date\n{payload}", method.as_str());
        let scope = format!("{date}/{}/s3/aws4_request", self.cfg.region);
        let to_sign = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", hex::encode(Sha256::digest(canonical.as_bytes())));
        let k = hmac(&hmac(&hmac(&hmac(format!("AWS4{}", self.cfg.secret_key).as_bytes(), date.as_bytes()), self.cfg.region.as_bytes()), b"s3"), b"aws4_request");
        let sig = hex::encode(hmac(&k, to_sign.as_bytes()));
        let auth = format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={sig}", self.cfg.access_key);
        let full = if qs.is_empty() { format!("{endpoint}{path}") } else { format!("{endpoint}{path}?{qs}") };
        Ok(self.http.request(method, full).header("x-amz-date", stamp).header("x-amz-content-sha256", payload).header("authorization", auth))
    }

    async fn check(r: reqwest::Response, what: &str) -> Result<reqwest::Response> {
        if !r.status().is_success() {
            let status = r.status();
            let body = r.text().await.unwrap_or_default();
            let code = tag(&body, "Code").unwrap_or_default();
            let msg = tag(&body, "Message").unwrap_or(body);
            bail!("s3 {what}: {status} {code} {}", msg.chars().take(200).collect::<String>());
        }
        Ok(r)
    }

    pub async fn start(&self, key: &str) -> Result<String> {
        let r = self.request(reqwest::Method::POST, key, &[("uploads", String::new())])?.header("content-type", "application/gzip").send().await?;
        let body = Self::check(r, "create upload").await?.text().await?;
        tag(&body, "UploadId").context("no UploadId in s3 response")
    }

    pub async fn part(&self, key: &str, upload: &str, n: u32, data: Vec<u8>) -> Result<String> {
        let len = data.len();
        let r = self.request(reqwest::Method::PUT, key, &[("partNumber", n.to_string()), ("uploadId", upload.to_string())])?.header("content-length", len).body(data).send().await?;
        let r = Self::check(r, "upload part").await?;
        Ok(r.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string())
    }

    pub async fn finish(&self, key: &str, upload: &str, etags: &[String]) -> Result<()> {
        let parts: String = etags.iter().enumerate().map(|(i, e)| format!("<Part><PartNumber>{}</PartNumber><ETag>{e}</ETag></Part>", i + 1)).collect();
        let body = format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>");
        let r = self.request(reqwest::Method::POST, key, &[("uploadId", upload.to_string())])?.body(body).send().await?;
        let r = Self::check(r, "complete upload").await?;
        let text = r.text().await.unwrap_or_default();
        if text.contains("<Error>") {
            bail!("s3 complete upload: {}", tag(&text, "Message").unwrap_or(text));
        }
        Ok(())
    }

    pub async fn abort(&self, key: &str, upload: &str) {
        if let Ok(rb) = self.request(reqwest::Method::DELETE, key, &[("uploadId", upload.to_string())]) {
            let _ = rb.send().await;
        }
    }

    pub async fn get(&self, key: &str) -> Result<reqwest::Response> {
        let r = self.request(reqwest::Method::GET, key, &[])?.send().await?;
        Self::check(r, "download").await
    }

    pub async fn delete(&self, key: &str) -> Result<()> {
        let r = self.request(reqwest::Method::DELETE, key, &[])?.send().await?;
        if r.status().as_u16() == 404 {
            return Ok(());
        }
        Self::check(r, "delete").await.map(|_| ())
    }
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(xml[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(amz_date(0), ("19700101T000000Z".into(), "19700101".into()));
        assert_eq!(amz_date(1_709_210_096), ("20240229T123456Z".into(), "20240229".into()));
    }

    #[test]
    fn uri_encoding() {
        assert_eq!(encode("a b/c+d", false), "a%20b/c%2Bd");
        assert_eq!(encode("a/b", true), "a%2Fb");
    }
}
