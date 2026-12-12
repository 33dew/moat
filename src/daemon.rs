use crate::api::{self, App};
use crate::config::Config;
use crate::docker;
use crate::events::{self, Bus};
use crate::server;
use crate::spec::{Desired, now};
use crate::storage::Layout;
use anyhow::{Context, Result};
use bollard::Docker;
use futures_util::StreamExt;
use serde_json::json;
use std::sync::Arc;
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
            if server::is_running(d, &id).await? {
                server::shape(d, &s).await?;
            }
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

async fn on_die(layout: &Layout, d: &Docker, bus: &Bus, id: &str, code: i64, p: &Policy) -> Result<()> {
    let lock = |l: &Layout| l.lock(id);
    let g = lock(layout)?;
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
        bus.publish("server.crashed", id, json!({ "exit_code": code, "crashes": s.crashes.len(), "gave_up": true }));
        return Ok(());
    }
    let n = s.crashes.len();
    layout.save(&s)?;
    drop(g);
    let delay = (1u64 << n.min(5)).min(30);
    log(id, &format!("exited with {code}; restarting in {delay} s (crash {n}/{})", p.max_crashes));
    bus.publish("server.crashed", id, json!({ "exit_code": code, "crashes": n, "gave_up": false, "restart_in": delay }));
    tokio::time::sleep(Duration::from_secs(delay)).await;
    let _g = lock(layout)?;
    let Ok(s) = layout.load(id) else { return Ok(()) };
    if s.desired == Desired::Running && !server::is_running(d, id).await? {
        docker::start(d, &docker::container_name(id)).await?;
    }
    Ok(())
}

pub struct ApiOpts {
    pub cfg: Config,
    pub sftp: bool,
    pub proxy: bool,
}

pub async fn run(layout: Layout, once: bool, policy: Policy, api: Option<ApiOpts>) -> Result<()> {
    let layout = Arc::new(layout);
    let policy = Arc::new(policy);
    let bus = Bus::new();
    let mut stop = Box::pin(shutdown());
    let mut api_started = false;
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
        if let (Some(opts), false) = (&api, api_started) {
            crate::backups::Store { layout: &layout, cfg: &opts.cfg }.recover();
            let metrics = crate::metrics::Metrics::new(layout.clone(), d.clone());
            metrics.clone().spawn(bus.clone());
            if let Err(e) = crate::net::firewall(&opts.cfg) {
                log("-", &format!("WARNING: firewall not applied: {e:#}"));
            }
            let proxy = if opts.proxy {
                let p = crate::proxy::Proxy::new(layout.clone(), d.clone(), opts.cfg.clone(), bus.clone());
                crate::proxy::start(p.clone()).await?;
                Some(p)
            } else {
                None
            };
            let app = Arc::new(App { layout: layout.clone(), docker: d.clone(), cfg: opts.cfg.clone(), bus: bus.clone(), busy: Default::default(), proxy, net_lock: Default::default(), metrics: Some(metrics.clone()) });
            let listener = tokio::net::TcpListener::bind(&opts.cfg.listen).await.with_context(|| format!("listen on {}", opts.cfg.listen))?;
            log("-", &format!("api listening on {}", opts.cfg.listen));
            tokio::spawn(serve_api(listener, api::router(app)));
            if let Some(d) = &opts.cfg.api_domain {
                log("-", &format!("api also served at https://{d} through the proxy"));
            } else if !is_loopback(&opts.cfg.listen) {
                log("-", &format!("WARNING: the api on {} is plain HTTP; use --api-domain, a TLS proxy or a private network", opts.cfg.listen));
            }
            if opts.sftp {
                crate::sftp::start(layout.clone(), opts.cfg.clone()).await?;
            }
            if let Some(url) = &opts.cfg.webhook_url {
                events::spawn_webhooks(&bus, url.clone(), opts.cfg.token.clone());
                log("-", &format!("sending webhooks to {url}"));
            }
            api_started = true;
        }
        log("-", "watching servers");
        let mut evs = Box::pin(docker::server_events(&d));
        loop {
            tokio::select! {
                ev = evs.next() => match ev {
                    Some(Ok(e)) if !e.server.is_empty() => {
                        match e.action.as_str() {
                            "start" => {
                                bus.publish("server.status", &e.server, json!({ "status": "running" }));
                                let (layout, d, id) = (layout.clone(), d.clone(), e.server.clone());
                                tokio::spawn(async move {
                                    if let Ok(s) = layout.load(&id)
                                        && let Err(err) = server::shape(&d, &s).await
                                    {
                                        log(&id, &format!("bandwidth limit failed: {err:#}"));
                                    }
                                });
                            }
                            "oom" => bus.publish("server.oom", &e.server, serde_json::Value::Null),
                            "die" => {
                                bus.publish("server.status", &e.server, json!({ "status": "offline", "exit_code": e.exit_code }));
                                let (layout, policy, d, bus) = (layout.clone(), policy.clone(), d.clone(), bus.clone());
                                tokio::spawn(async move {
                                    if let Err(err) = on_die(&layout, &d, &bus, &e.server, e.exit_code, &policy).await {
                                        log(&e.server, &format!("restart failed: {err:#}"));
                                    }
                                });
                            }
                            _ => {}
                        }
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

fn is_loopback(listen: &str) -> bool {
    listen.parse::<std::net::SocketAddr>().is_ok_and(|a| a.ip().is_loopback()) || listen.starts_with("localhost:")
}

async fn serve_api(listener: tokio::net::TcpListener, router: axum::Router) {
    let limit = Arc::new(tokio::sync::Semaphore::new(4096));
    loop {
        let stream = match listener.accept().await {
            Ok((s, _)) => s,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(permit) = limit.clone().acquire_owned().await else { return };
        let svc = hyper_util::service::TowerToHyperService::new(router.clone());
        tokio::spawn(async move {
            let _ = stream.set_nodelay(true);
            let _ = crate::proxy::builder().serve_connection_with_upgrades(hyper_util::rt::TokioIo::new(stream), svc).await;
            drop(permit);
        });
    }
}

async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

pub fn log(id: &str, msg: &str) {
    println!("[{}] {id}: {msg}", now());
}
