use crate::config::Config;
use crate::spec::{Port, Protocol, Server};
use crate::storage::Layout;
use anyhow::{Context, Result, bail};
use bollard::Docker;
use bollard::models::{NetworkCreateRequest, PortBinding};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::process::Command;

pub const NETWORK: &str = "moat";
pub const BRIDGE: &str = "moat0";

pub async fn ensure_network(d: &Docker) -> Result<()> {
    if d.inspect_network(NETWORK, None::<bollard::query_parameters::InspectNetworkOptions>).await.is_ok() {
        return Ok(());
    }
    let req = NetworkCreateRequest {
        name: NETWORK.into(),
        driver: Some("bridge".into()),
        enable_ipv6: Some(false),
        options: Some(HashMap::from([
            ("com.docker.network.bridge.name".to_string(), BRIDGE.to_string()),
            ("com.docker.network.bridge.enable_icc".to_string(), "false".to_string()),
            ("com.docker.network.bridge.enable_ip_masquerade".to_string(), "true".to_string()),
        ])),
        labels: Some(HashMap::from([(crate::docker::LABEL.to_string(), "network".to_string())])),
        ..Default::default()
    };
    match d.create_network(req).await {
        Ok(_) => Ok(()),
        Err(e) => {
            if d.inspect_network(NETWORK, None::<bollard::query_parameters::InspectNetworkOptions>).await.is_ok() {
                return Ok(());
            }
            Err(e).context("create the moat network")
        }
    }
}

fn ipt(args: &[&str]) -> bool {
    Command::new("iptables").args(args).output().map(|o| o.status.success()).unwrap_or(false)
}

fn chain(table_chain: &str, rules: &[Vec<&str>]) -> Result<()> {
    ipt(&["-N", table_chain]);
    if !ipt(&["-F", table_chain]) {
        bail!("iptables -F {table_chain} failed");
    }
    for r in rules {
        let mut a = vec!["-A", table_chain];
        a.extend(r.iter().copied());
        if !ipt(&a) {
            bail!("iptables {} failed", a.join(" "));
        }
    }
    Ok(())
}

fn jump(from: &str, to: &str) -> Result<()> {
    let rule = ["-i", BRIDGE, "-j", to];
    let mut check = vec!["-C", from];
    check.extend(rule);
    if ipt(&check) {
        return Ok(());
    }
    let mut ins = vec!["-I", from, "1"];
    ins.extend(rule);
    if !ipt(&ins) {
        bail!("iptables {} failed", ins.join(" "));
    }
    Ok(())
}

pub fn firewall(cfg: &Config) -> Result<()> {
    if !crate::storage::which("iptables") {
        bail!("iptables not found; containers can reach services on the host");
    }
    chain("MOAT-INPUT", &[vec!["-m", "conntrack", "--ctstate", "ESTABLISHED,RELATED", "-j", "ACCEPT"], vec!["-j", "DROP"]])?;
    jump("INPUT", "MOAT-INPUT")?;
    let mut fwd: Vec<Vec<&str>> = vec![vec!["-d", "169.254.0.0/16", "-j", "DROP"]];
    if cfg.block_private {
        for net in ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10"] {
            fwd.push(vec!["-d", net, "-j", "DROP"]);
        }
    }
    if cfg.block_smtp {
        fwd.push(vec!["-p", "tcp", "--dport", "25", "-j", "REJECT"]);
    }
    chain("MOAT-FORWARD", &fwd)?;
    let parent = if ipt(&["-L", "DOCKER-USER", "-n"]) { "DOCKER-USER" } else { "FORWARD" };
    jump(parent, "MOAT-FORWARD")?;
    Ok(())
}

pub fn bindings(s: &Server) -> (Vec<String>, HashMap<String, Option<Vec<PortBinding>>>) {
    let mut exposed = Vec::new();
    let mut map: HashMap<String, Option<Vec<PortBinding>>> = HashMap::new();
    for p in &s.spec.ports {
        let protos: &[&str] = match p.protocol {
            Protocol::Tcp => &["tcp"],
            Protocol::Udp => &["udp"],
            Protocol::Both => &["tcp", "udp"],
        };
        for proto in protos {
            let key = format!("{}/{proto}", p.container);
            exposed.push(key.clone());
            map.entry(key).or_insert_with(|| Some(Vec::new())).get_or_insert_with(Vec::new).push(PortBinding { host_ip: Some(p.ip.clone().unwrap_or_else(|| "0.0.0.0".into())), host_port: Some(p.host.to_string()) });
        }
    }
    (exposed, map)
}

#[derive(Deserialize, Default, Clone)]
pub struct PortIn {
    pub host: Option<u16>,
    pub container: Option<u16>,
    pub protocol: Option<Protocol>,
    pub ip: Option<String>,
}

pub fn port_of_listen(listen: &str) -> Option<u16> {
    listen.rsplit(':').next()?.parse().ok()
}

pub fn range(cfg: &Config) -> Result<(u16, u16)> {
    let (a, b) = cfg.port_range.split_once('-').context("port_range must look like 25565-28000")?;
    let (a, b): (u16, u16) = (a.trim().parse()?, b.trim().parse()?);
    if a == 0 || a > b {
        bail!("invalid port_range {}", cfg.port_range);
    }
    Ok((a, b))
}

fn bindable(port: u16, proto: Protocol) -> bool {
    let tcp = || std::net::TcpListener::bind(("0.0.0.0", port)).is_ok();
    let udp = || std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok();
    match proto {
        Protocol::Tcp => tcp(),
        Protocol::Udp => udp(),
        Protocol::Both => tcp() && udp(),
    }
}

fn overlaps(a: Protocol, b: Protocol) -> bool {
    a == Protocol::Both || b == Protocol::Both || a == b
}

pub fn allocate(layout: &Layout, cfg: &Config, id: &str, want: &[PortIn]) -> Result<Vec<Port>, String> {
    let mut taken: Vec<(u16, Protocol)> = Vec::new();
    for s in layout.load_all().map_err(|e| e.to_string())? {
        if s.spec.id != id {
            taken.extend(s.spec.ports.iter().map(|p| (p.host, p.protocol)));
        }
    }
    let current: Vec<Port> = layout.load(id).map(|s| s.spec.ports).unwrap_or_default();
    let reserved: HashSet<u16> = [&cfg.listen, &cfg.sftp_listen, &cfg.proxy_http, &cfg.proxy_https].iter().filter_map(|l| port_of_listen(l)).collect();
    let (lo, hi) = range(cfg).map_err(|e| e.to_string())?;
    let mut out: Vec<Port> = Vec::new();
    for w in want {
        let protocol = w.protocol.unwrap_or(Protocol::Both);
        if let Some(ip) = &w.ip
            && ip.parse::<std::net::IpAddr>().is_err()
        {
            return Err(format!("invalid ip {ip}"));
        }
        let clash = |p: u16, out: &[Port]| taken.iter().any(|(h, pr)| *h == p && overlaps(*pr, protocol)) || out.iter().any(|o| o.host == p && overlaps(o.protocol, protocol));
        let host = match w.host {
            Some(0) => return Err("port 0 is not allowed".into()),
            Some(p) => {
                if reserved.contains(&p) {
                    return Err(format!("port {p} is used by moat itself"));
                }
                if clash(p, &out) {
                    return Err(format!("port {p} is already allocated to another server"));
                }
                let mine = current.iter().any(|c| c.host == p);
                if !mine && !bindable(p, protocol) {
                    return Err(format!("port {p} is in use on this host"));
                }
                p
            }
            None => (lo..=hi)
                .find(|p| !reserved.contains(p) && !clash(*p, &out) && (current.iter().any(|c| c.host == *p) || bindable(*p, protocol)))
                .ok_or_else(|| format!("no free port left in {}", cfg.port_range))?,
        };
        out.push(Port { host, container: w.container.unwrap_or(host), protocol, ip: w.ip.clone() });
    }
    Ok(out)
}

fn read(p: impl AsRef<std::path::Path>) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

pub fn veth_of(pid: i64) -> Option<String> {
    let iflink = read(format!("/proc/{pid}/root/sys/class/net/eth0/iflink"))?;
    for e in std::fs::read_dir("/sys/class/net").ok()?.flatten() {
        if read(e.path().join("ifindex")).as_deref() == Some(iflink.as_str()) {
            return Some(e.file_name().to_string_lossy().into_owned());
        }
    }
    None
}

fn tc(args: &[String]) -> Result<()> {
    let o = Command::new("tc").args(args).output().context("run tc (install iproute2)")?;
    if !o.status.success() {
        bail!("tc {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

fn quiet_tc(args: &[&str]) {
    let _ = Command::new("tc").args(args).output();
}

pub fn shape(s: &Server, pid: i64) -> Result<()> {
    let l = &s.spec.limits;
    let wanted = l.net_in_bps.is_some_and(|b| b > 0) || l.net_out_bps.is_some_and(|b| b > 0);
    if !wanted {
        if crate::storage::which("tc")
            && let Some(dev) = veth_of(pid)
        {
            quiet_tc(&["qdisc", "del", "dev", &dev, "ingress"]);
            quiet_tc(&["qdisc", "del", "dev", &dev, "root"]);
        }
        return Ok(());
    }
    let dev = veth_of(pid).with_context(|| format!("cannot find the network interface of {}", s.spec.id))?;
    let burst = |bps: u64| (bps / 2).max(128 * 1024);
    match l.net_out_bps {
        Some(bps) if bps > 0 => {
            quiet_tc(&["qdisc", "del", "dev", &dev, "ingress"]);
            tc(&["qdisc".into(), "add".into(), "dev".into(), dev.clone(), "handle".into(), "ffff:".into(), "ingress".into()])?;
            tc(&[
                "filter", "add", "dev", &dev, "parent", "ffff:", "protocol", "all", "prio", "1", "u32", "match", "u32", "0", "0", "police", "rate", &format!("{}bit", bps * 8), "burst", &burst(bps).to_string(), "drop",
            ]
            .map(String::from))?;
        }
        _ => quiet_tc(&["qdisc", "del", "dev", &dev, "ingress"]),
    }
    match l.net_in_bps {
        Some(bps) if bps > 0 => tc(&["qdisc", "replace", "dev", &dev, "root", "tbf", "rate", &format!("{}bit", bps * 8), "burst", &burst(bps).to_string(), "latency", "100ms"].map(String::from))?,
        _ => quiet_tc(&["qdisc", "del", "dev", &dev, "root"]),
    }
    Ok(())
}
