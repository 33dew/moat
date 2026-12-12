mod api;
mod backup_api;
mod backups;
mod auth;
mod config;
mod daemon;
mod docker;
mod events;
mod files;
mod fsops;
mod host;
mod jail;
mod metrics;
mod net;
mod proxy;
mod s3;
mod server;
mod sftp;
mod size;
mod spec;
mod stats;
mod storage;
mod sys;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use spec::{Backend, Install, Limits, Spec, Stop};

pub const VERSION: &str = match option_env!("MOAT_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use storage::Layout;

#[derive(Parser)]
#[command(name = "moat", version = VERSION, about = "Docker containers with limits the kernel actually enforces")]
struct Cli {
    #[arg(long, env = "MOAT_ROOT", default_value = "/var/lib/moat", global = true)]
    root: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum BackendArg {
    Auto,
    Project,
    Loop,
}

#[derive(Subcommand)]
enum Cmd {
    Check,
    Create(Box<CreateArgs>),
    Start { id: String },
    Stop {
        id: String,
        #[arg(long)]
        timeout: Option<u64>,
    },
    Restart { id: String },
    Kill { id: String },
    Install { id: String },
    Set(Box<SetArgs>),
    Rm { id: String },
    Status { id: String },
    List,
    Path { id: String },
    Wait {
        id: String,
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    Logs {
        id: String,
        #[arg(long, default_value_t = 50)]
        tail: usize,
    },
    Send {
        id: String,
        #[arg(required = true, trailing_var_arg = true)]
        line: Vec<String>,
    },
    Console { id: String },
    Backup {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        ignore: Vec<String>,
    },
    Backups { id: String },
    Restore {
        id: String,
        backup: String,
        #[arg(long)]
        truncate: bool,
    },
    Daemon(Box<DaemonArgs>),
    Config {
        key: Option<String>,
        value: Option<String>,
        #[arg(long)]
        unset: bool,
    },
    Token {
        #[arg(long)]
        server: Option<String>,
        #[arg(long, value_delimiter = ',')]
        scopes: Option<Vec<String>>,
        #[arg(long, default_value_t = 900)]
        ttl: u64,
        #[arg(long)]
        rotate: bool,
    },
}

#[derive(Parser)]
struct DaemonArgs {
    #[arg(long)]
    pub once: bool,
    #[arg(long, default_value_t = 5)]
    pub max_crashes: usize,
    #[arg(long, default_value_t = 600)]
    pub crash_window: u64,
    #[arg(long)]
    pub listen: Option<String>,
    #[arg(long)]
    pub no_api: bool,
    #[arg(long)]
    pub webhook_url: Option<String>,
    #[arg(long)]
    pub sftp_listen: Option<String>,
    #[arg(long)]
    pub no_sftp: bool,
    #[arg(long)]
    pub sftp_auth_url: Option<String>,
    #[arg(long)]
    pub no_proxy: bool,
    #[arg(long)]
    pub proxy_http: Option<String>,
    #[arg(long)]
    pub proxy_https: Option<String>,
    #[arg(long)]
    pub acme_email: Option<String>,
    #[arg(long)]
    pub acme_directory: Option<String>,
    #[arg(long)]
    pub acme_ca: Option<String>,
    #[arg(long)]
    pub port_range: Option<String>,
    #[arg(long)]
    pub api_domain: Option<String>,
}

#[derive(Parser)]
struct CreateArgs {
    id: String,
    #[arg(long)]
    image: String,
    #[arg(long, default_value = "1")]
    cpu: f64,
    #[arg(long, default_value = "512M")]
    memory: String,
    #[arg(long, default_value = "1G")]
    disk: String,
    #[arg(long)]
    inodes: Option<u64>,
    #[arg(long, default_value_t = 256)]
    pids: i64,
    #[arg(long, default_value_t = 8192)]
    nofile: u64,
    #[arg(long, default_value = "64M")]
    tmp: String,
    #[arg(long, default_value = "10M")]
    log: String,
    #[arg(long)]
    io_read: Option<String>,
    #[arg(long)]
    io_write: Option<String>,
    #[arg(long)]
    iops_read: Option<u64>,
    #[arg(long)]
    iops_write: Option<u64>,
    #[arg(long)]
    net_in: Option<String>,
    #[arg(long)]
    net_out: Option<String>,
    #[arg(short = 'p', long = "port")]
    ports: Vec<String>,
    #[arg(long, default_value = "1000:1000")]
    user: String,
    #[arg(long, default_value = "/home/container")]
    mount_path: String,
    #[arg(long = "env", short = 'e')]
    env: Vec<String>,
    #[arg(long, value_enum, default_value_t = BackendArg::Auto)]
    backend: BackendArg,
    #[arg(long)]
    install_image: Option<String>,
    #[arg(long)]
    install_script: Option<PathBuf>,
    #[arg(long, default_value = "sh")]
    install_entrypoint: String,
    #[arg(long, default_value_t = 900)]
    install_timeout: u64,
    #[arg(long, default_value = "SIGTERM")]
    stop_signal: String,
    #[arg(long)]
    stop_command: Option<String>,
    #[arg(long, default_value_t = 30)]
    stop_timeout: u64,
    #[arg(last = true)]
    cmd: Vec<String>,
}

#[derive(Parser)]
struct SetArgs {
    id: String,
    #[arg(long)]
    cpu: Option<f64>,
    #[arg(long)]
    memory: Option<String>,
    #[arg(long)]
    disk: Option<String>,
    #[arg(long)]
    inodes: Option<u64>,
    #[arg(long)]
    pids: Option<i64>,
    #[arg(long)]
    nofile: Option<u64>,
    #[arg(long)]
    tmp: Option<String>,
    #[arg(long)]
    log: Option<String>,
    #[arg(long)]
    io_read: Option<String>,
    #[arg(long)]
    io_write: Option<String>,
    #[arg(long)]
    iops_read: Option<u64>,
    #[arg(long)]
    iops_write: Option<u64>,
    #[arg(long)]
    net_in: Option<String>,
    #[arg(long)]
    net_out: Option<String>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("__fs") {
        std::process::exit(fsops::main(args[2..].to_vec()));
    }
    let cli = Cli::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    if let Err(e) = rt.block_on(run(cli)) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn opt_size(s: &Option<String>) -> Result<Option<u64>> {
    s.as_deref().map(size::parse).transpose()
}

fn default_inodes(disk: u64) -> u64 {
    (disk / 16384).max(4096)
}

async fn run(cli: Cli) -> Result<()> {
    let layout = Layout::new(&cli.root);
    match cli.cmd {
        Cmd::Check => {
            let mut failed = false;
            for ch in host::run(&layout).await? {
                let tag = match ch.level {
                    host::Level::Ok => "  ok ",
                    host::Level::Warn => "warn ",
                    host::Level::Fail => {
                        failed = true;
                        "FAIL "
                    }
                };
                println!("{tag} {:<12} {}", ch.name, ch.detail);
            }
            if failed {
                std::process::exit(2);
            }
        }
        Cmd::Create(a) => create(&layout, *a).await?,
        Cmd::Start { id } => {
            let _g = layout.lock(&id)?;
            let mut s = layout.load(&id)?;
            server::start(&layout, &docker::connect()?, &mut s).await?;
            println!("started {id}");
        }
        Cmd::Stop { id, timeout } => {
            let _g = layout.lock(&id)?;
            let mut s = layout.load(&id)?;
            server::stop(&layout, &docker::connect()?, &mut s, timeout).await?;
            println!("stopped {id}");
        }
        Cmd::Restart { id } => {
            let _g = layout.lock(&id)?;
            let mut s = layout.load(&id)?;
            let d = docker::connect()?;
            server::stop(&layout, &d, &mut s, None).await?;
            server::start(&layout, &d, &mut s).await?;
            println!("restarted {id}");
        }
        Cmd::Kill { id } => {
            let _g = layout.lock(&id)?;
            let mut s = layout.load(&id)?;
            server::kill(&layout, &docker::connect()?, &mut s).await?;
            println!("killed {id}");
        }
        Cmd::Install { id } => {
            let _g = layout.lock(&id)?;
            let mut s = layout.load(&id)?;
            server::install(&layout, &docker::connect()?, &mut s).await?;
            println!("installed {id} (log: {})", layout.install_log(&id).display());
        }
        Cmd::Set(a) => {
            let _g = layout.lock(&a.id)?;
            let mut s = layout.load(&a.id)?;
            let mut l = s.spec.limits.clone();
            if let Some(v) = a.cpu {
                l.cpu = v;
            }
            if let Some(v) = opt_size(&a.memory)? {
                l.memory = v;
            }
            if let Some(v) = opt_size(&a.disk)? {
                if a.inodes.is_none() && l.inodes == default_inodes(l.disk) {
                    l.inodes = default_inodes(v);
                }
                l.disk = v;
            }
            if let Some(v) = a.inodes {
                l.inodes = v;
            }
            if let Some(v) = a.pids {
                l.pids = v;
            }
            if let Some(v) = a.nofile {
                l.nofile = v;
            }
            if let Some(v) = opt_size(&a.tmp)? {
                l.tmp = v;
            }
            if let Some(v) = opt_size(&a.log)? {
                l.log = v;
            }
            if let Some(v) = opt_size(&a.io_read)? {
                l.io_read_bps = (v > 0).then_some(v);
            }
            if let Some(v) = opt_size(&a.io_write)? {
                l.io_write_bps = (v > 0).then_some(v);
            }
            if let Some(v) = a.iops_read {
                l.io_read_iops = (v > 0).then_some(v);
            }
            if let Some(v) = a.iops_write {
                l.io_write_iops = (v > 0).then_some(v);
            }
            if let Some(v) = opt_size(&a.net_in)? {
                l.net_in_bps = (v > 0).then_some(v);
            }
            if let Some(v) = opt_size(&a.net_out)? {
                l.net_out_bps = (v > 0).then_some(v);
            }
            validate(&l)?;
            let notes = server::set_limits(&layout, &docker::connect()?, &mut s, l).await?;
            println!("updated {}{}", a.id, if notes.is_empty() { String::new() } else { format!(": {}", notes.join(", ")) });
        }
        Cmd::Rm { id } => {
            let _g = layout.lock(&id)?;
            let s = layout.load(&id)?;
            server::destroy(&layout, &docker::connect()?, &s).await?;
            let (cfg, _) = config::load_or_create(&layout.root)?;
            backups::Store { layout: &layout, cfg: &cfg }.purge(&id).await?;
            println!("removed {id}");
        }
        Cmd::Status { id } => status(&layout, &id).await?,
        Cmd::Backup { id, name, ignore } => {
            let s = layout.load(&id)?;
            let (cfg, _) = config::load_or_create(&layout.root)?;
            let store = backups::Store { layout: &layout, cfg: &cfg };
            let (b, _) = store.begin(&s, name, ignore, false, false).map_err(|(_, m)| anyhow::anyhow!(m))?;
            store.update(&id, &b)?;
            let done = store.run(&s, b).await?;
            match done.status {
                backups::Status::Ok => println!("backup {} of {id}: {} ({})", done.id, size::human(done.size), done.storage),
                _ => bail!("backup failed: {}", done.error.unwrap_or_default()),
            }
        }
        Cmd::Backups { id } => {
            let (cfg, _) = config::load_or_create(&layout.root)?;
            let list = backups::Store { layout: &layout, cfg: &cfg }.list(&id);
            for b in list {
                println!("{:<20} {:<9} {:>10} {:<6} {}{}", b.id, format!("{:?}", b.status).to_lowercase(), size::human(b.size), b.storage, b.name, if b.locked { " (locked)" } else { "" });
            }
        }
        Cmd::Restore { id, backup, truncate } => {
            let _g = layout.lock(&id)?;
            let s = layout.load(&id)?;
            if server::is_running(&docker::connect()?, &id).await? {
                bail!("stop {id} before restoring");
            }
            layout.ensure_mounted(&s)?;
            let (cfg, _) = config::load_or_create(&layout.root)?;
            let store = backups::Store { layout: &layout, cfg: &cfg };
            let b = store.get(&id, &backup).ok_or_else(|| anyhow::anyhow!("backup {backup} not found"))?;
            let v = store.restore(&s, &b, truncate).await?;
            println!("restored {} entries from {backup} into {id}", v["restored"]);
        }
        Cmd::List => {
            let d = docker::connect()?;
            for s in layout.load_all()? {
                let u = layout.usage(&s).ok();
                let st = docker::state(&d, &docker::container_name(&s.spec.id)).await.ok().flatten().map(|x| x.status).unwrap_or_else(|| "none".into());
                println!("{:<24} {:<9} {:<8} {:>22}  {}", s.spec.id, st, format!("{:?}", s.backend).to_lowercase(), u.map(|u| format!("{} / {}", size::human(u.used), size::human(u.limit))).unwrap_or_default(), s.spec.image);
            }
        }
        Cmd::Path { id } => println!("{}", layout.load(&id)?.data_dir),
        Cmd::Wait { id, timeout } => {
            layout.load(&id)?;
            let d = docker::connect()?;
            let until = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
            loop {
                match docker::state(&d, &docker::container_name(&id)).await? {
                    Some(st) if st.status != "running" && st.status != "created" && st.status != "restarting" => {
                        println!("exited {} oom={}", st.exit_code, st.oom_killed);
                        break;
                    }
                    None => bail!("no container for {id}"),
                    _ if std::time::Instant::now() >= until => {
                        println!("timeout");
                        break;
                    }
                    _ => tokio::time::sleep(std::time::Duration::from_millis(250)).await,
                }
            }
        }
        Cmd::Logs { id, tail } => {
            layout.load(&id)?;
            print!("{}", docker::logs(&docker::connect()?, &docker::container_name(&id), tail).await?);
        }
        Cmd::Send { id, line } => {
            layout.load(&id)?;
            let d = docker::connect()?;
            if !server::is_running(&d, &id).await? {
                bail!("{id} is not running");
            }
            docker::send(&d, &docker::container_name(&id), &line.join(" ")).await?;
        }
        Cmd::Console { id } => console(&layout, &id).await?,
        Cmd::Daemon(a) => {
            let DaemonArgs { once, max_crashes, crash_window, listen, no_api, webhook_url, sftp_listen, no_sftp, sftp_auth_url, no_proxy, proxy_http, proxy_https, acme_email, acme_directory, acme_ca, port_range, api_domain } = *a;
            layout.ensure()?;
            let api = if once || no_api {
                None
            } else {
                let (mut cfg, fresh) = config::load_or_create(&layout.root)?;
                if fresh {
                    println!("generated node token in {}; show it with `moat token`", layout.root.join("config.json").display());
                }
                if let Some(l) = listen {
                    cfg.listen = l;
                }
                if webhook_url.is_some() {
                    cfg.webhook_url = webhook_url;
                }
                if let Some(l) = sftp_listen {
                    cfg.sftp_listen = l;
                }
                if sftp_auth_url.is_some() {
                    cfg.sftp_auth_url = sftp_auth_url;
                }
                for (dst, v) in [(&mut cfg.proxy_http, proxy_http), (&mut cfg.proxy_https, proxy_https), (&mut cfg.acme_directory, acme_directory), (&mut cfg.port_range, port_range)] {
                    if let Some(v) = v {
                        *dst = v;
                    }
                }
                if acme_email.is_some() {
                    cfg.acme_email = acme_email;
                }
                if acme_ca.is_some() {
                    cfg.acme_ca = acme_ca;
                }
                if let Some(d) = api_domain {
                    cfg.api_domain = Some(d.trim().trim_end_matches('.').to_ascii_lowercase()).filter(|d| !d.is_empty());
                }
                check_config(&cfg)?;
                if cfg.api_domain.is_some() && no_proxy {
                    bail!("api_domain needs the proxy; drop --no-proxy");
                }
                Some(daemon::ApiOpts { cfg, sftp: !no_sftp, proxy: !no_proxy })
            };
            daemon::run(layout, once, daemon::Policy { max_crashes, window: crash_window }, api).await?;
        }
        Cmd::Config { key, value, unset } => {
            let change = match (&key, &value, unset) {
                (Some(k), None, true) => Some((k.as_str(), None)),
                (Some(k), Some(v), false) => Some((k.as_str(), Some(v.as_str()))),
                (_, None, false) => None,
                _ => bail!("usage: moat config [KEY [VALUE]] | moat config KEY --unset"),
            };
            let (old, _) = config::load_or_create(&layout.root)?;
            let cfg = match change {
                Some((k, v)) => {
                    let new = config::set(&layout.root, k, v)?;
                    if let Err(e) = check_config(&new) {
                        config::save(&layout.root, &old)?;
                        return Err(e);
                    }
                    new
                }
                None => old,
            };
            let mut shown = serde_json::to_value(&cfg)?;
            shown["token"] = serde_json::json!("<hidden, see `moat token`>");
            match key {
                Some(k) => println!("{}", serde_json::to_string_pretty(&shown[&k])?),
                None => println!("{}", serde_json::to_string_pretty(&shown)?),
            }
            if value.is_some() || unset {
                eprintln!("saved; restart the daemon to apply (systemctl restart moat)");
            }
        }
        Cmd::Token { server, scopes, ttl, rotate } => {
            let (mut cfg, _) = config::load_or_create(&layout.root)?;
            if rotate {
                cfg.token = config::random_hex(32)?;
                config::save(&layout.root, &cfg)?;
                eprintln!("node token rotated; restart the daemon and update your panel");
            }
            match server {
                None => println!("{}", cfg.token),
                Some(id) => {
                    layout.load(&id)?;
                    let scopes = scopes.unwrap_or_else(|| auth::SCOPES.iter().map(|s| s.to_string()).collect());
                    if let Some(bad) = scopes.iter().find(|s| !auth::SCOPES.contains(&s.as_str())) {
                        bail!("unknown scope {bad}; allowed: {}", auth::SCOPES.join(", "));
                    }
                    let iat = spec::now();
                    println!("{}", auth::issue(&cfg.token, &auth::Claims { sub: id, scopes, iat, exp: iat + ttl })?);
                }
            }
        }
    }
    Ok(())
}

fn check_config(cfg: &config::Config) -> Result<()> {
    if let Some(d) = &cfg.api_domain
        && !spec::valid_domain(d)
    {
        bail!("invalid api_domain {d}");
    }
    net::range(cfg)?;
    Ok(())
}

async fn status(layout: &Layout, id: &str) -> Result<()> {
    let s = layout.load(id)?;
    let st = docker::state(&docker::connect()?, &docker::container_name(id)).await?;
    let u = layout.usage(&s)?;
    let l = &s.spec.limits;
    println!("id          {}", s.spec.id);
    println!("image       {}", s.spec.image);
    match st {
        Some(st) => {
            println!("state       {} (exit {}{})", st.status, st.exit_code, if st.oom_killed { ", OOM killed" } else { "" });
            if let Some(cg) = docker::cgroup_of(st.pid) {
                println!("cgroup      {cg}");
            }
        }
        None => println!("state       no container"),
    }
    println!("desired     {:?}{}", s.desired, if s.crashed { " (crashed, auto-restart stopped)" } else { "" });
    println!("installed   {}", s.installed);
    println!("crashes     {}", s.crashes.len());
    println!("backend     {:?}", s.backend);
    println!("disk        {} / {}", size::human(u.used), size::human(u.limit));
    println!("inodes      {} / {}", u.inodes_used, u.inodes_limit);
    println!("cpu         {} cores", l.cpu);
    println!("memory      {} (no swap)", size::human(l.memory));
    println!("pids        {}", l.pids);
    println!("tmp         {}", size::human(l.tmp));
    println!("log         {}", size::human(l.log));
    println!("io device   {}", s.io_device.as_deref().unwrap_or("none"));
    println!("data        {}", s.data_dir);
    Ok(())
}

async fn console(layout: &Layout, id: &str) -> Result<()> {
    use futures_util::StreamExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    layout.load(id)?;
    let d = docker::connect()?;
    let mut a = docker::attach(&d, &docker::container_name(id)).await?;
    let mut stdin = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    loop {
        tokio::select! {
            chunk = a.output.next() => match chunk {
                Some(Ok(c)) => {
                    out.write_all(&c.into_bytes()).await?;
                    out.flush().await?;
                }
                _ => break,
            },
            line = stdin.next_line() => match line? {
                Some(l) => {
                    a.input.write_all(format!("{l}\n").as_bytes()).await?;
                    a.input.flush().await?;
                }
                None => break,
            },
        }
    }
    Ok(())
}

fn parse_port(s: &str) -> Result<net::PortIn> {
    let (rest, protocol) = match s.rsplit_once('/') {
        Some((r, "tcp")) => (r, Some(spec::Protocol::Tcp)),
        Some((r, "udp")) => (r, Some(spec::Protocol::Udp)),
        Some((_, p)) => bail!("unknown protocol {p} in --port {s}"),
        None => (s, None),
    };
    let num = |v: &str| -> Result<Option<u16>> { if v.is_empty() || v == "auto" { Ok(None) } else { Ok(Some(v.parse().with_context(|| format!("bad port in {s}"))?)) } };
    let (host, container) = match rest.split_once(':') {
        Some((h, c)) => (num(h)?, num(c)?),
        None => (num(rest)?, None),
    };
    Ok(net::PortIn { host, container, protocol, ip: None })
}

fn validate(l: &Limits) -> Result<()> {
    if l.cpu <= 0.0 {
        bail!("cpu must be greater than 0");
    }
    if l.disk < 16 << 20 {
        bail!("disk must be at least 16M");
    }
    if l.memory < 6 << 20 {
        bail!("memory must be at least 6M");
    }
    if l.pids < 8 {
        bail!("pids must be at least 8");
    }
    if l.backups > 1000 {
        bail!("backups must be at most 1000");
    }
    Ok(())
}

async fn create(layout: &Layout, a: CreateArgs) -> Result<()> {
    if !spec::valid_id(&a.id) {
        bail!("invalid id: use letters, digits, '-' and '_' (max 64)");
    }
    if layout.state_file(&a.id).exists() {
        bail!("server {} already exists", a.id);
    }
    let disk = size::parse(&a.disk)?;
    let mut env = BTreeMap::new();
    for e in &a.env {
        let (k, v) = e.split_once('=').ok_or_else(|| anyhow::anyhow!("--env expects KEY=VALUE"))?;
        env.insert(k.to_string(), v.to_string());
    }
    let install = match (a.install_image, a.install_script) {
        (Some(image), Some(p)) => Some(Install { image, entrypoint: a.install_entrypoint, script: std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?, timeout: a.install_timeout }),
        (None, None) => None,
        _ => bail!("--install-image and --install-script go together"),
    };
    let limits = Limits {
        cpu: a.cpu,
        memory: size::parse(&a.memory)?,
        disk,
        inodes: a.inodes.unwrap_or(default_inodes(disk)),
        pids: a.pids,
        nofile: a.nofile,
        tmp: size::parse(&a.tmp)?,
        log: size::parse(&a.log)?,
        io_read_bps: opt_size(&a.io_read)?,
        io_write_bps: opt_size(&a.io_write)?,
        io_read_iops: a.iops_read,
        io_write_iops: a.iops_write,
        net_in_bps: opt_size(&a.net_in)?.filter(|v| *v > 0),
        net_out_bps: opt_size(&a.net_out)?.filter(|v| *v > 0),
        backups: 3,
        backup_space: None,
    };
    validate(&limits)?;
    let want = a.ports.iter().map(|p| parse_port(p)).collect::<Result<Vec<_>>>()?;
    let (cfg, _) = config::load_or_create(&layout.root)?;
    let ports = net::allocate(layout, &cfg, &a.id, &want).map_err(|e| anyhow::anyhow!(e))?;
    let spec = Spec { id: a.id.clone(), image: a.image, cmd: a.cmd, env, user: a.user, mount_path: a.mount_path, limits, install, stop: Stop { signal: a.stop_signal, command: a.stop_command, timeout: a.stop_timeout }, ports, sites: Vec::new() };
    spec.uid_gid()?;
    layout.ensure()?;
    let backend = match a.backend {
        BackendArg::Project => Backend::Project,
        BackendArg::Loop => Backend::Loop,
        BackendArg::Auto => layout.detect_backend().ok_or_else(|| anyhow::anyhow!("no kernel-enforced disk quota available; run `moat check`"))?,
    };
    let _g = layout.lock(&spec.id)?;
    let d = docker::connect()?;
    let mut s = server::create(layout, &d, &spec, backend).await?;
    let r = async {
        if s.spec.install.is_some() {
            server::install(layout, &d, &mut s).await?;
        }
        server::ensure_container(layout, &d, &mut s).await
    }
    .await;
    if let Err(e) = r {
        let _ = server::destroy(layout, &d, &s).await;
        return Err(e);
    }
    println!("created {} ({:?} quota, {} disk, data at {})", spec.id, backend, size::human(disk), s.data_dir);
    Ok(())
}
