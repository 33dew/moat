use crate::config::Config;
use crate::events::Bus;
use crate::spec::{Tls, fnv1a, now};
use crate::storage::Layout;
use anyhow::{Context, Result, anyhow, bail};
use bollard::Docker;
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Request, Response, StatusCode, Uri, Version};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use instant_acme::{Account, AuthorizationStatus, ChallengeType, Identifier, NewAccount, NewOrder, OrderStatus, RetryPolicy};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio_rustls::rustls;
use tokio_rustls::rustls::server::{ClientHello, ResolvesServerCert};
use tokio_rustls::rustls::sign::CertifiedKey;

type Body = BoxBody<Bytes, hyper::Error>;

#[derive(Clone)]
struct Route {
    server: String,
    port: u16,
    tls: Tls,
}

#[derive(Clone)]
struct CertInfo {
    issuer: String,
    not_after: i64,
}

pub struct Proxy {
    layout: Arc<Layout>,
    docker: Docker,
    cfg: Config,
    bus: Bus,
    routes: RwLock<HashMap<String, Route>>,
    certs: RwLock<HashMap<String, (Arc<CertifiedKey>, CertInfo)>>,
    errors: RwLock<HashMap<String, (u64, String)>>,
    challenges: RwLock<HashMap<String, String>>,
    ips: Mutex<HashMap<String, (Option<String>, Instant)>>,
    account: tokio::sync::Mutex<Option<Account>>,
    client: Client<HttpConnector, Incoming>,
    wake: tokio::sync::Notify,
}

#[derive(Debug)]
struct Resolver(Arc<Proxy>);

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Proxy")
    }
}

impl ResolvesServerCert for Resolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?.to_ascii_lowercase();
        self.0.certs.read().unwrap().get(&name).map(|(k, _)| k.clone())
    }
}

fn parse_pem(cert_pem: &[u8], key_pem: &[u8]) -> Result<(Arc<CertifiedKey>, CertInfo)> {
    let certs: Vec<_> = rustls_pemfile::certs(&mut &cert_pem[..]).collect::<Result<_, _>>().context("parse certificate PEM")?;
    let first = certs.first().ok_or_else(|| anyhow!("no certificate in PEM"))?;
    let key = rustls_pemfile::private_key(&mut &key_pem[..]).context("parse key PEM")?.ok_or_else(|| anyhow!("no private key in PEM"))?;
    let signer = rustls::crypto::ring::sign::any_supported_type(&key).map_err(|e| anyhow!("unsupported key: {e}"))?;
    let (_, x509) = x509_parser::parse_x509_certificate(first).map_err(|e| anyhow!("parse certificate: {e}"))?;
    let info = CertInfo { issuer: x509.issuer().to_string(), not_after: x509.validity().not_after.timestamp() };
    let ck = CertifiedKey::new(certs, signer);
    ck.keys_match().map_err(|e| anyhow!("certificate and key do not match: {e}"))?;
    Ok((Arc::new(ck), info))
}

fn covers(cert_pem: &[u8], domain: &str) -> bool {
    let Some(Ok(der)) = rustls_pemfile::certs(&mut &cert_pem[..]).next() else { return false };
    let Ok((_, x509)) = x509_parser::parse_x509_certificate(&der) else { return false };
    let mut names: Vec<String> = x509.subject_alternative_name().ok().flatten().map(|s| s.value.general_names.iter().filter_map(|n| if let x509_parser::extensions::GeneralName::DNSName(d) = n { Some(d.to_ascii_lowercase()) } else { None }).collect()).unwrap_or_default();
    if names.is_empty() {
        names.extend(x509.subject().iter_common_name().filter_map(|c| c.as_str().ok().map(str::to_ascii_lowercase)));
    }
    names.iter().any(|n| n == domain || n.strip_prefix("*.").is_some_and(|w| domain.split_once('.').is_some_and(|(_, rest)| rest == w)))
}

fn text(status: StatusCode, msg: &str) -> Response<Body> {
    let html = format!("<!doctype html><title>{}</title><body style=\"font:16px system-ui;margin:4em auto;max-width:36em;color:#333\"><h1>{}</h1><p>{msg}</p>", status.as_u16(), status.canonical_reason().unwrap_or(""));
    let mut r = Response::new(Full::new(Bytes::from(html)).map_err(|e| match e {}).boxed());
    *r.status_mut() = status;
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    r
}

const HOP: [HeaderName; 7] = [
    header::CONNECTION,
    header::PROXY_AUTHENTICATE,
    header::PROXY_AUTHORIZATION,
    header::TE,
    header::TRAILER,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
];

fn strip_hop(h: &mut HeaderMap) {
    if let Some(list) = h.get(header::CONNECTION).and_then(|v| v.to_str().ok()).map(str::to_string) {
        for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if let Ok(n) = HeaderName::from_bytes(name.as_bytes()) {
                h.remove(n);
            }
        }
    }
    for n in HOP {
        h.remove(n);
    }
    h.remove("keep-alive");
}

impl Proxy {
    pub fn new(layout: Arc<Layout>, docker: Docker, cfg: Config, bus: Bus) -> Arc<Self> {
        let mut conn = HttpConnector::new();
        conn.set_connect_timeout(Some(Duration::from_secs(5)));
        conn.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new()).pool_idle_timeout(Duration::from_secs(30)).build(conn);
        Arc::new(Proxy {
            layout,
            docker,
            cfg,
            bus,
            routes: Default::default(),
            certs: Default::default(),
            errors: Default::default(),
            challenges: Default::default(),
            ips: Default::default(),
            account: Default::default(),
            client,
            wake: Default::default(),
        })
    }

    fn cert_dir(&self, domain: &str) -> PathBuf {
        self.layout.root.join("certs").join(domain)
    }

    pub fn reload(&self) {
        let mut routes = HashMap::new();
        for s in self.layout.load_all().unwrap_or_default() {
            for site in &s.spec.sites {
                routes.insert(site.domain.clone(), Route { server: s.spec.id.clone(), port: site.port, tls: site.tls });
            }
        }
        if let Some(d) = &self.cfg.api_domain {
            let port = crate::net::port_of_listen(&self.cfg.listen).unwrap_or(8080);
            routes.insert(d.clone(), Route { server: String::new(), port, tls: Tls::Auto });
        }
        let mut certs = HashMap::new();
        for (domain, r) in &routes {
            if r.tls == Tls::Off {
                continue;
            }
            let dir = self.cert_dir(domain);
            if let (Ok(c), Ok(k)) = (std::fs::read(dir.join("cert.pem")), std::fs::read(dir.join("key.pem")))
                && let Ok(parsed) = parse_pem(&c, &k)
            {
                certs.insert(domain.clone(), parsed);
            }
        }
        *self.routes.write().unwrap() = routes;
        *self.certs.write().unwrap() = certs;
        self.ips.lock().unwrap().clear();
        self.wake.notify_one();
    }

    pub fn sites(&self, server: &str) -> Vec<Value> {
        let routes = self.routes.read().unwrap();
        let certs = self.certs.read().unwrap();
        let errors = self.errors.read().unwrap();
        let mut out: Vec<Value> = routes
            .iter()
            .filter(|(_, r)| r.server == server)
            .map(|(d, r)| {
                json!({
                    "domain": d,
                    "port": r.port,
                    "tls": r.tls,
                    "certificate": certs.get(d).map(|(_, i)| json!({ "issuer": i.issuer, "expires_at": i.not_after })),
                    "error": errors.get(d).map(|(_, e)| e.clone()),
                })
            })
            .collect();
        out.sort_by(|a, b| a["domain"].as_str().cmp(&b["domain"].as_str()));
        out
    }

    pub fn install_cert(&self, server: &str, domain: &str, cert: &str, key: &str) -> Result<()> {
        let route = self.routes.read().unwrap().get(domain).cloned().ok_or_else(|| anyhow!("{domain} is not a site of {server}"))?;
        if route.server != server {
            bail!("{domain} is not a site of {server}");
        }
        parse_pem(cert.as_bytes(), key.as_bytes())?;
        if !covers(cert.as_bytes(), domain) {
            bail!("the certificate is not valid for {domain}");
        }
        self.write_cert(domain, cert, key)?;
        self.errors.write().unwrap().remove(domain);
        self.reload();
        Ok(())
    }

    fn write_cert(&self, domain: &str, cert: &str, key: &str) -> Result<()> {
        let dir = self.cert_dir(domain);
        std::fs::create_dir_all(&dir)?;
        for (name, data, mode) in [("key.pem", key, 0o600), ("cert.pem", cert, 0o644)] {
            let tmp = dir.join(format!(".{name}.tmp"));
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(&tmp)?;
            std::io::Write::write_all(&mut f, data.as_bytes())?;
            std::fs::rename(&tmp, dir.join(name))?;
        }
        Ok(())
    }

    async fn backend(&self, server: &str) -> Option<String> {
        if server.is_empty() {
            let ip = self.cfg.listen.parse::<SocketAddr>().map(|a| a.ip()).ok().filter(|ip| !ip.is_unspecified());
            return Some(match ip {
                Some(std::net::IpAddr::V6(v6)) => format!("[{v6}]"),
                Some(v4) => v4.to_string(),
                None => "127.0.0.1".into(),
            });
        }
        if let Some((ip, at)) = self.ips.lock().unwrap().get(server)
            && at.elapsed() < Duration::from_secs(5)
        {
            return ip.clone();
        }
        let ip = crate::docker::ip_of(&self.docker, server).await;
        self.ips.lock().unwrap().insert(server.to_string(), (ip.clone(), Instant::now()));
        ip
    }

    async fn account(&self) -> Result<Account> {
        let mut guard = self.account.lock().await;
        if let Some(a) = guard.as_ref() {
            return Ok(a.clone());
        }
        let builder = || match &self.cfg.acme_ca {
            Some(ca) => Account::builder_with_root(ca),
            None => Account::builder(),
        };
        let file = self.account_file();
        std::fs::create_dir_all(file.parent().unwrap_or(&self.layout.root))?;
        let account = if let Ok(raw) = std::fs::read(&file) {
            builder()?.from_credentials(serde_json::from_slice(&raw)?).await?
        } else {
            let contact = self.cfg.acme_email.as_ref().map(|e| format!("mailto:{e}"));
            let contacts: Vec<&str> = contact.iter().map(String::as_str).collect();
            let (account, creds) = builder()?.create(&NewAccount { contact: &contacts, terms_of_service_agreed: true, only_return_existing: false }, self.cfg.acme_directory.clone(), None).await?;
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&file)?;
            std::io::Write::write_all(&mut f, &serde_json::to_vec(&creds)?)?;
            account
        };
        *guard = Some(account.clone());
        Ok(account)
    }

    fn account_file(&self) -> PathBuf {
        self.layout.root.join("acme").join(format!("account-{:016x}.json", fnv1a(self.cfg.acme_directory.as_bytes())))
    }

    async fn issue(&self, domain: &str) -> Result<()> {
        match self.try_issue(domain).await {
            Err(e) if format!("{e:#}").contains("accountDoesNotExist") => {
                *self.account.lock().await = None;
                let _ = std::fs::remove_file(self.account_file());
                self.try_issue(domain).await
            }
            r => r,
        }
    }

    async fn try_issue(&self, domain: &str) -> Result<()> {
        let account = self.account().await?;
        let ids = [Identifier::Dns(domain.to_string())];
        let mut order = account.new_order(&NewOrder::new(&ids)).await?;
        let mut tokens = Vec::new();
        let mut auths = order.authorizations();
        while let Some(a) = auths.next().await {
            let mut a = a?;
            match a.status {
                AuthorizationStatus::Pending => {}
                AuthorizationStatus::Valid => continue,
                s => bail!("authorization is {s:?}"),
            }
            let mut ch = a.challenge(ChallengeType::Http01).ok_or_else(|| anyhow!("the CA offers no http-01 challenge"))?;
            let token = ch.token.clone();
            self.challenges.write().unwrap().insert(token.clone(), ch.key_authorization().as_str().to_string());
            tokens.push(token);
            ch.set_ready().await?;
        }
        let policy = RetryPolicy::new().timeout(Duration::from_secs(90));
        let result = async {
            let status = order.poll_ready(&policy).await?;
            if status != OrderStatus::Ready {
                bail!("order is {status:?}; is port 80 of {domain} reaching this node?");
            }
            let key = order.finalize().await?;
            let chain = order.poll_certificate(&policy).await?;
            Ok((chain, key))
        }
        .await;
        for t in tokens {
            self.challenges.write().unwrap().remove(&t);
        }
        let (chain, key) = result?;
        parse_pem(chain.as_bytes(), key.as_bytes())?;
        self.write_cert(domain, &chain, &key)
    }

    async fn renew_loop(self: Arc<Self>) {
        loop {
            let due: Vec<(String, String)> = {
                let routes = self.routes.read().unwrap();
                let certs = self.certs.read().unwrap();
                let errors = self.errors.read().unwrap();
                let t = now() as i64;
                routes
                    .iter()
                    .filter(|(d, r)| r.tls == Tls::Auto && certs.get(*d).is_none_or(|(_, i)| i.not_after - t < 30 * 86_400) && errors.get(*d).is_none_or(|(at, _)| now() - at > 3600))
                    .map(|(d, r)| (d.clone(), r.server.clone()))
                    .collect()
            };
            let mut changed = false;
            for (domain, server) in due {
                match self.issue(&domain).await {
                    Ok(()) => {
                        self.errors.write().unwrap().remove(&domain);
                        crate::daemon::log(if server.is_empty() { "-" } else { &server }, &format!("certificate issued for {domain}"));
                        if !server.is_empty() {
                            self.bus.publish("site.certificate_issued", &server, json!({ "domain": domain }));
                        }
                        changed = true;
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        crate::daemon::log(if server.is_empty() { "-" } else { &server }, &format!("certificate for {domain} failed: {msg}"));
                        if !server.is_empty() {
                            self.bus.publish("site.certificate_failed", &server, json!({ "domain": domain, "error": msg }));
                        }
                        self.errors.write().unwrap().insert(domain, (now(), msg));
                    }
                }
            }
            if changed {
                self.reload();
            }
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(6 * 3600)) => {}
            }
        }
    }

    async fn handle(self: Arc<Self>, mut req: Request<Incoming>, peer: SocketAddr, https: bool) -> Result<Response<Body>, Infallible> {
        let host = req.uri().host().map(str::to_string).or_else(|| req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).map(|h| h.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map(|(h, _)| h).unwrap_or(h).to_string())).unwrap_or_default().to_ascii_lowercase();
        let path = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".into());
        if !https && let Some(token) = req.uri().path().strip_prefix("/.well-known/acme-challenge/") {
            return Ok(match self.challenges.read().unwrap().get(token) {
                Some(ka) => Response::new(Full::new(Bytes::from(ka.clone())).map_err(|e| match e {}).boxed()),
                None => text(StatusCode::NOT_FOUND, "Unknown challenge."),
            });
        }
        let Some(route) = self.routes.read().unwrap().get(&host).cloned() else {
            return Ok(text(StatusCode::NOT_FOUND, "No site is configured for this domain on this node."));
        };
        if !https && route.tls != Tls::Off && self.certs.read().unwrap().contains_key(&host) {
            let port = crate::net::port_of_listen(&self.cfg.proxy_https).filter(|p| *p != 443).map(|p| format!(":{p}")).unwrap_or_default();
            let mut r = text(StatusCode::PERMANENT_REDIRECT, "Moved to HTTPS.");
            if let Ok(v) = HeaderValue::from_str(&format!("https://{host}{port}{path}")) {
                r.headers_mut().insert(header::LOCATION, v);
            }
            return Ok(r);
        }
        let Some(ip) = self.backend(&route.server).await else {
            return Ok(text(StatusCode::BAD_GATEWAY, "This site's server is offline."));
        };
        let upgrade = req.headers().get(header::UPGRADE).cloned();
        let client_upgrade = upgrade.as_ref().map(|_| hyper::upgrade::on(&mut req));
        let (mut parts, body) = req.into_parts();
        let prior = parts.headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).map(str::to_string);
        strip_hop(&mut parts.headers);
        let ff = match prior {
            Some(p) => format!("{p}, {}", peer.ip()),
            None => peer.ip().to_string(),
        };
        let h = &mut parts.headers;
        if let Ok(v) = HeaderValue::from_str(&ff) {
            h.insert("x-forwarded-for", v);
        }
        if let Ok(v) = HeaderValue::from_str(&peer.ip().to_string()) {
            h.insert("x-real-ip", v);
        }
        h.insert("x-forwarded-proto", HeaderValue::from_static(if https { "https" } else { "http" }));
        if let Ok(v) = HeaderValue::from_str(&host) {
            h.insert("x-forwarded-host", v.clone());
            h.insert(header::HOST, v);
        }
        if let Some(u) = &upgrade {
            h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
            h.insert(header::UPGRADE, u.clone());
        }
        parts.version = Version::HTTP_11;
        parts.uri = match Uri::try_from(format!("http://{ip}:{}{path}", route.port)) {
            Ok(u) => u,
            Err(_) => return Ok(text(StatusCode::BAD_REQUEST, "Bad request path.")),
        };
        let mut res = match self.client.request(Request::from_parts(parts, body)).await {
            Ok(r) => r,
            Err(_) => return Ok(text(StatusCode::BAD_GATEWAY, &format!("The server is not answering on port {}.", route.port))),
        };
        if res.status() == StatusCode::SWITCHING_PROTOCOLS
            && let Some(cu) = client_upgrade
        {
            let backend_upgrade = hyper::upgrade::on(&mut res);
            tokio::spawn(async move {
                if let (Ok(a), Ok(b)) = (cu.await, backend_upgrade.await) {
                    let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b)).await;
                }
            });
            let (parts, _) = res.into_parts();
            return Ok(Response::from_parts(parts, Full::new(Bytes::new()).map_err(|e| match e {}).boxed()));
        }
        let (mut parts, body) = res.into_parts();
        strip_hop(&mut parts.headers);
        Ok(Response::from_parts(parts, body.boxed()))
    }
}

pub(crate) fn builder() -> hyper_util::server::conn::auto::Builder<TokioExecutor> {
    let mut b = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new());
    b.http1().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(30));
    b
}

async fn serve_http(proxy: Arc<Proxy>, listener: tokio::net::TcpListener) {
    let limit = Arc::new(tokio::sync::Semaphore::new(8192));
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(permit) = limit.clone().acquire_owned().await else { return };
        let p = proxy.clone();
        tokio::spawn(async move {
            let _ = stream.set_nodelay(true);
            let svc = hyper::service::service_fn(move |req| p.clone().handle(req, peer, false));
            let _ = builder().serve_connection_with_upgrades(TokioIo::new(stream), svc).await;
            drop(permit);
        });
    }
}

#[allow(deprecated)]
async fn serve_https(proxy: Arc<Proxy>, listener: tokio::net::TcpListener) -> Result<()> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?.with_no_client_auth().with_cert_resolver(Arc::new(Resolver(proxy.clone())));
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    let limit = Arc::new(tokio::sync::Semaphore::new(8192));
    tokio::spawn(async move {
        loop {
            let Ok((stream, peer)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let Ok(permit) = limit.clone().acquire_owned().await else { return };
            let (p, acceptor) = (proxy.clone(), acceptor.clone());
            tokio::spawn(async move {
                let _ = stream.set_nodelay(true);
                let Ok(Ok(tls)) = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)).await else { return };
                let svc = hyper::service::service_fn(move |req| p.clone().handle(req, peer, true));
                let _ = builder().serve_connection_with_upgrades(TokioIo::new(tls), svc).await;
                drop(permit);
            });
        }
    });
    Ok(())
}

pub async fn start(proxy: Arc<Proxy>) -> Result<()> {
    proxy.reload();
    let http = tokio::net::TcpListener::bind(&proxy.cfg.proxy_http).await.with_context(|| format!("listen on {}", proxy.cfg.proxy_http))?;
    let https = tokio::net::TcpListener::bind(&proxy.cfg.proxy_https).await.with_context(|| format!("listen on {}", proxy.cfg.proxy_https))?;
    crate::daemon::log("-", &format!("proxy listening on {} and {}", proxy.cfg.proxy_http, proxy.cfg.proxy_https));
    tokio::spawn(serve_http(proxy.clone(), http));
    serve_https(proxy.clone(), https).await?;
    tokio::spawn(proxy.clone().renew_loop());
    let mut rx = proxy.bus.subscribe();
    let p = proxy.clone();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(e) if e.kind.starts_with("server.") => p.reload(),
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => p.reload(),
                Err(_) => return,
            }
        }
    });
    Ok(())
}
