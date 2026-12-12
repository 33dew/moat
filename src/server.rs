use crate::docker;
use crate::spec::{Desired, Limits, Server};
use crate::storage::Layout;
use crate::sys;
use anyhow::{Result, bail};
use bollard::Docker;
use std::path::Path;
use std::time::{Duration, Instant};

pub async fn is_running(d: &Docker, id: &str) -> Result<bool> {
    Ok(docker::state(d, &docker::container_name(id)).await?.is_some_and(|s| s.status == "running" || s.status == "restarting"))
}

pub async fn ensure_container(layout: &Layout, d: &Docker, s: &mut Server) -> Result<()> {
    layout.ensure_mounted(s)?;
    s.io_device = sys::block_device_for(Path::new(&s.data_dir));
    let name = docker::container_name(&s.spec.id);
    let want = s.config_hash();
    match docker::config_label(d, &name).await? {
        Some(have) if have == want => {}
        Some(_) => {
            if is_running(d, &s.spec.id).await? {
                layout.save(s)?;
                return Ok(());
            }
            docker::remove(d, &name).await?;
            s.container_id = Some(docker::create(d, s).await?);
        }
        None => s.container_id = Some(docker::create(d, s).await?),
    }
    layout.save(s)
}

pub async fn install(layout: &Layout, d: &Docker, s: &mut Server) -> Result<()> {
    let Some(inst) = s.spec.install.clone() else {
        s.installed = true;
        return layout.save(s);
    };
    if is_running(d, &s.spec.id).await? {
        bail!("stop the server before installing");
    }
    layout.ensure_mounted(s)?;
    s.io_device = sys::block_device_for(Path::new(&s.data_dir));
    let dir = layout.install_dir(&s.spec.id);
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let script = dir.join("install.sh");
    std::fs::write(&script, inst.script.replace("\r\n", "\n"))?;
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
    s.installed = false;
    layout.save(s)?;
    s.install_error = None;
    let r = docker::run_install(d, s, &dir, inst.timeout).await;
    let log = layout.install_log(&s.spec.id);
    let err = match r {
        Ok((code, out)) => {
            let start = out.len().saturating_sub(1 << 20);
            let start = (start..out.len()).find(|i| out.is_char_boundary(*i)).unwrap_or(out.len());
            std::fs::write(&log, &out[start..])?;
            match code {
                0 => None,
                -1 => Some(format!("install timed out after {} s", inst.timeout)),
                c => Some(format!("install script exited with {c}")),
            }
        }
        Err(e) => Some(format!("{e:#}")),
    };
    s.installed = err.is_none();
    s.install_error = err.clone();
    layout.save(s)?;
    match err {
        None => Ok(()),
        Some(e) => bail!("{e} (log: {})", log.display()),
    }
}

pub async fn create(layout: &Layout, d: &Docker, spec: &crate::spec::Spec, backend: crate::spec::Backend) -> Result<Server> {
    let mut s = layout.provision(spec, backend)?;
    if s.spec.install.is_none() {
        s.installed = true;
        layout.save(&s)?;
    }
    if let Err(e) = docker::pull(d, &s.spec.image).await {
        let _ = destroy(layout, d, &s).await;
        return Err(e);
    }
    Ok(s)
}

pub async fn start(layout: &Layout, d: &Docker, s: &mut Server) -> Result<()> {
    if !s.installed {
        install(layout, d, s).await?;
    }
    ensure_container(layout, d, s).await?;
    s.desired = Desired::Running;
    s.crashed = false;
    s.crashes.clear();
    layout.save(s)?;
    if !is_running(d, &s.spec.id).await? {
        docker::start(d, &docker::container_name(&s.spec.id)).await?;
    }
    Ok(())
}

pub async fn stop(layout: &Layout, d: &Docker, s: &mut Server, timeout: Option<u64>) -> Result<()> {
    s.desired = Desired::Stopped;
    layout.save(s)?;
    let name = docker::container_name(&s.spec.id);
    if !is_running(d, &s.spec.id).await? {
        return Ok(());
    }
    let timeout = timeout.unwrap_or(s.spec.stop.timeout);
    if let Some(cmd) = s.spec.stop.command.clone() {
        docker::send(d, &name, &cmd).await?;
        let until = Instant::now() + Duration::from_secs(timeout);
        while Instant::now() < until {
            if !is_running(d, &s.spec.id).await? {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        return docker::kill(d, &name).await;
    }
    docker::stop(d, &name, &s.spec.stop.signal, timeout as i32).await
}

pub async fn kill(layout: &Layout, d: &Docker, s: &mut Server) -> Result<()> {
    s.desired = Desired::Stopped;
    layout.save(s)?;
    if is_running(d, &s.spec.id).await? {
        docker::kill(d, &docker::container_name(&s.spec.id)).await?;
    }
    Ok(())
}

pub async fn shape(d: &Docker, s: &Server) -> Result<()> {
    if let Some(pid) = docker::state(d, &docker::container_name(&s.spec.id)).await?.map(|st| st.pid).filter(|p| *p > 0) {
        let (s, pid) = (s.clone(), pid);
        tokio::task::spawn_blocking(move || crate::net::shape(&s, pid)).await??;
    }
    Ok(())
}

pub async fn set_limits(layout: &Layout, d: &Docker, s: &mut Server, l: Limits) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let running = is_running(d, &s.spec.id).await?;
    if l.disk != s.spec.limits.disk || l.inodes != s.spec.limits.inodes {
        layout.resize(s, l.disk, l.inodes, running)?;
        notes.push("disk resized".into());
    }
    let old = s.spec.limits.clone();
    s.spec.limits = l;
    let live = old.cpu != s.spec.limits.cpu || old.memory != s.spec.limits.memory || old.pids != s.spec.limits.pids || [old.io_read_bps, old.io_write_bps, old.io_read_iops, old.io_write_iops] != [s.spec.limits.io_read_bps, s.spec.limits.io_write_bps, s.spec.limits.io_read_iops, s.spec.limits.io_write_iops];
    let restart = old.nofile != s.spec.limits.nofile || old.tmp != s.spec.limits.tmp || old.log != s.spec.limits.log;
    layout.save(s)?;
    if running && live {
        docker::update_resources(d, s).await?;
        notes.push("cpu/memory/pids/io applied live".into());
    }
    if running && restart {
        notes.push("nofile/tmp/log apply on next restart".into());
    }
    if running && (old.net_in_bps != s.spec.limits.net_in_bps || old.net_out_bps != s.spec.limits.net_out_bps) {
        shape(d, s).await?;
        notes.push("network bandwidth applied live".into());
    }
    Ok(notes)
}

pub async fn destroy(layout: &Layout, d: &Docker, s: &Server) -> Result<()> {
    docker::remove(d, &docker::install_name(&s.spec.id)).await?;
    docker::remove(d, &docker::container_name(&s.spec.id)).await?;
    layout.destroy(s)
}
