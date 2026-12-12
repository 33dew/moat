use crate::auth::{self, Claims};
use crate::config::Config;
use crate::docker;
use crate::events::Bus;
use crate::server;
use crate::size;
use crate::spec::{self, Backend, Install, Limits, Server, Spec, Stop, now};
use crate::stats::{Sampler, Stats};
use crate::storage::Layout;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bollard::Docker;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct App {
    pub layout: Arc<Layout>,
    pub docker: Docker,
    pub cfg: Config,
    pub bus: Bus,
    pub busy: Mutex<HashSet<String>>,
    pub proxy: Option<Arc<crate::proxy::Proxy>>,
    pub net_lock: tokio::sync::Mutex<()>,
    pub metrics: Option<Arc<crate::metrics::Metrics>>,
}

type St = State<Arc<App>>;

pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        let code = if e.is::<crate::jail::TooMany>() { StatusCode::TOO_MANY_REQUESTS } else { StatusCode::INTERNAL_SERVER_ERROR };
        ApiError(code, format!("{e:#}"))
    }
}

pub(crate) fn err(code: StatusCode, msg: impl Into<String>) -> ApiError {
    ApiError(code, msg.into())
}

pub(crate) type R<T> = Result<T, ApiError>;

pub(crate) enum Access {
    Node,
    User(Claims),
}

#[derive(Deserialize, Default)]
pub(crate) struct TokenQuery {
    pub token: Option<String>,
}

pub(crate) fn authorize(app: &App, headers: &HeaderMap, q: &TokenQuery, server: Option<&str>, scope: Option<&str>) -> R<Access> {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::trim);
    let Some(tok) = bearer.or(q.token.as_deref()) else { return Err(err(StatusCode::UNAUTHORIZED, "missing token")) };
    if auth::constant_eq(tok, &app.cfg.token) {
        return Ok(Access::Node);
    }
    let c = auth::verify(&app.cfg.token, tok, now()).map_err(|e| err(StatusCode::UNAUTHORIZED, e.to_string()))?;
    match (server, scope) {
        (Some(id), Some(sc)) if c.sub == id && c.allows(sc) => Ok(Access::User(c)),
        _ => Err(err(StatusCode::FORBIDDEN, "token does not grant access to this resource")),
    }
}

pub(crate) fn node_only(app: &App, headers: &HeaderMap) -> R<()> {
    authorize(app, headers, &TokenQuery::default(), None, None).map(|_| ())
}

pub(crate) fn load(app: &App, id: &str) -> R<Server> {
    if !spec::valid_id(id) || !app.layout.state_file(id).exists() {
        return Err(err(StatusCode::NOT_FOUND, format!("server {id} not found")));
    }
    Ok(app.layout.load(id)?)
}

async fn lock(app: &Arc<App>, id: &str) -> R<std::fs::File> {
    let (l, id) = (app.layout.clone(), id.to_string());
    Ok(tokio::task::spawn_blocking(move || l.lock(&id)).await.map_err(|e| anyhow::anyhow!(e))??)
}

fn busy(app: &App, id: &str) -> bool {
    app.busy.lock().unwrap().contains(id)
}

pub(crate) struct BusyGuard(Arc<App>, String);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.busy.lock().unwrap().remove(&self.1);
    }
}

pub(crate) fn mark_busy(app: &Arc<App>, id: &str) -> R<BusyGuard> {
    if !app.busy.lock().unwrap().insert(id.to_string()) {
        return Err(err(StatusCode::CONFLICT, format!("{id} is busy (installing or changing power state)")));
    }
    Ok(BusyGuard(app.clone(), id.to_string()))
}

async fn status_of(app: &App, s: &Server) -> (String, Option<docker::State>) {
    let st = docker::state(&app.docker, &docker::container_name(&s.spec.id)).await.ok().flatten();
    let running = st.as_ref().map(|x| x.status.as_str());
    let status = match running {
        _ if busy(app, &s.spec.id) && !s.installed => "installing",
        Some("running") => "running",
        Some("restarting") => "starting",
        _ if s.crashed => "crashed",
        _ if s.install_error.is_some() => "install_failed",
        _ => "offline",
    };
    (status.to_string(), st)
}

async fn view(app: &App, s: &Server) -> Value {
    let (status, st) = status_of(app, s).await;
    let usage = app.layout.usage(s).ok();
    let running_ip = if status == "running" { docker::ip_of(&app.docker, &s.spec.id).await } else { None };
    json!({
        "id": s.spec.id,
        "status": status,
        "desired": s.desired,
        "image": s.spec.image,
        "cmd": s.spec.cmd,
        "env": s.spec.env,
        "user": s.spec.user,
        "mount_path": s.spec.mount_path,
        "limits": s.spec.limits,
        "install": s.spec.install.as_ref().map(|i| json!({"image": i.image, "entrypoint": i.entrypoint, "timeout": i.timeout})),
        "stop": s.spec.stop,
        "backend": s.backend,
        "installed": s.installed,
        "install_error": s.install_error,
        "crashed": s.crashed,
        "crashes": s.crashes.len(),
        "started_at": st.as_ref().filter(|x| x.status == "running").and_then(|x| x.started_at.clone()),
        "exit_code": st.as_ref().filter(|x| x.status == "exited").map(|x| x.exit_code),
        "oom_killed": st.as_ref().map(|x| x.oom_killed).unwrap_or(false),
        "ip": match running_ip { Some(ip) => json!(ip), None => Value::Null },
        "ports": s.spec.ports,
        "sites": match &app.proxy {
            Some(p) => json!(p.sites(&s.spec.id)),
            None => json!(s.spec.sites),
        },
        "usage": usage.map(|u| json!({"disk": u.used, "disk_limit": u.limit, "inodes": u.inodes_used, "inodes_limit": u.inodes_limit})),
    })
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SizeIn {
    Bytes(u64),
    Text(String),
}

impl SizeIn {
    fn get(&self) -> anyhow::Result<u64> {
        match self {
            SizeIn::Bytes(b) => Ok(*b),
            SizeIn::Text(t) => size::parse(t),
        }
    }
}

fn sz(v: &Option<SizeIn>) -> anyhow::Result<Option<u64>> {
    v.as_ref().map(SizeIn::get).transpose()
}

#[derive(Deserialize, Default)]
struct LimitsIn {
    cpu: Option<f64>,
    memory: Option<SizeIn>,
    disk: Option<SizeIn>,
    inodes: Option<u64>,
    pids: Option<i64>,
    nofile: Option<u64>,
    tmp: Option<SizeIn>,
    log: Option<SizeIn>,
    io_read_bps: Option<SizeIn>,
    io_write_bps: Option<SizeIn>,
    io_read_iops: Option<u64>,
    io_write_iops: Option<u64>,
    net_in_bps: Option<SizeIn>,
    net_out_bps: Option<SizeIn>,
    backups: Option<u32>,
    backup_space: Option<SizeIn>,
}

fn nonzero(v: Option<u64>, cur: Option<u64>) -> Option<u64> {
    match v {
        Some(0) => None,
        Some(x) => Some(x),
        None => cur,
    }
}

impl LimitsIn {
    fn apply(&self, base: &Limits) -> anyhow::Result<Limits> {
        let mut l = base.clone();
        if let Some(v) = self.cpu {
            l.cpu = v;
        }
        if let Some(v) = sz(&self.memory)? {
            l.memory = v;
        }
        if let Some(v) = sz(&self.disk)? {
            if self.inodes.is_none() && l.inodes == crate::default_inodes(l.disk) {
                l.inodes = crate::default_inodes(v);
            }
            l.disk = v;
        }
        if let Some(v) = self.inodes {
            l.inodes = v;
        }
        if let Some(v) = self.pids {
            l.pids = v;
        }
        if let Some(v) = self.nofile {
            l.nofile = v;
        }
        if let Some(v) = sz(&self.tmp)? {
            l.tmp = v;
        }
        if let Some(v) = sz(&self.log)? {
            l.log = v;
        }
        l.io_read_bps = nonzero(sz(&self.io_read_bps)?, l.io_read_bps);
        l.io_write_bps = nonzero(sz(&self.io_write_bps)?, l.io_write_bps);
        l.io_read_iops = nonzero(self.io_read_iops, l.io_read_iops);
        l.io_write_iops = nonzero(self.io_write_iops, l.io_write_iops);
        l.net_in_bps = nonzero(sz(&self.net_in_bps)?, l.net_in_bps);
        l.net_out_bps = nonzero(sz(&self.net_out_bps)?, l.net_out_bps);
        if let Some(v) = self.backups {
            l.backups = v;
        }
        l.backup_space = nonzero(sz(&self.backup_space)?, l.backup_space);
        crate::validate(&l)?;
        Ok(l)
    }
}

pub fn default_limits() -> Limits {
    let disk = 1 << 30;
    Limits { cpu: 1.0, memory: 512 << 20, disk, inodes: crate::default_inodes(disk), pids: 256, nofile: 8192, tmp: 64 << 20, log: 10 << 20, io_read_bps: None, io_write_bps: None, io_read_iops: None, io_write_iops: None, net_in_bps: None, net_out_bps: None, backups: 3, backup_space: None }
}

#[derive(Deserialize)]
struct InstallIn {
    image: String,
    script: String,
    entrypoint: Option<String>,
    timeout: Option<u64>,
}

#[derive(Deserialize, Default)]
struct StopIn {
    signal: Option<String>,
    command: Option<String>,
    timeout: Option<u64>,
}

#[derive(Deserialize)]
struct CreateIn {
    id: String,
    image: String,
    #[serde(default)]
    cmd: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    user: Option<String>,
    mount_path: Option<String>,
    backend: Option<String>,
    #[serde(default)]
    limits: LimitsIn,
    install: Option<InstallIn>,
    stop: Option<StopIn>,
    #[serde(default)]
    start: bool,
    #[serde(default)]
    ports: Vec<crate::net::PortIn>,
    #[serde(default)]
    sites: Vec<SiteIn>,
}

#[derive(Deserialize)]
struct SiteIn {
    domain: String,
    port: u16,
    tls: Option<spec::Tls>,
}

fn sites_in(app: &App, id: &str, want: Vec<SiteIn>) -> R<Vec<spec::Site>> {
    let mut taken: HashMap<String, String> = HashMap::new();
    for s in app.layout.load_all()? {
        if s.spec.id != id {
            for site in s.spec.sites {
                taken.insert(site.domain, s.spec.id.clone());
            }
        }
    }
    let mut out: Vec<spec::Site> = Vec::new();
    for w in want {
        let domain = w.domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if !spec::valid_domain(&domain) {
            return Err(err(StatusCode::BAD_REQUEST, format!("invalid domain {}", w.domain)));
        }
        if w.port == 0 {
            return Err(err(StatusCode::BAD_REQUEST, "site port must be 1-65535"));
        }
        if app.cfg.api_domain.as_deref() == Some(domain.as_str()) {
            return Err(err(StatusCode::CONFLICT, format!("{domain} is the api domain of this node")));
        }
        if let Some(other) = taken.get(&domain) {
            return Err(err(StatusCode::CONFLICT, format!("{domain} is already used by {other}")));
        }
        if out.iter().any(|o| o.domain == domain) {
            return Err(err(StatusCode::BAD_REQUEST, format!("{domain} is listed twice")));
        }
        out.push(spec::Site { domain, port: w.port, tls: w.tls.unwrap_or(spec::Tls::Auto) });
    }
    Ok(out)
}

fn ports_in(app: &App, id: &str, want: &[crate::net::PortIn]) -> R<Vec<spec::Port>> {
    crate::net::allocate(&app.layout, &app.cfg, id, want).map_err(|e| err(StatusCode::CONFLICT, e))
}

#[derive(Deserialize, Default)]
struct PatchIn {
    image: Option<String>,
    cmd: Option<Vec<String>>,
    env: Option<BTreeMap<String, String>>,
    limits: Option<LimitsIn>,
    install: Option<InstallIn>,
    stop: Option<StopIn>,
    ports: Option<Vec<crate::net::PortIn>>,
    sites: Option<Vec<SiteIn>>,
}

#[derive(Deserialize, Default)]
struct WaitQuery {
    #[serde(default)]
    wait: bool,
}

async fn system(State(app): St, headers: HeaderMap) -> R<Json<Value>> {
    node_only(&app, &headers)?;
    let servers = app.layout.load_all()?;
    let mut running = 0;
    for s in &servers {
        if server::is_running(&app.docker, &s.spec.id).await.unwrap_or(false) {
            running += 1;
        }
    }
    let mem = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| m.lines().find_map(|l| l.strip_prefix("MemTotal:").and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()))).unwrap_or(0) * 1024;
    let vfs = crate::sys::statvfs(&app.layout.root).ok();
    let allocated: u64 = servers.iter().map(|s| s.spec.limits.disk).sum();
    let allocated_memory: u64 = servers.iter().map(|s| s.spec.limits.memory).sum();
    Ok(Json(json!({
        "version": crate::VERSION,
        "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "memory_total": mem,
        "memory_allocated": allocated_memory,
        "disk_total": vfs.as_ref().map(|v| v.total),
        "disk_free": vfs.as_ref().map(|v| v.free),
        "disk_allocated": allocated,
        "backend": app.layout.detect_backend(),
        "servers": servers.len(),
        "running": running,
    })))
}

async fn list(State(app): St, headers: HeaderMap) -> R<Json<Value>> {
    node_only(&app, &headers)?;
    let mut out = Vec::new();
    for s in app.layout.load_all()? {
        out.push(view(&app, &s).await);
    }
    Ok(Json(json!({ "servers": out })))
}

async fn get_server(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(q): Query<TokenQuery>) -> R<Json<Value>> {
    authorize(&app, &headers, &q, Some(&id), Some("stats"))?;
    let s = load(&app, &id)?;
    Ok(Json(view(&app, &s).await))
}

async fn create(State(app): St, headers: HeaderMap, Json(b): Json<CreateIn>) -> R<(StatusCode, Json<Value>)> {
    node_only(&app, &headers)?;
    if !spec::valid_id(&b.id) {
        return Err(err(StatusCode::BAD_REQUEST, "invalid id: use letters, digits, '-' and '_' (max 64)"));
    }
    let limits = b.limits.apply(&default_limits()).map_err(|e| err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let stop = b.stop.unwrap_or_default();
    let spec = Spec {
        id: b.id.clone(),
        image: b.image,
        cmd: b.cmd,
        env: b.env,
        user: b.user.unwrap_or_else(|| "1000:1000".into()),
        mount_path: b.mount_path.unwrap_or_else(|| "/home/container".into()),
        limits,
        install: b.install.map(|i| Install { image: i.image, script: i.script, entrypoint: i.entrypoint.unwrap_or_else(|| "sh".into()), timeout: i.timeout.unwrap_or(900) }),
        stop: Stop { signal: stop.signal.unwrap_or_else(|| "SIGTERM".into()), command: stop.command, timeout: stop.timeout.unwrap_or(30) },
        ports: Vec::new(),
        sites: Vec::new(),
    };
    let mut spec = spec;
    spec.uid_gid().map_err(|e| err(StatusCode::BAD_REQUEST, e.to_string()))?;
    app.layout.ensure()?;
    let backend = match b.backend.as_deref() {
        Some("loop") => Backend::Loop,
        Some("project") => Backend::Project,
        None | Some("auto") => app.layout.detect_backend().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "no kernel-enforced disk quota available on this node"))?,
        Some(x) => return Err(err(StatusCode::BAD_REQUEST, format!("unknown backend {x}"))),
    };
    let _g = lock(&app, &spec.id).await?;
    if app.layout.state_file(&spec.id).exists() {
        return Err(err(StatusCode::CONFLICT, format!("server {} already exists", spec.id)));
    }
    let net = app.net_lock.lock().await;
    spec.ports = ports_in(&app, &spec.id, &b.ports)?;
    spec.sites = sites_in(&app, &spec.id, b.sites)?;
    let guard = mark_busy(&app, &spec.id)?;
    let s = server::create(&app.layout, &app.docker, &spec, backend).await?;
    drop(net);
    drop(_g);
    app.bus.publish("server.created", &spec.id, Value::Null);
    let body = view(&app, &s).await;
    let (app2, id, start) = (app.clone(), spec.id.clone(), b.start);
    tokio::spawn(async move {
        let _busy = guard;
        let Ok(_g) = lock(&app2, &id).await else { return };
        let Ok(mut s) = app2.layout.load(&id) else { return };
        if s.spec.install.is_some() {
            app2.bus.publish("install.started", &id, Value::Null);
            match server::install(&app2.layout, &app2.docker, &mut s).await {
                Ok(()) => app2.bus.publish("install.finished", &id, Value::Null),
                Err(e) => {
                    app2.bus.publish("install.failed", &id, json!({ "error": format!("{e:#}") }));
                    return;
                }
            }
        }
        let r = if start { server::start(&app2.layout, &app2.docker, &mut s).await } else { server::ensure_container(&app2.layout, &app2.docker, &mut s).await };
        if let Err(e) = r {
            app2.bus.publish("server.error", &id, json!({ "error": format!("{e:#}") }));
        }
    });
    Ok((StatusCode::CREATED, Json(body)))
}

async fn patch(State(app): St, Path(id): Path<String>, headers: HeaderMap, Json(b): Json<PatchIn>) -> R<Json<Value>> {
    node_only(&app, &headers)?;
    let _g = lock(&app, &id).await?;
    let mut s = load(&app, &id)?;
    let mut notes = Vec::new();
    if let Some(l) = &b.limits {
        let new = l.apply(&s.spec.limits).map_err(|e| err(StatusCode::BAD_REQUEST, e.to_string()))?;
        notes = server::set_limits(&app.layout, &app.docker, &mut s, new).await.map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
    }
    let mut changed = false;
    if let Some(v) = b.image {
        s.spec.image = v;
        changed = true;
    }
    if let Some(v) = b.cmd {
        s.spec.cmd = v;
        changed = true;
    }
    if let Some(v) = b.env {
        s.spec.env = v;
        changed = true;
    }
    if let Some(i) = b.install {
        s.spec.install = Some(Install { image: i.image, script: i.script, entrypoint: i.entrypoint.unwrap_or_else(|| "sh".into()), timeout: i.timeout.unwrap_or(900) });
    }
    if let Some(st) = b.stop {
        if let Some(v) = st.signal {
            s.spec.stop.signal = v;
        }
        if st.command.is_some() {
            s.spec.stop.command = st.command.filter(|c| !c.is_empty());
        }
        if let Some(v) = st.timeout {
            s.spec.stop.timeout = v;
        }
    }
    if changed {
        docker::pull(&app.docker, &s.spec.image).await?;
        notes.push("image/cmd/env apply on next start".into());
    }
    let net = app.net_lock.lock().await;
    if let Some(p) = &b.ports {
        let ports = ports_in(&app, &id, p)?;
        if ports != s.spec.ports {
            s.spec.ports = ports;
            notes.push("ports apply on next start".into());
        }
    }
    if let Some(v) = b.sites {
        s.spec.sites = sites_in(&app, &id, v)?;
        notes.push("sites updated".into());
    }
    app.layout.save(&s)?;
    drop(net);
    app.bus.publish("server.updated", &id, json!({ "notes": notes }));
    let mut v = view(&app, &s).await;
    v["notes"] = json!(notes);
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
struct DeleteQuery {
    #[serde(default)]
    keep_backups: bool,
}

async fn delete(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(q): Query<DeleteQuery>) -> R<StatusCode> {
    node_only(&app, &headers)?;
    let _g = lock(&app, &id).await?;
    let s = load(&app, &id)?;
    if busy(&app, &id) {
        return Err(err(StatusCode::CONFLICT, format!("{id} is busy")));
    }
    let store = crate::backups::Store { layout: &app.layout, cfg: &app.cfg };
    if store.list(&id).iter().any(|b| b.status == crate::backups::Status::Creating) {
        return Err(err(StatusCode::CONFLICT, format!("a backup of {id} is running")));
    }
    server::destroy(&app.layout, &app.docker, &s).await?;
    if !q.keep_backups {
        store.purge(&id).await?;
    }
    app.bus.publish("server.deleted", &id, Value::Null);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PowerIn {
    action: String,
}

pub async fn power_action(app: &Arc<App>, id: &str, action: &str) -> anyhow::Result<()> {
    let _g = lock(app, id).await.map_err(|e| anyhow::anyhow!(e.1))?;
    let mut s = app.layout.load(id)?;
    let (l, d) = (&app.layout, &app.docker);
    match action {
        "start" => server::start(l, d, &mut s).await,
        "stop" => server::stop(l, d, &mut s, None).await,
        "kill" => server::kill(l, d, &mut s).await,
        "restart" => {
            server::stop(l, d, &mut s, None).await?;
            server::start(l, d, &mut s).await
        }
        _ => anyhow::bail!("unknown action {action}"),
    }
}

async fn power(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(q): Query<TokenQuery>, Query(w): Query<WaitQuery>, Json(b): Json<PowerIn>) -> R<(StatusCode, Json<Value>)> {
    authorize(&app, &headers, &q, Some(&id), Some("power"))?;
    load(&app, &id)?;
    if !["start", "stop", "restart", "kill"].contains(&b.action.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "action must be start, stop, restart or kill"));
    }
    let guard = mark_busy(&app, &id)?;
    if w.wait {
        let r = power_action(&app, &id, &b.action).await;
        drop(guard);
        r.map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
        let s = load(&app, &id)?;
        return Ok((StatusCode::OK, Json(view(&app, &s).await)));
    }
    let app2 = app.clone();
    tokio::spawn(async move {
        let _busy = guard;
        if let Err(e) = power_action(&app2, &id, &b.action).await {
            app2.bus.publish("server.error", &id, json!({ "action": b.action, "error": format!("{e:#}") }));
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "accepted": true }))))
}

#[derive(Deserialize)]
struct CommandIn {
    command: String,
}

async fn command(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(q): Query<TokenQuery>, Json(b): Json<CommandIn>) -> R<StatusCode> {
    authorize(&app, &headers, &q, Some(&id), Some("command"))?;
    load(&app, &id)?;
    send_command(&app, &id, &b.command).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn send_command(app: &App, id: &str, cmd: &str) -> R<()> {
    if cmd.contains('\n') || cmd.contains('\r') {
        return Err(err(StatusCode::BAD_REQUEST, "command must be a single line"));
    }
    if !server::is_running(&app.docker, id).await? {
        return Err(err(StatusCode::CONFLICT, format!("{id} is not running")));
    }
    docker::send(&app.docker, &docker::container_name(id), cmd).await?;
    Ok(())
}

async fn reinstall(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(w): Query<WaitQuery>) -> R<(StatusCode, Json<Value>)> {
    node_only(&app, &headers)?;
    let s = load(&app, &id)?;
    if s.spec.install.is_none() {
        return Err(err(StatusCode::BAD_REQUEST, "server has no install script"));
    }
    if server::is_running(&app.docker, &id).await? {
        return Err(err(StatusCode::CONFLICT, "stop the server before reinstalling"));
    }
    let guard = mark_busy(&app, &id)?;
    let app2 = app.clone();
    let job = async move {
        let _busy = guard;
        let _g = lock(&app2, &id).await.map_err(|e| anyhow::anyhow!(e.1))?;
        let mut s = app2.layout.load(&id)?;
        app2.bus.publish("install.started", &id, Value::Null);
        match server::install(&app2.layout, &app2.docker, &mut s).await {
            Ok(()) => {
                app2.bus.publish("install.finished", &id, Value::Null);
                Ok(())
            }
            Err(e) => {
                app2.bus.publish("install.failed", &id, json!({ "error": format!("{e:#}") }));
                Err(e)
            }
        }
    };
    if w.wait {
        job.await.map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
        return Ok((StatusCode::OK, Json(json!({ "installed": true }))));
    }
    tokio::spawn(async move {
        let _ = job.await;
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "accepted": true }))))
}

#[derive(Deserialize)]
struct LogsQuery {
    lines: Option<usize>,
    token: Option<String>,
}

async fn logs(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(q): Query<LogsQuery>) -> R<Json<Value>> {
    authorize(&app, &headers, &TokenQuery { token: q.token.clone() }, Some(&id), Some("console"))?;
    load(&app, &id)?;
    let out = docker::logs(&app.docker, &docker::container_name(&id), q.lines.unwrap_or(100).min(5000)).await.unwrap_or_default();
    Ok(Json(json!({ "lines": out.lines().collect::<Vec<_>>() })))
}

async fn install_log(State(app): St, Path(id): Path<String>, headers: HeaderMap) -> R<Json<Value>> {
    node_only(&app, &headers)?;
    let s = load(&app, &id)?;
    let log = std::fs::read_to_string(app.layout.install_log(&id)).unwrap_or_default();
    Ok(Json(json!({ "installed": s.installed, "error": s.install_error, "log": log })))
}

fn base_stats(app: &App, s: &Server) -> Stats {
    let l = &s.spec.limits;
    let u = app.layout.usage(s).ok();
    Stats {
        cpu_limit_percent: l.cpu * 100.0,
        memory_limit: l.memory,
        pids_limit: l.pids,
        disk: u.as_ref().map(|u| u.used).unwrap_or(0),
        disk_limit: u.as_ref().map(|u| u.limit).unwrap_or(l.disk),
        inodes: u.as_ref().map(|u| u.inodes_used).unwrap_or(0),
        inodes_limit: u.as_ref().map(|u| u.inodes_limit).unwrap_or(l.inodes),
        ..Default::default()
    }
}

async fn sample(app: &App, s: &Server, sampler: &mut Sampler) -> Stats {
    let st = docker::state(&app.docker, &docker::container_name(&s.spec.id)).await.ok().flatten().filter(|x| x.status == "running");
    let pid = st.as_ref().map(|x| x.pid).unwrap_or(0);
    let cg = st.and_then(|x| docker::cgroup_of(x.pid));
    sampler.sample(cg.as_deref(), pid, base_stats(app, s))
}

async fn stats(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(q): Query<TokenQuery>) -> R<Json<Stats>> {
    authorize(&app, &headers, &q, Some(&id), Some("stats"))?;
    let s = load(&app, &id)?;
    let mut sampler = Sampler::default();
    sample(&app, &s, &mut sampler).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok(Json(sample(&app, &s, &mut sampler).await))
}

#[derive(Deserialize)]
struct TokenIn {
    scopes: Option<Vec<String>>,
    ttl: Option<u64>,
}

async fn issue_token(State(app): St, Path(id): Path<String>, headers: HeaderMap, Json(b): Json<TokenIn>) -> R<Json<Value>> {
    node_only(&app, &headers)?;
    load(&app, &id)?;
    let scopes = b.scopes.unwrap_or_else(|| auth::SCOPES.iter().map(|s| s.to_string()).collect());
    if let Some(bad) = scopes.iter().find(|s| !auth::SCOPES.contains(&s.as_str())) {
        return Err(err(StatusCode::BAD_REQUEST, format!("unknown scope {bad}; allowed: {}", auth::SCOPES.join(", "))));
    }
    let ttl = b.ttl.unwrap_or(900).clamp(10, 86_400);
    let iat = now();
    let c = Claims { sub: id, scopes, iat, exp: iat + ttl };
    Ok(Json(json!({ "token": auth::issue(&app.cfg.token, &c)?, "expires_at": c.exp, "scopes": c.scopes })))
}

async fn ws(State(app): St, Path(id): Path<String>, headers: HeaderMap, Query(q): Query<TokenQuery>, up: WebSocketUpgrade) -> R<Response> {
    let access = authorize(&app, &headers, &q, Some(&id), Some("console"))?;
    load(&app, &id)?;
    let can = |s: &str| match &access {
        Access::Node => true,
        Access::User(c) => c.allows(s),
    };
    let perms = (can("command"), can("power"), can("stats"));
    Ok(up.on_upgrade(move |sock| session(app, id, sock, perms)))
}

fn msg(event: &str, data: Value) -> Message {
    Message::Text(json!({ "event": event, "data": data }).to_string().into())
}

async fn session(app: Arc<App>, id: String, sock: WebSocket, (can_cmd, can_power, can_stats): (bool, bool, bool)) {
    let (mut tx, mut rx) = sock.split();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Message>(256);
    let writer = tokio::spawn(async move {
        while let Some(m) = out_rx.recv().await {
            if tx.send(m).await.is_err() {
                break;
            }
        }
    });

    let console = {
        let (app, id, out) = (app.clone(), id.clone(), out_tx.clone());
        tokio::spawn(async move {
            let mut since: Option<u64> = None;
            loop {
                if since.is_none() || server::is_running(&app.docker, &id).await.unwrap_or(false) {
                    let mut s = Box::pin(docker::follow(&app.docker, &docker::container_name(&id), since));
                    while let Some(Ok(chunk)) = s.next().await {
                        if out.send(msg("console", json!(chunk))).await.is_err() {
                            return;
                        }
                    }
                    since = Some(now());
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                if out.is_closed() {
                    return;
                }
            }
        })
    };

    let events = {
        let (mut sub, id, out) = (app.bus.subscribe(), id.clone(), out_tx.clone());
        tokio::spawn(async move {
            loop {
                match sub.recv().await {
                    Ok(ev) if ev.server == id => {
                        if out.send(msg(&ev.kind, ev.data)).await.is_err() {
                            return;
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
            }
        })
    };

    let ticker = {
        let (app, id, out) = (app.clone(), id.clone(), out_tx.clone());
        tokio::spawn(async move {
            let mut sampler = Sampler::default();
            let mut last_status = String::new();
            loop {
                let Ok(s) = app.layout.load(&id) else { return };
                let (status, _) = status_of(&app, &s).await;
                if status != last_status {
                    if out.send(msg("status", json!(status))).await.is_err() {
                        return;
                    }
                    last_status = status;
                }
                if can_stats && out.send(msg("stats", serde_json::to_value(sample(&app, &s, &mut sampler).await).unwrap_or_default())).await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        })
    };

    while let Some(Ok(m)) = rx.next().await {
        let Message::Text(t) = m else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&t) else {
            let _ = out_tx.send(msg("error", json!("expected JSON {\"event\": ..., \"data\": ...}"))).await;
            continue;
        };
        let data = v.get("data").and_then(|d| d.as_str()).unwrap_or_default().to_string();
        match v.get("event").and_then(|e| e.as_str()) {
            Some("command") if can_cmd => {
                if let Err(e) = send_command(&app, &id, &data).await {
                    let _ = out_tx.send(msg("error", json!(e.1))).await;
                }
            }
            Some("power") if can_power => match mark_busy(&app, &id) {
                Ok(guard) => {
                    let (app, id, out) = (app.clone(), id.clone(), out_tx.clone());
                    tokio::spawn(async move {
                        let _busy = guard;
                        if let Err(e) = power_action(&app, &id, &data).await {
                            let _ = out.send(msg("error", json!(format!("{e:#}")))).await;
                        }
                    });
                }
                Err(e) => {
                    let _ = out_tx.send(msg("error", json!(e.1))).await;
                }
            },
            Some("command") | Some("power") => {
                let _ = out_tx.send(msg("error", json!("your token does not allow this"))).await;
            }
            _ => {
                let _ = out_tx.send(msg("error", json!("unknown event"))).await;
            }
        }
    }
    console.abort();
    events.abort();
    ticker.abort();
    drop(out_tx);
    let _ = writer.await;
}

#[derive(Deserialize)]
struct CertIn {
    certificate: String,
    key: String,
}

async fn sites(State(app): St, Path(id): Path<String>, headers: HeaderMap) -> R<Json<Value>> {
    node_only(&app, &headers)?;
    let s = load(&app, &id)?;
    Ok(Json(json!({ "sites": match &app.proxy { Some(p) => json!(p.sites(&id)), None => json!(s.spec.sites) } })))
}

async fn put_cert(State(app): St, Path((id, domain)): Path<(String, String)>, headers: HeaderMap, Json(b): Json<CertIn>) -> R<Json<Value>> {
    node_only(&app, &headers)?;
    load(&app, &id)?;
    let p = app.proxy.as_ref().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "the proxy is disabled on this node"))?;
    let domain = domain.to_ascii_lowercase();
    p.install_cert(&id, &domain, &b.certificate, &b.key).map_err(|e| err(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    app.bus.publish("site.certificate_installed", &id, json!({ "domain": domain }));
    Ok(Json(json!({ "sites": p.sites(&id) })))
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/system", get(system))
        .route("/api/servers", get(list).post(create))
        .route("/api/servers/{id}", get(get_server).patch(patch).delete(delete))
        .route("/api/servers/{id}/power", post(power))
        .route("/api/servers/{id}/command", post(command))
        .route("/api/servers/{id}/reinstall", post(reinstall))
        .route("/api/servers/{id}/logs", get(logs))
        .route("/api/servers/{id}/install-log", get(install_log))
        .route("/api/servers/{id}/stats", get(stats))
        .route("/api/servers/{id}/tokens", post(issue_token))
        .route("/api/servers/{id}/ws", get(ws))
        .route("/api/servers/{id}/sites", get(sites))
        .route("/api/servers/{id}/sites/{domain}/certificate", axum::routing::put(put_cert))
        .merge(crate::files::routes())
        .merge(crate::backup_api::routes())
        .with_state(app)
}
