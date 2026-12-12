use crate::api::{App, ApiError, R, TokenQuery, authorize, err, load};
use crate::spec::Server;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

type St = State<Arc<App>>;

const OP_TIMEOUT: Duration = Duration::from_secs(60);
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(1800);

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
    token: Option<String>,
}

impl PathQuery {
    fn token(&self) -> TokenQuery {
        TokenQuery { token: self.token.clone() }
    }

    fn path(&self) -> String {
        self.path.clone().unwrap_or_else(|| "/".into())
    }
}

async fn prepare(app: &Arc<App>, headers: &HeaderMap, q: &TokenQuery, id: &str, scope: &str) -> R<Server> {
    authorize(app, headers, q, Some(id), Some(scope))?;
    let s = load(app, id)?;
    let l = app.layout.clone();
    let s2 = s.clone();
    tokio::task::spawn_blocking(move || l.ensure_mounted(&s2)).await.map_err(|e| anyhow::anyhow!(e))??;
    Ok(s)
}

fn helper_error(stderr: &[u8]) -> ApiError {
    let v: Value = serde_json::from_slice(stderr).unwrap_or(Value::Null);
    let code = v["status"].as_u64().and_then(|c| StatusCode::from_u16(c as u16).ok()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let msg = v["error"].as_str().map(str::to_string).unwrap_or_else(|| String::from_utf8_lossy(stderr).trim().to_string());
    err(code, if msg.is_empty() { "file operation failed".into() } else { msg })
}

async fn op(s: &Server, args: &[&str], timeout: Duration) -> R<Value> {
    let (mut cmd, _slot) = crate::jail::command(s, args)?;
    let child = cmd.spawn().map_err(anyhow::Error::from)?;
    let out = tokio::time::timeout(timeout, child.wait_with_output()).await.map_err(|_| err(StatusCode::GATEWAY_TIMEOUT, "file operation timed out"))?.map_err(anyhow::Error::from)?;
    if !out.status.success() {
        return Err(helper_error(&out.stderr));
    }
    Ok(serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
}

fn reply(v: Value) -> Response {
    if v.is_null() { StatusCode::NO_CONTENT.into_response() } else { Json(v).into_response() }
}

async fn list(State(app): St, Path(id): Path<String>, Query(q): Query<PathQuery>, headers: HeaderMap) -> R<Response> {
    let s = prepare(&app, &headers, &q.token(), &id, "files.read").await?;
    Ok(reply(op(&s, &["list", &q.path()], OP_TIMEOUT).await?))
}

async fn stat(State(app): St, Path(id): Path<String>, Query(q): Query<PathQuery>, headers: HeaderMap) -> R<Response> {
    let s = prepare(&app, &headers, &q.token(), &id, "files.read").await?;
    Ok(reply(op(&s, &["stat", &q.path()], OP_TIMEOUT).await?))
}

async fn download(State(app): St, Path(id): Path<String>, Query(q): Query<PathQuery>, headers: HeaderMap) -> R<Response> {
    let s = prepare(&app, &headers, &q.token(), &id, "files.read").await?;
    let path = q.path();
    let (mut cmd, slot) = crate::jail::command(&s, &["read", &path])?;
    let mut child = cmd.spawn().map_err(anyhow::Error::from)?;
    let mut stdout = BufReader::new(child.stdout.take().ok_or_else(|| anyhow::anyhow!("no stdout"))?);
    let mut first = String::new();
    stdout.read_line(&mut first).await.map_err(anyhow::Error::from)?;
    let Some(len) = first.trim().strip_prefix("OK ").and_then(|n| n.parse::<u64>().ok()) else {
        let mut e = Vec::new();
        if let Some(mut se) = child.stderr.take() {
            let _ = se.read_to_end(&mut e).await;
        }
        let _ = child.wait().await;
        return Err(helper_error(&e));
    };
    let stream = futures_util::stream::unfold((stdout, child, slot), |(mut r, child, slot)| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match r.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)), (r, child, slot)))
            }
            Err(e) => Some((Err(e), (r, child, slot))),
        }
    });
    let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().replace(['"', '\\', '\r', '\n'], "_")).unwrap_or_else(|| "download".into());
    let mut res = Body::from_stream(stream).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

async fn upload(State(app): St, Path(id): Path<String>, Query(q): Query<PathQuery>, headers: HeaderMap, body: Body) -> R<Response> {
    let s = prepare(&app, &headers, &q.token(), &id, "files").await?;
    let path = q.path.clone().ok_or_else(|| err(StatusCode::BAD_REQUEST, "path is required"))?;
    let (mut cmd, _slot) = crate::jail::command(&s, &["write", &path])?;
    cmd.stdin(Stdio::piped());
    let mut child = cmd.spawn().map_err(anyhow::Error::from)?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin"))?;
    let mut data = body.into_data_stream();
    let mut aborted = None;
    while let Some(chunk) = data.next().await {
        match chunk {
            Ok(c) => {
                if stdin.write_all(&c).await.is_err() {
                    break;
                }
            }
            Err(e) => {
                aborted = Some(e.to_string());
                break;
            }
        }
    }
    if let Some(e) = aborted {
        let _ = child.kill().await;
        let p = crate::fsops::clean(path.as_bytes());
        let tmp = p.with_file_name(format!(".{}.moat-upload", p.file_name().unwrap_or_default().to_string_lossy()));
        let _ = op(&s, &["delete", &tmp.to_string_lossy()], OP_TIMEOUT).await;
        return Err(err(StatusCode::BAD_REQUEST, format!("upload interrupted: {e}")));
    }
    drop(stdin);
    let out = child.wait_with_output().await.map_err(anyhow::Error::from)?;
    if !out.status.success() {
        return Err(helper_error(&out.stderr));
    }
    Ok(reply(serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)))
}

#[derive(Deserialize)]
struct PathIn {
    path: String,
}

#[derive(Deserialize)]
struct RenameIn {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct PathsIn {
    paths: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ModeIn {
    Num(u32),
    Str(String),
}

#[derive(Deserialize)]
struct ChmodIn {
    path: String,
    mode: ModeIn,
}

#[derive(Deserialize)]
struct CompressIn {
    paths: Vec<String>,
    dest: String,
}

#[derive(Deserialize)]
struct DecompressIn {
    path: String,
    dest: Option<String>,
}

async fn mkdir(State(app): St, Path(id): Path<String>, Query(q): Query<TokenQuery>, headers: HeaderMap, Json(b): Json<PathIn>) -> R<Response> {
    let s = prepare(&app, &headers, &q, &id, "files").await?;
    Ok(reply(op(&s, &["mkdir", &b.path], OP_TIMEOUT).await?))
}

async fn rename(State(app): St, Path(id): Path<String>, Query(q): Query<TokenQuery>, headers: HeaderMap, Json(b): Json<RenameIn>) -> R<Response> {
    let s = prepare(&app, &headers, &q, &id, "files").await?;
    Ok(reply(op(&s, &["rename", &b.from, &b.to], OP_TIMEOUT).await?))
}

async fn delete(State(app): St, Path(id): Path<String>, Query(q): Query<TokenQuery>, headers: HeaderMap, Json(b): Json<PathsIn>) -> R<Response> {
    let s = prepare(&app, &headers, &q, &id, "files").await?;
    if b.paths.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "paths must not be empty"));
    }
    let mut args = vec!["delete"];
    args.extend(b.paths.iter().map(String::as_str));
    Ok(reply(op(&s, &args, ARCHIVE_TIMEOUT).await?))
}

async fn chmod(State(app): St, Path(id): Path<String>, Query(q): Query<TokenQuery>, headers: HeaderMap, Json(b): Json<ChmodIn>) -> R<Response> {
    let s = prepare(&app, &headers, &q, &id, "files").await?;
    let mode = match b.mode {
        ModeIn::Num(n) => n.to_string(),
        ModeIn::Str(s) => s,
    };
    Ok(reply(op(&s, &["chmod", &mode, &b.path], OP_TIMEOUT).await?))
}

async fn compress(State(app): St, Path(id): Path<String>, Query(q): Query<TokenQuery>, headers: HeaderMap, Json(b): Json<CompressIn>) -> R<Response> {
    let s = prepare(&app, &headers, &q, &id, "files").await?;
    if b.paths.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "paths must not be empty"));
    }
    let mut args = vec!["compress", b.dest.as_str()];
    args.extend(b.paths.iter().map(String::as_str));
    Ok(reply(op(&s, &args, ARCHIVE_TIMEOUT).await?))
}

async fn decompress(State(app): St, Path(id): Path<String>, Query(q): Query<TokenQuery>, headers: HeaderMap, Json(b): Json<DecompressIn>) -> R<Response> {
    let s = prepare(&app, &headers, &q, &id, "files").await?;
    let dest = b.dest.unwrap_or_else(|| crate::fsops::clean(b.path.as_bytes()).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()));
    Ok(reply(op(&s, &["decompress", &b.path, &dest], ARCHIVE_TIMEOUT).await?))
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/servers/{id}/files", get(list))
        .route("/api/servers/{id}/files/stat", get(stat))
        .route("/api/servers/{id}/files/content", get(download).put(upload))
        .route("/api/servers/{id}/files/mkdir", post(mkdir))
        .route("/api/servers/{id}/files/rename", post(rename))
        .route("/api/servers/{id}/files/delete", post(delete))
        .route("/api/servers/{id}/files/chmod", post(chmod))
        .route("/api/servers/{id}/files/compress", post(compress))
        .route("/api/servers/{id}/files/decompress", post(decompress))
}
