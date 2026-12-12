use crate::auth;
use crate::config::Config;
use crate::spec::{self, Server};
use crate::storage::Layout;
use anyhow::{Context, Result};
use russh::keys::ssh_key::{LineEnding, private::Ed25519Keypair};
use russh::keys::{HashAlg, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use serde_json::json;
use std::collections::HashMap;
use std::io::Read;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

struct Shared {
    layout: Arc<Layout>,
    cfg: Config,
    http: reqwest::Client,
    throttle: auth::Throttle,
}

#[derive(Clone)]
struct SshServer(Arc<Shared>);

impl russh::server::Server for SshServer {
    type Handler = SshSession;

    fn new_client(&mut self, peer: Option<SocketAddr>) -> SshSession {
        SshSession { shared: self.0.clone(), peer, login: None, channels: HashMap::new() }
    }
}

struct Login {
    server: String,
    read_only: bool,
}

struct SshSession {
    shared: Arc<Shared>,
    peer: Option<SocketAddr>,
    login: Option<Login>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

fn server_of(user: &str) -> &str {
    user.rsplit('.').next().unwrap_or(user)
}

fn exists(layout: &Layout, id: &str) -> bool {
    spec::valid_id(id) && layout.state_file(id).exists()
}

impl SshSession {
    fn ip(&self) -> String {
        self.peer.map(|p| p.ip().to_string()).unwrap_or_default()
    }

    async fn callback(&self, user: &str, password: Option<&str>, key: Option<String>) -> Option<Login> {
        let url = self.shared.cfg.sftp_auth_url.as_ref()?;
        let body = serde_json::to_vec(&json!({ "username": user, "password": password, "public_key": key, "ip": self.ip() })).ok()?;
        let sig = format!("sha256={}", hex::encode(auth::sign_bytes(&self.shared.cfg.token, &body)));
        let res = self
            .shared
            .http
            .post(url)
            .header("content-type", "application/json")
            .header("x-moat-signature", sig)
            .body(body)
            .send()
            .await
            .ok()?;
        if !res.status().is_success() {
            return None;
        }
        let v: serde_json::Value = res.json().await.ok()?;
        let server = v["server"].as_str()?.to_string();
        let scopes: Vec<&str> = v["scopes"].as_array().map(|a| a.iter().filter_map(|s| s.as_str()).collect()).unwrap_or_else(|| vec!["files"]);
        if !exists(&self.shared.layout, &server) || !(scopes.contains(&"files") || scopes.contains(&"files.read")) {
            return None;
        }
        Some(Login { server, read_only: !scopes.contains(&"files") })
    }

    fn accept(&mut self, user: &str, login: Login) -> Auth {
        log(&login.server, &format!("sftp login as {user} from {}{}", self.ip(), if login.read_only { " (read-only)" } else { "" }));
        self.login = Some(login);
        Auth::Accept
    }

    fn reject(&self, user: &str) -> Auth {
        log("-", &format!("sftp login failed for {user} from {}", self.ip()));
        Auth::reject()
    }

    fn blocked(&self) -> bool {
        self.peer.is_some_and(|p| self.shared.throttle.blocked(p.ip(), spec::now()))
    }

    fn failed_password(&self, user: &str) -> Auth {
        if let Some(p) = self.peer
            && self.shared.throttle.fail(p.ip(), spec::now())
        {
            log("-", &format!("sftp: {} blocked for {} s after {} failed passwords", p.ip(), auth::BLOCK_SECS, auth::MAX_FAILURES));
        }
        self.reject(user)
    }
}

impl russh::server::Handler for SshSession {
    type Error = anyhow::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth> {
        if self.blocked() {
            return Ok(Auth::reject());
        }
        let id = server_of(user).to_string();
        if exists(&self.shared.layout, &id) {
            if auth::constant_eq(password, &self.shared.cfg.token) {
                return Ok(self.accept(user, Login { server: id, read_only: false }));
            }
            if let Ok(c) = auth::verify(&self.shared.cfg.token, password, spec::now())
                && c.sub == id
                && c.allows("files.read")
            {
                let read_only = !c.allows("files");
                return Ok(self.accept(user, Login { server: id, read_only }));
            }
        }
        match self.callback(user, Some(password), None).await {
            Some(l) => Ok(self.accept(user, l)),
            None => Ok(self.failed_password(user)),
        }
    }

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth> {
        if self.blocked() {
            return Ok(Auth::reject());
        }
        let k = key.public_key.to_openssh().ok();
        match self.callback(user, None, k).await {
            Some(l) => Ok(self.accept(user, l)),
            None => Ok(self.reject(user)),
        }
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _session: &mut Session) -> Result<()> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_eof(&mut self, channel: ChannelId, session: &mut Session) -> Result<()> {
        session.close(channel)?;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<()> {
        let _ = session.data(channel, &b"This node only provides SFTP.\r\n"[..]);
        session.channel_failure(channel)?;
        session.close(channel)?;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, _data: &[u8], session: &mut Session) -> Result<()> {
        session.channel_failure(channel)?;
        session.close(channel)?;
        Ok(())
    }

    async fn subsystem_request(&mut self, channel_id: ChannelId, name: &str, session: &mut Session) -> Result<()> {
        let (Some(login), Some(channel)) = (self.login.as_ref(), self.channels.remove(&channel_id)) else {
            session.channel_failure(channel_id)?;
            return Ok(());
        };
        if name != "sftp" {
            session.channel_failure(channel_id)?;
            return Ok(());
        }
        let (child, slot) = match spawn(&self.shared.layout, &login.server, login.read_only).await {
            Ok(c) => c,
            Err(e) => {
                log(&login.server, &format!("sftp session failed: {e:#}"));
                session.channel_failure(channel_id)?;
                return Ok(());
            }
        };
        session.channel_success(channel_id)?;
        let id = login.server.clone();
        tokio::spawn(async move {
            let mut child = child;
            let _slot = slot;
            let (Some(out), Some(inp)) = (child.stdout.take(), child.stdin.take()) else { return };
            let mut pipe = tokio::io::join(out, inp);
            let mut stream = channel.into_stream();
            if let Err(e) = tokio::io::copy_bidirectional(&mut stream, &mut pipe).await
                && e.kind() != std::io::ErrorKind::BrokenPipe
                && e.kind() != std::io::ErrorKind::ConnectionReset
            {
                log(&id, &format!("sftp session ended: {e}"));
            }
            let _ = child.kill().await;
        });
        Ok(())
    }
}

async fn spawn(layout: &Arc<Layout>, id: &str, read_only: bool) -> Result<(tokio::process::Child, crate::jail::Slot)> {
    let (l, i) = (layout.clone(), id.to_string());
    let s: Server = tokio::task::spawn_blocking(move || -> Result<Server> {
        let s = l.load(&i)?;
        l.ensure_mounted(&s)?;
        Ok(s)
    })
    .await??;
    let (mut cmd, slot) = crate::jail::command(&s, &["sftp", if read_only { "ro" } else { "rw" }])?;
    cmd.stdin(Stdio::piped()).stderr(Stdio::null());
    Ok((cmd.spawn()?, slot))
}

fn host_key(root: &Path) -> Result<PrivateKey> {
    let p = root.join("ssh_host_ed25519_key");
    if p.exists() {
        return russh::keys::load_secret_key(&p, None).with_context(|| format!("load {}", p.display()));
    }
    let mut seed = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    let pem = key.to_openssh(LineEnding::LF)?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?;
    std::io::Write::write_all(&mut f, pem.as_bytes())?;
    Ok(key)
}

pub async fn start(layout: Arc<Layout>, cfg: Config) -> Result<()> {
    let key = host_key(&layout.root)?;
    let fp = key.public_key().fingerprint(HashAlg::Sha256);
    let config = russh::server::Config {
        auth_rejection_time: Duration::from_secs(2),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        max_auth_attempts: 5,
        inactivity_timeout: Some(Duration::from_secs(1800)),
        keepalive_interval: Some(Duration::from_secs(30)),
        keys: vec![key],
        ..Default::default()
    };
    let listener = tokio::net::TcpListener::bind(&cfg.sftp_listen).await.with_context(|| format!("listen on {}", cfg.sftp_listen))?;
    log("-", &format!("sftp listening on {} (host key {fp})", cfg.sftp_listen));
    let shared = Arc::new(Shared { layout, cfg, http: reqwest::Client::builder().timeout(Duration::from_secs(10)).build()?, throttle: Default::default() });
    let mut server = SshServer(shared);
    tokio::spawn(async move {
        if let Err(e) = server.run_on_socket(Arc::new(config), &listener).await {
            eprintln!("sftp server stopped: {e}");
        }
    });
    Ok(())
}

fn log(id: &str, msg: &str) {
    crate::daemon::log(id, msg);
}
