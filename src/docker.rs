use crate::spec::Server;
use anyhow::{Context, Result};
use bollard::Docker;
use bollard::models::{ContainerCreateBody, HostConfig, HostConfigLogConfig, ResourcesUlimits, ThrottleDevice};
use bollard::query_parameters::{CreateContainerOptionsBuilder, CreateImageOptionsBuilder, KillContainerOptionsBuilder, RemoveContainerOptionsBuilder, StopContainerOptionsBuilder};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::Path;

pub const LABEL: &str = "dev.moat.server";
pub const CONFIG_LABEL: &str = "dev.moat.config";
pub const INSTALL_LABEL: &str = "dev.moat.install";

pub fn connect() -> Result<Docker> {
    Docker::connect_with_local_defaults().context("connect to the Docker daemon")
}

pub fn container_name(id: &str) -> String {
    format!("moat-{id}")
}

pub fn install_name(id: &str) -> String {
    format!("moat-{id}-install")
}

fn missing(e: &bollard::errors::Error) -> bool {
    matches!(e, bollard::errors::Error::DockerResponseServerError { status_code: 404, .. })
}

pub async fn pull(d: &Docker, image: &str) -> Result<()> {
    if d.inspect_image(image, None::<bollard::query_parameters::InspectImageOptions>).await.is_ok() {
        return Ok(());
    }
    let image = if image.rsplit('/').next().is_some_and(|last| last.contains(':') || last.contains('@')) { image.to_string() } else { format!("{image}:latest") };
    let mut s = d.create_image(Some(CreateImageOptionsBuilder::new().from_image(&image).build()), None, None);
    while let Some(r) = s.next().await {
        r.with_context(|| format!("pull {image}"))?;
    }
    Ok(())
}

pub fn host_config(s: &Server, image_volumes: &[String]) -> Result<HostConfig> {
    let data = Path::new(&s.data_dir);
    let mut binds = vec![format!("{}:{}:rw,rprivate", s.data_dir, s.spec.mount_path)];
    let (uid, gid) = s.spec.uid_gid()?;
    for v in image_volumes {
        if v == &s.spec.mount_path || v.starts_with(&format!("{}/", s.spec.mount_path)) {
            continue;
        }
        let name: String = v.trim_matches('/').chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        let host = data.join(".volumes").join(if name.is_empty() { "root".into() } else { name });
        std::fs::create_dir_all(&host)?;
        crate::sys::chown(&data.join(".volumes"), uid, gid)?;
        crate::sys::chown(&host, uid, gid)?;
        binds.push(format!("{}:{}:rw,rprivate", host.display(), v));
    }
    Ok(HostConfig { binds: Some(binds), ..isolation(s) })
}

fn throttle(s: &Server, rate: Option<u64>) -> Option<Vec<ThrottleDevice>> {
    let (dev, rate) = (s.io_device.as_ref()?, rate?);
    Some(vec![ThrottleDevice { path: Some(dev.clone()), rate: Some(rate as i64) }])
}

fn isolation(s: &Server) -> HostConfig {
    let l = &s.spec.limits;
    let mut tmpfs = HashMap::new();
    tmpfs.insert("/tmp".to_string(), format!("rw,nosuid,nodev,size={},mode=1777", l.tmp));
    HostConfig {
        readonly_rootfs: Some(true),
        tmpfs: Some(tmpfs),
        shm_size: Some((l.tmp / 2).max(1 << 20) as i64),
        nano_cpus: Some((l.cpu * 1e9) as i64),
        memory: Some(l.memory as i64),
        memory_swap: Some(l.memory as i64),
        memory_reservation: Some((l.memory / 2) as i64),
        oom_score_adj: Some(500),
        pids_limit: Some(l.pids),
        ulimits: Some(vec![ResourcesUlimits { name: Some("nofile".into()), soft: Some(l.nofile as i64), hard: Some(l.nofile as i64) }]),
        blkio_device_read_bps: throttle(s, l.io_read_bps),
        blkio_device_write_bps: throttle(s, l.io_write_bps),
        blkio_device_read_iops: throttle(s, l.io_read_iops),
        blkio_device_write_iops: throttle(s, l.io_write_iops),
        log_config: Some(HostConfigLogConfig { typ: Some("local".into()), config: Some(HashMap::from([("max-size".to_string(), l.log.to_string()), ("max-file".to_string(), "1".to_string()), ("compress".to_string(), "false".to_string())])) }),
        cap_drop: Some(vec!["ALL".into()]),
        security_opt: Some(vec!["no-new-privileges:true".into()]),
        init: Some(true),
        privileged: Some(false),
        network_mode: Some(crate::net::NETWORK.into()),
        ..Default::default()
    }
}

pub async fn update_resources(d: &Docker, s: &Server) -> Result<()> {
    let h = isolation(s);
    let body = bollard::models::ContainerUpdateBody {
        nano_cpus: h.nano_cpus,
        memory: h.memory,
        memory_swap: h.memory_swap,
        memory_reservation: h.memory_reservation,
        pids_limit: h.pids_limit,
        blkio_device_read_bps: Some(h.blkio_device_read_bps.unwrap_or_default()),
        blkio_device_write_bps: Some(h.blkio_device_write_bps.unwrap_or_default()),
        blkio_device_read_iops: Some(h.blkio_device_read_iops.unwrap_or_default()),
        blkio_device_write_iops: Some(h.blkio_device_write_iops.unwrap_or_default()),
        ..Default::default()
    };
    d.update_container(&container_name(&s.spec.id), body).await.context("update container resources")
}

pub async fn config_label(d: &Docker, name: &str) -> Result<Option<String>> {
    match d.inspect_container(name, None).await {
        Ok(r) => Ok(Some(r.config.and_then(|c| c.labels).and_then(|l| l.get(CONFIG_LABEL).cloned()).unwrap_or_default())),
        Err(e) if missing(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub async fn run_install(d: &Docker, s: &Server, script_dir: &Path, timeout: u64) -> Result<(i64, String)> {
    let inst = s.spec.install.as_ref().ok_or_else(|| anyhow::anyhow!("server has no install script"))?;
    pull(d, &inst.image).await?;
    let name = install_name(&s.spec.id);
    remove(d, &name).await?;
    let mut env: Vec<String> = s.spec.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    env.push("HOME=/tmp".into());
    env.push(format!("SERVER_MEMORY={}", s.spec.limits.memory >> 20));
    crate::net::ensure_network(d).await?;
    let mut h = isolation(s);
    h.binds = Some(vec![format!("{}:/mnt/server:rw,rprivate", s.data_dir), format!("{}:/mnt/install:ro,rprivate", script_dir.display())]);
    h.init = Some(true);
    let body = ContainerCreateBody {
        image: Some(inst.image.clone()),
        entrypoint: Some(vec![inst.entrypoint.clone()]),
        cmd: Some(vec!["/mnt/install/install.sh".into()]),
        env: Some(env),
        user: Some(s.spec.user.clone()),
        working_dir: Some("/mnt/server".into()),
        labels: Some(HashMap::from([(INSTALL_LABEL.to_string(), s.spec.id.clone())])),
        host_config: Some(h),
        ..Default::default()
    };
    d.create_container(Some(CreateContainerOptionsBuilder::new().name(&name).build()), body).await.context("create install container")?;
    start(d, &name).await?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let code = loop {
        match state(d, &name).await? {
            Some(st) if st.status == "exited" || st.status == "dead" => break st.exit_code,
            None => anyhow::bail!("install container disappeared"),
            _ if std::time::Instant::now() >= until => {
                let _ = kill(d, &name).await;
                break -1;
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(300)).await,
        }
    };
    let out = logs(d, &name, 2000).await.unwrap_or_default();
    remove(d, &name).await?;
    Ok((code, out))
}

pub async fn send(d: &Docker, name: &str, line: &str) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let opts = bollard::query_parameters::AttachContainerOptionsBuilder::new().stdin(true).stream(true).build();
    let mut a = d.attach_container(name, Some(opts)).await.context("attach to container")?;
    a.input.write_all(format!("{line}\n").as_bytes()).await?;
    a.input.flush().await?;
    Ok(())
}

pub async fn attach(d: &Docker, name: &str) -> Result<bollard::container::AttachContainerResults> {
    let opts = bollard::query_parameters::AttachContainerOptionsBuilder::new().stdin(true).stdout(true).stderr(true).stream(true).logs(true).build();
    d.attach_container(name, Some(opts)).await.context("attach to container")
}

pub struct ContainerEvent {
    pub action: String,
    pub server: String,
    pub exit_code: i64,
}

pub fn server_events(d: &Docker) -> impl futures_util::Stream<Item = Result<ContainerEvent, bollard::errors::Error>> + '_ {
    let filters = HashMap::from([("type".to_string(), vec!["container".to_string()]), ("event".to_string(), vec!["start".to_string(), "die".to_string(), "oom".to_string()]), ("label".to_string(), vec![LABEL.to_string()])]);
    d.events(Some(bollard::query_parameters::EventsOptionsBuilder::new().filters(&filters).build())).map(|r| {
        r.map(|m| {
            let attrs = m.actor.and_then(|a| a.attributes).unwrap_or_default();
            ContainerEvent { action: m.action.unwrap_or_default(), server: attrs.get(LABEL).cloned().unwrap_or_default(), exit_code: attrs.get("exitCode").and_then(|c| c.parse().ok()).unwrap_or_default() }
        })
    })
}

pub async fn create(d: &Docker, s: &Server) -> Result<String> {
    pull(d, &s.spec.image).await?;
    let image_volumes: Vec<String> = d.inspect_image(&s.spec.image, None::<bollard::query_parameters::InspectImageOptions>).await?.config.and_then(|c| c.volumes).unwrap_or_default();
    crate::net::ensure_network(d).await?;
    let mut env: Vec<String> = s.spec.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    if let Some(p) = s.spec.ports.first()
        && !s.spec.env.contains_key("SERVER_PORT")
    {
        env.push(format!("SERVER_PORT={}", p.container));
    }
    let (exposed, port_bindings) = crate::net::bindings(s);
    let mut host = host_config(s, &image_volumes)?;
    host.port_bindings = Some(port_bindings);
    let body = ContainerCreateBody {
        image: Some(s.spec.image.clone()),
        cmd: (!s.spec.cmd.is_empty()).then(|| s.spec.cmd.clone()),
        env: Some(env),
        user: Some(s.spec.user.clone()),
        working_dir: Some(s.spec.mount_path.clone()),
        hostname: Some(s.spec.id.clone()),
        labels: Some(HashMap::from([(LABEL.to_string(), s.spec.id.clone()), (CONFIG_LABEL.to_string(), s.config_hash())])),
        open_stdin: Some(true),
        attach_stdin: Some(true),
        stdin_once: Some(false),
        exposed_ports: Some(exposed),
        host_config: Some(host),
        ..Default::default()
    };
    let r = d.create_container(Some(CreateContainerOptionsBuilder::new().name(&container_name(&s.spec.id)).build()), body).await.context("create container")?;
    Ok(r.id)
}

pub async fn start(d: &Docker, id: &str) -> Result<()> {
    d.start_container(id, None).await.context("start container")?;
    Ok(())
}

pub async fn stop(d: &Docker, id: &str, signal: &str, timeout: i32) -> Result<()> {
    d.stop_container(id, Some(StopContainerOptionsBuilder::new().signal(signal).t(timeout).build())).await.context("stop container")?;
    Ok(())
}

pub async fn kill(d: &Docker, id: &str) -> Result<()> {
    d.kill_container(id, Some(KillContainerOptionsBuilder::new().signal("SIGKILL").build())).await.context("kill container")
}

pub async fn remove(d: &Docker, id: &str) -> Result<()> {
    match d.remove_container(id, Some(RemoveContainerOptionsBuilder::new().force(true).v(true).build())).await {
        Ok(()) => Ok(()),
        Err(e) if missing(&e) => Ok(()),
        Err(e) => Err(e).context("remove container"),
    }
}

pub struct State {
    pub status: String,
    pub exit_code: i64,
    pub oom_killed: bool,
    pub pid: i64,
    pub started_at: Option<String>,
}

pub async fn state(d: &Docker, id: &str) -> Result<Option<State>> {
    match d.inspect_container(id, None).await {
        Ok(r) => {
            let st = r.state.unwrap_or_default();
            Ok(Some(State { status: st.status.map(|s| s.to_string()).unwrap_or_default(), exit_code: st.exit_code.unwrap_or_default(), oom_killed: st.oom_killed.unwrap_or_default(), pid: st.pid.unwrap_or_default(), started_at: st.started_at }))
        }
        Err(e) if missing(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub async fn ip_of(d: &Docker, id: &str) -> Option<String> {
    let c = d.inspect_container(&container_name(id), None::<bollard::query_parameters::InspectContainerOptions>).await.ok()?;
    if !c.state.as_ref().and_then(|s| s.running).unwrap_or(false) {
        return None;
    }
    c.network_settings?.networks?.get(crate::net::NETWORK)?.ip_address.clone().filter(|ip| !ip.is_empty())
}

pub fn cgroup_of(pid: i64) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let raw = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let rel = raw.lines().find_map(|l| l.strip_prefix("0::"))?;
    Some(format!("/sys/fs/cgroup{rel}"))
}

pub fn follow(d: &Docker, id: &str, since: Option<u64>) -> impl futures_util::Stream<Item = Result<String, bollard::errors::Error>> + use<> {
    let b = bollard::query_parameters::LogsOptionsBuilder::new().stdout(true).stderr(true).follow(true);
    let opts = match since {
        Some(t) => b.since(t as i32).build(),
        None => b.tail("100").build(),
    };
    d.logs(id, Some(opts)).map(|r| r.map(|c| c.to_string()))
}

pub async fn logs(d: &Docker, id: &str, tail: usize) -> Result<String> {
    let opts = bollard::query_parameters::LogsOptionsBuilder::new().stdout(true).stderr(true).tail(&tail.to_string()).build();
    let mut s = d.logs(id, Some(opts));
    let mut out = String::new();
    while let Some(chunk) = s.next().await {
        out.push_str(&chunk?.to_string());
    }
    Ok(out)
}
