use crate::spec::Server;
use anyhow::{Context, Result};
use bollard::Docker;
use bollard::models::{ContainerCreateBody, HostConfig, HostConfigLogConfig, ResourcesUlimits, ThrottleDevice};
use bollard::query_parameters::{CreateContainerOptionsBuilder, CreateImageOptionsBuilder, KillContainerOptionsBuilder, RemoveContainerOptionsBuilder, StopContainerOptionsBuilder};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::Path;

pub const LABEL: &str = "dev.moat.server";

pub fn connect() -> Result<Docker> {
    Docker::connect_with_local_defaults().context("connect to the Docker daemon")
}

pub fn container_name(id: &str) -> String {
    format!("moat-{id}")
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
    let l = &s.spec.limits;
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
    let throttle = |rate: Option<u64>| -> Option<Vec<ThrottleDevice>> {
        let (dev, rate) = (s.io_device.as_ref()?, rate?);
        Some(vec![ThrottleDevice { path: Some(dev.clone()), rate: Some(rate as i64) }])
    };
    let mut tmpfs = HashMap::new();
    tmpfs.insert("/tmp".to_string(), format!("rw,nosuid,nodev,size={},mode=1777", l.tmp));
    Ok(HostConfig {
        binds: Some(binds),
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
        blkio_device_read_bps: throttle(l.io_read_bps),
        blkio_device_write_bps: throttle(l.io_write_bps),
        blkio_device_read_iops: throttle(l.io_read_iops),
        blkio_device_write_iops: throttle(l.io_write_iops),
        log_config: Some(HostConfigLogConfig { typ: Some("local".into()), config: Some(HashMap::from([("max-size".to_string(), l.log.to_string()), ("max-file".to_string(), "1".to_string()), ("compress".to_string(), "false".to_string())])) }),
        cap_drop: Some(vec!["ALL".into()]),
        security_opt: Some(vec!["no-new-privileges:true".into()]),
        init: Some(true),
        privileged: Some(false),
        ..Default::default()
    })
}

pub async fn create(d: &Docker, s: &Server) -> Result<String> {
    pull(d, &s.spec.image).await?;
    let image_volumes: Vec<String> = d.inspect_image(&s.spec.image, None::<bollard::query_parameters::InspectImageOptions>).await?.config.and_then(|c| c.volumes).unwrap_or_default();
    let env: Vec<String> = s.spec.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let body = ContainerCreateBody {
        image: Some(s.spec.image.clone()),
        cmd: (!s.spec.cmd.is_empty()).then(|| s.spec.cmd.clone()),
        env: Some(env),
        user: Some(s.spec.user.clone()),
        working_dir: Some(s.spec.mount_path.clone()),
        hostname: Some(s.spec.id.clone()),
        labels: Some(HashMap::from([(LABEL.to_string(), s.spec.id.clone())])),
        open_stdin: Some(true),
        host_config: Some(host_config(s, &image_volumes)?),
        ..Default::default()
    };
    let r = d.create_container(Some(CreateContainerOptionsBuilder::new().name(&container_name(&s.spec.id)).build()), body).await.context("create container")?;
    Ok(r.id)
}

pub async fn start(d: &Docker, id: &str) -> Result<()> {
    d.start_container(id, None).await.context("start container")?;
    Ok(())
}

pub async fn stop(d: &Docker, id: &str, timeout: i32) -> Result<()> {
    d.stop_container(id, Some(StopContainerOptionsBuilder::new().t(timeout).build())).await.context("stop container")?;
    Ok(())
}

pub async fn kill(d: &Docker, id: &str) -> Result<()> {
    d.kill_container(id, Some(KillContainerOptionsBuilder::new().signal("SIGKILL").build())).await.context("kill container")
}

pub async fn remove(d: &Docker, id: &str) -> Result<()> {
    match d.remove_container(id, Some(RemoveContainerOptionsBuilder::new().force(true).v(true).build())).await {
        Ok(()) => Ok(()),
        Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(()),
        Err(e) => Err(e).context("remove container"),
    }
}

pub struct State {
    pub status: String,
    pub exit_code: i64,
    pub oom_killed: bool,
    pub pid: i64,
}

pub async fn state(d: &Docker, id: &str) -> Result<Option<State>> {
    match d.inspect_container(id, None).await {
        Ok(r) => {
            let st = r.state.unwrap_or_default();
            Ok(Some(State { status: st.status.map(|s| s.to_string()).unwrap_or_default(), exit_code: st.exit_code.unwrap_or_default(), oom_killed: st.oom_killed.unwrap_or_default(), pid: st.pid.unwrap_or_default() }))
        }
        Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn cgroup_of(pid: i64) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let raw = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let rel = raw.lines().find_map(|l| l.strip_prefix("0::"))?;
    Some(format!("/sys/fs/cgroup{rel}"))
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
