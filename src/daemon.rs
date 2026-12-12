use crate::docker;
use crate::server;
use crate::spec::{Desired, now};
use crate::storage::Layout;
use anyhow::Result;
use bollard::Docker;
use futures_util::StreamExt;
use std::time::Duration;

pub struct Policy {
    pub max_crashes: usize,
    pub window: u64,
}

pub async fn reconcile(layout: &Layout, d: &Docker) -> Result<()> {
    for s in layout.load_all()? {
        let id = s.spec.id.clone();
        let _g = layout.lock(&id)?;
        let mut s = layout.load(&id)?;
        let r = async {
            layout.ensure_mounted(&s)?;
            if s.desired == Desired::Running && !s.crashed && !server::is_running(d, &id).await? {
                server::start(layout, d, &mut s).await?;
                log(&id, "started (desired state: running)");
            } else if s.installed {
                server::ensure_container(layout, d, &mut s).await?;
            }
            anyhow::Ok(())
        }
        .await;
        if let Err(e) = r {
            log(&id, &format!("reconcile failed: {e:#}"));
        }
    }
    Ok(())
}

async fn on_die(layout: &Layout, d: &Docker, id: &str, code: i64, p: &Policy) -> Result<()> {
    let _g = layout.lock(id)?;
    let Ok(mut s) = layout.load(id) else { return Ok(()) };
    if s.desired != Desired::Running || server::is_running(d, id).await? {
        return Ok(());
    }
    let t = now();
    s.crashes.retain(|c| t.saturating_sub(*c) < p.window);
    s.crashes.push(t);
    if s.crashes.len() >= p.max_crashes {
        s.crashed = true;
        s.desired = Desired::Stopped;
        layout.save(&s)?;
        log(id, &format!("exited with {code}; {} crashes in {} s, giving up", s.crashes.len(), p.window));
        return Ok(());
    }
    let n = s.crashes.len();
    layout.save(&s)?;
    drop(_g);
    let delay = (1u64 << n.min(5)).min(30);
    log(id, &format!("exited with {code}; restarting in {delay} s (crash {n}/{})", p.max_crashes));
    tokio::time::sleep(Duration::from_secs(delay)).await;
    let _g = layout.lock(id)?;
    let Ok(s) = layout.load(id) else { return Ok(()) };
    if s.desired == Desired::Running && !server::is_running(d, id).await? {
        docker::start(d, &docker::container_name(id)).await?;
    }
    Ok(())
}

pub async fn run(layout: Layout, once: bool, policy: Policy) -> Result<()> {
    let layout = std::sync::Arc::new(layout);
    let policy = std::sync::Arc::new(policy);
    let mut stop = Box::pin(shutdown());
    loop {
        let d = match docker::connect() {
            Ok(d) if d.ping().await.is_ok() => d,
            _ => {
                log("-", "docker unavailable, retrying in 5 s");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        reconcile(&layout, &d).await?;
        if once {
            return Ok(());
        }
        log("-", "watching servers");
        let mut events = Box::pin(docker::die_events(&d));
        loop {
            tokio::select! {
                ev = events.next() => match ev {
                    Some(Ok((id, code))) if !id.is_empty() => {
                        let (layout, policy, d) = (layout.clone(), policy.clone(), d.clone());
                        tokio::spawn(async move {
                            if let Err(e) = on_die(&layout, &d, &id, code, &policy).await {
                                log(&id, &format!("restart failed: {e:#}"));
                            }
                        });
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        log("-", &format!("event stream error: {e}"));
                        break;
                    }
                    None => break,
                },
                _ = &mut stop => {
                    log("-", "shutting down; servers keep running");
                    return Ok(());
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

fn log(id: &str, msg: &str) {
    println!("[{}] {id}: {msg}", now());
}
