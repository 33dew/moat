use crate::config::Config;
use crate::s3::{PART_SIZE, S3};
use crate::spec::{Server, now};
use crate::storage::Layout;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Creating,
    Ok,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Backup {
    pub id: String,
    pub name: String,
    pub status: Status,
    pub storage: String,
    pub created_at: u64,
    #[serde(default)]
    pub completed_at: Option<u64>,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

pub struct Store<'a> {
    pub layout: &'a Layout,
    pub cfg: &'a Config,
}

const MIN_FREE: u64 = 1 << 30;

impl Store<'_> {
    fn dir(&self, server: &str) -> PathBuf {
        self.layout.root.join("backups").join(server)
    }

    fn index(&self, server: &str) -> PathBuf {
        self.dir(server).join("index.json")
    }

    pub fn file(&self, server: &str, id: &str) -> PathBuf {
        self.dir(server).join(format!("{id}.tar.gz"))
    }

    pub fn list(&self, server: &str) -> Vec<Backup> {
        std::fs::read(self.index(server)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, server: &str, list: &[Backup]) -> Result<()> {
        let dir = self.dir(server);
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join(".index.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
        std::fs::rename(tmp, self.index(server))?;
        Ok(())
    }

    pub fn get(&self, server: &str, id: &str) -> Option<Backup> {
        self.list(server).into_iter().find(|b| b.id == id)
    }

    pub fn update(&self, server: &str, b: &Backup) -> Result<()> {
        let mut list = self.list(server);
        match list.iter_mut().find(|x| x.id == b.id) {
            Some(x) => *x = b.clone(),
            None => list.push(b.clone()),
        }
        self.save(server, &list)
    }

    fn s3(&self) -> Result<Option<S3>> {
        self.cfg.s3.clone().map(S3::new).transpose()
    }

    pub fn used(&self, server: &str) -> u64 {
        self.list(server).iter().filter(|b| b.status != Status::Failed).map(|b| b.size).sum()
    }

    pub fn recover(&self) {
        let Ok(rd) = std::fs::read_dir(self.layout.root.join("backups")) else { return };
        for e in rd.flatten() {
            let server = e.file_name().to_string_lossy().into_owned();
            let mut list = self.list(&server);
            let mut changed = false;
            for b in list.iter_mut().filter(|b| b.status == Status::Creating) {
                b.status = Status::Failed;
                b.error = Some("the daemon stopped while this backup was running".into());
                let _ = std::fs::remove_file(self.file(&server, &b.id));
                changed = true;
            }
            if changed {
                let _ = self.save(&server, &list);
            }
        }
    }

    pub fn begin(&self, s: &Server, name: Option<String>, ignore: Vec<String>, locked: bool, rotate: bool) -> Result<(Backup, Vec<Backup>), (u16, String)> {
        let id = s.spec.id.as_str();
        let mut list = self.list(id);
        if list.iter().any(|b| b.status == Status::Creating) {
            return Err((409, "a backup of this server is already running".into()));
        }
        let limit = s.spec.limits.backups as usize;
        if limit == 0 {
            return Err((409, "backups are disabled for this server (limits.backups = 0)".into()));
        }
        list.retain(|b| b.status != Status::Failed);
        let mut evict = Vec::new();
        while list.len() >= limit {
            if !rotate {
                return Err((409, format!("backup limit reached ({limit}); delete one or pass rotate")));
            }
            let Some(pos) = list.iter().enumerate().filter(|(_, b)| !b.locked).min_by_key(|(_, b)| b.created_at).map(|(i, _)| i) else {
                return Err((409, "backup limit reached and every backup is locked".into()));
            };
            evict.push(list.remove(pos));
        }
        let used: u64 = list.iter().map(|b| b.size).sum();
        if used >= s.spec.limits.backup_space() {
            return Err((409, format!("backup space used up ({} of {})", crate::size::human(used), crate::size::human(s.spec.limits.backup_space()))));
        }
        let t = now();
        let b = Backup {
            id: format!("{t:x}{}", crate::config::random_hex(4).map_err(|e| (500, e.to_string()))?),
            name: name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("backup-{t}")),
            status: Status::Creating,
            storage: if self.cfg.s3.is_some() { "s3".into() } else { "local".into() },
            created_at: t,
            completed_at: None,
            size: 0,
            sha256: None,
            locked,
            ignore,
            error: None,
        };
        Ok((b, evict))
    }

    pub async fn remove(&self, server: &str, b: &Backup) -> Result<()> {
        if b.storage == "s3" && b.status == Status::Ok {
            let s3 = self.s3()?.ok_or_else(|| anyhow!("backup {} is on s3 but s3 is not configured", b.id))?;
            s3.delete(&s3.key(server, &b.id)).await?;
        }
        let _ = std::fs::remove_file(self.file(server, &b.id));
        let mut list = self.list(server);
        list.retain(|x| x.id != b.id);
        self.save(server, &list)
    }

    pub async fn purge(&self, server: &str) -> Result<()> {
        for b in self.list(server) {
            self.remove(server, &b).await?;
        }
        let _ = std::fs::remove_dir_all(self.dir(server));
        Ok(())
    }

    pub async fn run(&self, s: &Server, mut b: Backup) -> Result<Backup> {
        let allowance = s.spec.limits.backup_space().saturating_sub(self.used(&s.spec.id));
        let r = self.write(s, &b, allowance).await;
        match r {
            Ok((size, sha)) => {
                b.status = Status::Ok;
                b.size = size;
                b.sha256 = Some(sha);
                b.completed_at = Some(now());
            }
            Err(e) => {
                b.status = Status::Failed;
                b.error = Some(format!("{e:#}"));
                b.completed_at = Some(now());
                let _ = std::fs::remove_file(self.file(&s.spec.id, &b.id));
            }
        }
        self.update(&s.spec.id, &b)?;
        Ok(b)
    }

    async fn write(&self, s: &Server, b: &Backup, allowance: u64) -> Result<(u64, String)> {
        let mut args = vec!["backup"];
        args.extend(b.ignore.iter().map(String::as_str));
        let (mut cmd, _slot) = crate::jail::command(s, &args)?;
        let mut child = cmd.spawn()?;
        let mut out = child.stdout.take().context("no stdout")?;
        let mut stderr = child.stderr.take().context("no stderr")?;
        let err_task = tokio::spawn(async move {
            let mut e = Vec::new();
            let _ = stderr.read_to_end(&mut e).await;
            e
        });
        let s3 = self.s3()?;
        let mut sink: Sink = match &s3 {
            Some(c) => {
                let key = c.key(&s.spec.id, &b.id);
                let upload = c.start(&key).await?;
                Sink::S3 { client: c, key, upload, buf: Vec::with_capacity(PART_SIZE), etags: Vec::new() }
            }
            None => {
                std::fs::create_dir_all(self.dir(&s.spec.id))?;
                Sink::File(tokio::fs::File::create(self.file(&s.spec.id, &b.id)).await?)
            }
        };
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut buf = vec![0u8; 256 * 1024];
        let mut checked = 0u64;
        let result: Result<()> = async {
            loop {
                let n = out.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > allowance {
                    bail!("backup space exceeded: the archive is larger than the {} left for this server", crate::size::human(allowance));
                }
                if matches!(sink, Sink::File(_)) && size - checked > 32 << 20 {
                    checked = size;
                    let free = crate::sys::statvfs(&self.layout.root).map(|v| v.free).unwrap_or(u64::MAX);
                    if free < MIN_FREE {
                        bail!("the node disk is almost full ({} free); backup aborted", crate::size::human(free));
                    }
                }
                hash.update(&buf[..n]);
                sink.write(&buf[..n]).await?;
            }
            let status = child.wait().await?;
            if !status.success() {
                let e = err_task.await.unwrap_or_default();
                let v: serde_json::Value = serde_json::from_slice(&e).unwrap_or_default();
                bail!("{}", v["error"].as_str().map(str::to_string).unwrap_or_else(|| String::from_utf8_lossy(&e).trim().to_string()));
            }
            sink.finish().await
        }
        .await;
        if let Err(e) = result {
            let _ = child.kill().await;
            sink.abort().await;
            return Err(e);
        }
        Ok((size, hex::encode(hash.finalize())))
    }

    pub async fn open(&self, server: &str, b: &Backup) -> Result<Reader> {
        if b.status != Status::Ok {
            bail!("backup {} is not complete", b.id);
        }
        if b.storage == "s3" {
            let s3 = self.s3()?.ok_or_else(|| anyhow!("backup {} is on s3 but s3 is not configured", b.id))?;
            return Ok(Reader::S3(Box::pin(s3.get(&s3.key(server, &b.id)).await?.bytes_stream())));
        }
        Ok(Reader::File(tokio::fs::File::open(self.file(server, &b.id)).await.with_context(|| format!("open backup {}", b.id))?))
    }

    pub async fn restore(&self, s: &Server, b: &Backup, truncate: bool) -> Result<serde_json::Value> {
        let mut reader = self.open(&s.spec.id, b).await?;
        let (mut cmd, _slot) = crate::jail::command(s, &["restore", if truncate { "truncate" } else { "merge" }])?;
        cmd.stdin(Stdio::piped());
        let mut child = cmd.spawn()?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let mut hash = Sha256::new();
        let mut broken = false;
        while let Some(chunk) = reader.next().await? {
            hash.update(&chunk);
            if stdin.write_all(&chunk).await.is_err() {
                broken = true;
                break;
            }
        }
        drop(stdin);
        let out = child.wait_with_output().await?;
        if !out.status.success() {
            let v: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap_or_default();
            bail!("{}", v["error"].as_str().map(str::to_string).unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).trim().to_string()));
        }
        if !broken && b.sha256.as_deref().is_some_and(|h| h != hex::encode(hash.finalize())) {
            bail!("checksum mismatch: the backup file is corrupted");
        }
        Ok(serde_json::from_slice(&out.stdout).unwrap_or_default())
    }
}

enum Sink<'a> {
    File(tokio::fs::File),
    S3 { client: &'a S3, key: String, upload: String, buf: Vec<u8>, etags: Vec<String> },
}

impl Sink<'_> {
    async fn write(&mut self, data: &[u8]) -> Result<()> {
        match self {
            Sink::File(f) => f.write_all(data).await?,
            Sink::S3 { client, key, upload, buf, etags } => {
                buf.extend_from_slice(data);
                if buf.len() >= PART_SIZE {
                    let part = std::mem::replace(buf, Vec::with_capacity(PART_SIZE));
                    let tag = client.part(key, upload, etags.len() as u32 + 1, part).await?;
                    etags.push(tag);
                }
            }
        }
        Ok(())
    }

    async fn finish(&mut self) -> Result<()> {
        match self {
            Sink::File(f) => {
                f.flush().await?;
                f.sync_all().await?;
            }
            Sink::S3 { client, key, upload, buf, etags } => {
                if !buf.is_empty() || etags.is_empty() {
                    let part = std::mem::take(buf);
                    let tag = client.part(key, upload, etags.len() as u32 + 1, part).await?;
                    etags.push(tag);
                }
                client.finish(key, upload, etags).await?;
            }
        }
        Ok(())
    }

    async fn abort(&mut self) {
        if let Sink::S3 { client, key, upload, .. } = self {
            client.abort(key, upload).await;
        }
    }
}

pub enum Reader {
    File(tokio::fs::File),
    S3(std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>),
}

impl Reader {
    pub async fn next(&mut self) -> Result<Option<bytes::Bytes>> {
        match self {
            Reader::File(f) => {
                let mut buf = vec![0u8; 256 * 1024];
                let n = f.read(&mut buf).await?;
                if n == 0 {
                    return Ok(None);
                }
                buf.truncate(n);
                Ok(Some(buf.into()))
            }
            Reader::S3(s) => Ok(futures_util::StreamExt::next(s).await.transpose()?),
        }
    }
}
