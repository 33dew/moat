use crate::api::{App, R, TokenQuery, authorize, err, load, mark_busy, node_only};
use crate::backups::{Backup, Reader, Status, Store};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

type St = State<Arc<App>>;

fn store(app: &App) -> Store<'_> {
    Store { layout: &app.layout, cfg: &app.cfg }
}

#[derive(Deserialize, Default)]
struct WaitQuery {
    #[serde(default)]
    wait: bool,
    token: Option<String>,
    #[serde(default)]
    force: bool,
}

impl WaitQuery {
    fn token(&self) -> TokenQuery {
        TokenQuery { token: self.token.clone() }
    }
}

fn found(app: &App, id: &str, bid: &str) -> R<Backup> {
    store(app).get(id, bid).ok_or_else(|| err(StatusCode::NOT_FOUND, format!("backup {bid} not found")))
}

async fn list(State(app): St, Path(id): Path<String>, Query(q): Query<WaitQuery>, headers: HeaderMap) -> R<Json<Value>> {
    authorize(&app, &headers, &q.token(), Some(&id), Some("backups"))?;
    let s = load(&app, &id)?;
    let st = store(&app);
    let mut list = st.list(&id);
    list.sort_by_key(|b| std::cmp::Reverse(b.created_at));
    Ok(Json(json!({ "backups": list, "limit": s.spec.limits.backups, "space_used": st.used(&id), "space_limit": s.spec.limits.backup_space() })))
}

#[derive(Deserialize, Default)]
struct CreateIn {
    name: Option<String>,
    #[serde(default)]
    ignore: Vec<String>,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    rotate: bool,
}

async fn create(State(app): St, Path(id): Path<String>, Query(q): Query<WaitQuery>, headers: HeaderMap, body: Option<Json<CreateIn>>) -> R<Response> {
    authorize(&app, &headers, &q.token(), Some(&id), Some("backups"))?;
    let b = body.map(|Json(b)| b).unwrap_or_default();
    if b.ignore.iter().any(|p| p.contains('\0')) {
        return Err(err(StatusCode::BAD_REQUEST, "invalid ignore pattern"));
    }
    let s = load(&app, &id)?;
    let st = store(&app);
    let (backup, evict) = st.begin(&s, b.name, b.ignore, b.locked, b.rotate).map_err(|(c, m)| err(StatusCode::from_u16(c).unwrap_or(StatusCode::CONFLICT), m))?;
    for old in &evict {
        st.remove(&id, old).await?;
        app.bus.publish("backup.deleted", &id, json!({ "backup": old.id, "reason": "rotated" }));
    }
    st.update(&id, &backup)?;
    app.bus.publish("backup.started", &id, json!({ "backup": backup.id }));
    let job = {
        let (app, s, backup) = (app.clone(), s.clone(), backup.clone());
        async move {
            let done = store(&app).run(&s, backup).await?;
            match done.status {
                Status::Ok => app.bus.publish("backup.completed", &s.spec.id, json!({ "backup": done.id, "size": done.size, "sha256": done.sha256 })),
                _ => app.bus.publish("backup.failed", &s.spec.id, json!({ "backup": done.id, "error": done.error })),
            }
            anyhow::Ok(done)
        }
    };
    if q.wait {
        let done = job.await?;
        let code = if done.status == Status::Ok { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY };
        return Ok((code, Json(json!(done))).into_response());
    }
    tokio::spawn(job);
    Ok((StatusCode::ACCEPTED, Json(json!(backup))).into_response())
}

async fn get_one(State(app): St, Path((id, bid)): Path<(String, String)>, Query(q): Query<WaitQuery>, headers: HeaderMap) -> R<Json<Backup>> {
    authorize(&app, &headers, &q.token(), Some(&id), Some("backups"))?;
    load(&app, &id)?;
    Ok(Json(found(&app, &id, &bid)?))
}

#[derive(Deserialize)]
struct PatchIn {
    name: Option<String>,
    locked: Option<bool>,
}

async fn patch(State(app): St, Path((id, bid)): Path<(String, String)>, Query(q): Query<WaitQuery>, headers: HeaderMap, Json(b): Json<PatchIn>) -> R<Json<Backup>> {
    authorize(&app, &headers, &q.token(), Some(&id), Some("backups"))?;
    load(&app, &id)?;
    let mut bk = found(&app, &id, &bid)?;
    if let Some(n) = b.name.filter(|n| !n.trim().is_empty()) {
        bk.name = n;
    }
    if let Some(l) = b.locked {
        bk.locked = l;
    }
    store(&app).update(&id, &bk)?;
    Ok(Json(bk))
}

async fn delete(State(app): St, Path((id, bid)): Path<(String, String)>, Query(q): Query<WaitQuery>, headers: HeaderMap) -> R<StatusCode> {
    authorize(&app, &headers, &q.token(), Some(&id), Some("backups"))?;
    load(&app, &id)?;
    let bk = found(&app, &id, &bid)?;
    if bk.status == Status::Creating {
        return Err(err(StatusCode::CONFLICT, "this backup is still being created"));
    }
    if bk.locked && !q.force {
        return Err(err(StatusCode::CONFLICT, "this backup is locked; unlock it or pass force=true"));
    }
    store(&app).remove(&id, &bk).await?;
    app.bus.publish("backup.deleted", &id, json!({ "backup": bid }));
    Ok(StatusCode::NO_CONTENT)
}

async fn download(State(app): St, Path((id, bid)): Path<(String, String)>, Query(q): Query<WaitQuery>, headers: HeaderMap) -> R<Response> {
    authorize(&app, &headers, &q.token(), Some(&id), Some("backups"))?;
    load(&app, &id)?;
    let bk = found(&app, &id, &bid)?;
    let reader = store(&app).open(&id, &bk).await.map_err(|e| err(StatusCode::CONFLICT, format!("{e:#}")))?;
    let stream = futures_util::stream::unfold(reader, |mut r: Reader| async move {
        match r.next().await {
            Ok(Some(b)) => Some((Ok::<_, std::io::Error>(b), r)),
            Ok(None) => None,
            Err(e) => Some((Err(std::io::Error::other(e.to_string())), r)),
        }
    });
    let mut res = Body::from_stream(stream).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/gzip"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(bk.size));
    let name: String = format!("{id}-{}.tar.gz", bk.name).chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

#[derive(Deserialize, Default)]
struct RestoreIn {
    #[serde(default)]
    truncate: bool,
}

async fn restore(State(app): St, Path((id, bid)): Path<(String, String)>, Query(q): Query<WaitQuery>, headers: HeaderMap, body: Option<Json<RestoreIn>>) -> R<Response> {
    authorize(&app, &headers, &q.token(), Some(&id), Some("backups"))?;
    let truncate = body.map(|Json(b)| b.truncate).unwrap_or(false);
    let s = load(&app, &id)?;
    let bk = found(&app, &id, &bid)?;
    if bk.status != Status::Ok {
        return Err(err(StatusCode::CONFLICT, "only completed backups can be restored"));
    }
    if crate::server::is_running(&app.docker, &id).await? {
        return Err(err(StatusCode::CONFLICT, "stop the server before restoring a backup"));
    }
    let guard = mark_busy(&app, &id)?;
    app.bus.publish("restore.started", &id, json!({ "backup": bid, "truncate": truncate }));
    let job = {
        let app = app.clone();
        async move {
            let _busy = guard;
            let l = app.layout.clone();
            let s2 = s.clone();
            tokio::task::spawn_blocking(move || l.ensure_mounted(&s2)).await??;
            let r = store(&app).restore(&s, &bk, truncate).await;
            match &r {
                Ok(v) => app.bus.publish("restore.completed", &s.spec.id, json!({ "backup": bk.id, "restored": v["restored"] })),
                Err(e) => app.bus.publish("restore.failed", &s.spec.id, json!({ "backup": bk.id, "error": format!("{e:#}") })),
            }
            r
        }
    };
    if q.wait {
        let v = job.await.map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
        return Ok(Json(v).into_response());
    }
    tokio::spawn(job);
    Ok((StatusCode::ACCEPTED, Json(json!({ "accepted": true }))).into_response())
}

#[derive(Deserialize)]
struct HistoryQuery {
    range: Option<String>,
    token: Option<String>,
}

async fn history(State(app): St, Path(id): Path<String>, Query(q): Query<HistoryQuery>, headers: HeaderMap) -> R<Json<Value>> {
    authorize(&app, &headers, &TokenQuery { token: q.token.clone() }, Some(&id), Some("stats"))?;
    load(&app, &id)?;
    let m = app.metrics.as_ref().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "metrics are not collected"))?;
    let range = q.range.unwrap_or_else(|| "1h".into());
    let (interval, points) = m.history(&id, &range).ok_or_else(|| err(StatusCode::BAD_REQUEST, "range must be 1h or 24h"))?;
    Ok(Json(json!({ "range": range, "interval": interval, "points": points })))
}

async fn prometheus(State(app): St, headers: HeaderMap) -> R<Response> {
    node_only(&app, &headers)?;
    let m = app.metrics.as_ref().ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "metrics are not collected"))?;
    let body = m.prometheus(&app.cfg).await;
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], body).into_response())
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/servers/{id}/backups", get(list).post(create))
        .route("/api/servers/{id}/backups/{bid}", get(get_one).patch(patch).delete(delete))
        .route("/api/servers/{id}/backups/{bid}/download", get(download))
        .route("/api/servers/{id}/backups/{bid}/restore", post(restore))
        .route("/api/servers/{id}/stats/history", get(history))
        .route("/metrics", get(prometheus))
}
