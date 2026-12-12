use crate::auth;
use crate::spec::now;
use serde::Serialize;
use std::time::Duration;
use tokio::sync::broadcast;

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    #[serde(rename = "type")]
    pub kind: String,
    pub server: String,
    pub at: u64,
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub data: serde_json::Value,
}

#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Event>,
}

impl Bus {
    pub fn new() -> Self {
        Self { tx: broadcast::channel(1024).0 }
    }

    pub fn publish(&self, kind: &str, server: &str, data: serde_json::Value) {
        let _ = self.tx.send(Event { kind: kind.into(), server: server.into(), at: now(), data });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

pub fn spawn_webhooks(bus: &Bus, url: String, secret: String) {
    let mut rx = bus.subscribe();
    tokio::spawn(async move {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("http client");
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    eprintln!("webhooks: dropped {n} events (panel too slow)");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            };
            let body = serde_json::to_vec(&ev).unwrap_or_default();
            let sig = format!("sha256={}", hex::encode(auth::sign_bytes(&secret, &body)));
            for attempt in 0..3u32 {
                let r = client.post(&url).header("content-type", "application/json").header("x-moat-signature", &sig).header("x-moat-event", &ev.kind).body(body.clone()).send().await;
                match r {
                    Ok(resp) if resp.status().is_success() => break,
                    Ok(resp) => eprintln!("webhook {} for {}: HTTP {}", ev.kind, ev.server, resp.status()),
                    Err(e) => eprintln!("webhook {} for {}: {e}", ev.kind, ev.server),
                }
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
            }
        }
    });
}
