mod docker;
mod host;
mod size;
mod spec;
mod storage;
mod sys;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use spec::{Backend, Limits, Spec};
use std::collections::BTreeMap;
use std::path::PathBuf;
use storage::Layout;

#[derive(Parser)]
#[command(name = "moat", version, about = "Docker containers with limits the kernel actually enforces")]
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
        #[arg(long, default_value_t = 10)]
        timeout: i32,
    },
    Kill { id: String },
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
    #[arg(long, default_value = "1000:1000")]
    user: String,
    #[arg(long, default_value = "/home/container")]
    mount_path: String,
    #[arg(long = "env", short = 'e')]
    env: Vec<String>,
    #[arg(long, value_enum, default_value_t = BackendArg::Auto)]
    backend: BackendArg,
    #[arg(last = true)]
    cmd: Vec<String>,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli).await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    let layout = Layout::new(&cli.root);
    match cli.cmd {
        Cmd::Check => {
            let checks = host::run(&layout).await?;
            let mut failed = false;
            for ch in &checks {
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
            let s = layout.load(&id)?;
            layout.ensure_mounted(&s)?;
            docker::start(&docker::connect()?, &docker::container_name(&id)).await?;
            println!("started {id}");
        }
        Cmd::Stop { id, timeout } => {
            layout.load(&id)?;
            docker::stop(&docker::connect()?, &docker::container_name(&id), timeout).await?;
            println!("stopped {id}");
        }
        Cmd::Kill { id } => {
            layout.load(&id)?;
            docker::kill(&docker::connect()?, &docker::container_name(&id)).await?;
            println!("killed {id}");
        }
        Cmd::Rm { id } => {
            let s = layout.load(&id)?;
            docker::remove(&docker::connect()?, &docker::container_name(&id)).await?;
            layout.destroy(&s)?;
            println!("removed {id}");
        }
        Cmd::Status { id } => {
            let s = layout.load(&id)?;
            let st = docker::state(&docker::connect()?, &docker::container_name(&id)).await?;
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
        }
        Cmd::List => {
            for s in layout.load_all()? {
                let u = layout.usage(&s).ok();
                println!("{:<24} {:<8} {:>22}  {}", s.spec.id, format!("{:?}", s.backend).to_lowercase(), u.map(|u| format!("{} / {}", size::human(u.used), size::human(u.limit))).unwrap_or_default(), s.spec.image);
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
    if a.cpu <= 0.0 {
        bail!("--cpu must be greater than 0");
    }
    let disk = size::parse(&a.disk)?;
    if disk < 16 << 20 {
        bail!("--disk must be at least 16M");
    }
    let mut env = BTreeMap::new();
    for e in &a.env {
        let (k, v) = e.split_once('=').ok_or_else(|| anyhow::anyhow!("--env expects KEY=VALUE"))?;
        env.insert(k.to_string(), v.to_string());
    }
    let opt = |s: &Option<String>| s.as_deref().map(size::parse).transpose();
    let spec = Spec {
        id: a.id.clone(),
        image: a.image,
        cmd: a.cmd,
        env,
        user: a.user,
        mount_path: a.mount_path,
        limits: Limits {
            cpu: a.cpu,
            memory: size::parse(&a.memory)?,
            disk,
            inodes: a.inodes.unwrap_or((disk / 16384).max(4096)),
            pids: a.pids,
            nofile: a.nofile,
            tmp: size::parse(&a.tmp)?,
            log: size::parse(&a.log)?,
            io_read_bps: opt(&a.io_read)?,
            io_write_bps: opt(&a.io_write)?,
            io_read_iops: a.iops_read,
            io_write_iops: a.iops_write,
        },
    };
    spec.uid_gid()?;
    layout.ensure()?;
    let backend = match a.backend {
        BackendArg::Project => Backend::Project,
        BackendArg::Loop => Backend::Loop,
        BackendArg::Auto => layout.detect_backend().ok_or_else(|| anyhow::anyhow!("no kernel-enforced disk quota available; run `moat check`"))?,
    };
    let d = docker::connect()?;
    let mut server = layout.provision(&spec, backend)?;
    match docker::create(&d, &server).await {
        Ok(cid) => {
            server.container_id = Some(cid);
            layout.save(&server)?;
        }
        Err(e) => {
            let _ = layout.destroy(&server);
            return Err(e);
        }
    }
    println!("created {} ({:?} quota, {} disk, data at {})", spec.id, backend, size::human(disk), server.data_dir);
    Ok(())
}
