//! Design Desk sync server: holds the shared copy of the data and swaps changes with devices.
//! The merge rules live in `design_desk_core::sync`; this is the HTTP shell around them.
//!
//! Settings (environment variables):
//! - `DD_TOKEN`   required. The secret every device sends. At least 32 characters.
//! - `DD_DB`      database file. Default `/data/design-desk.db`.
//! - `DD_ADDR`    listen address. Default `0.0.0.0:8080`.
//! - `DD_BACKUPS` folder for daily copies of the database (last 14 kept). Default: a
//!                `backups` folder next to the database. Set it to `off` to disable.
//!
//! `design-desk-server healthcheck` checks a running server (for Docker).
//!
//! Endpoints (all but /health need `Authorization: Bearer <DD_TOKEN>`):
//! - `GET  /health`      "ok"
//! - `GET  /api/status`  `{"empty": bool, "seq": n}`
//! - `POST /api/sync`    body `SyncRequest`, returns `SyncResponse`

use axum::{
    extract::{DefaultBodyLimit, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use design_desk_core::sync::{server, SyncRequest};
use rusqlite::Connection;
use std::{path::PathBuf, sync::{Arc, Mutex}, time::Duration};
use subtle::ConstantTimeEq;

struct App {
    db: Mutex<Connection>,
    token: String,
}

type Shared = Arc<App>;

struct Error(StatusCode, String);
impl IntoResponse for Error {
    fn into_response(self) -> Response { (self.0, self.1).into_response() }
}
fn internal(msg: impl ToString) -> Error {
    let m = msg.to_string();
    eprintln!("error: {m}");
    Error(StatusCode::INTERNAL_SERVER_ERROR, m)
}

/// Runs database work off the async threads.
async fn with_db<T: Send + 'static>(app: &Shared, f: impl FnOnce(&mut Connection) -> Result<T, String> + Send + 'static) -> Result<T, Error> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = app.db.lock().map_err(|_| "database lock poisoned".to_string())?;
        f(&mut conn)
    })
    .await
    .map_err(internal)?
    .map_err(internal)
}

async fn require_token(State(app): State<Shared>, req: Request, next: Next) -> Result<Response, Error> {
    let sent = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !bool::from(sent.as_bytes().ct_eq(app.token.as_bytes())) {
        // Slow down guessing.
        tokio::time::sleep(Duration::from_millis(400)).await;
        return Err(Error(StatusCode::UNAUTHORIZED, "wrong or missing token".into()));
    }
    Ok(next.run(req).await)
}

async fn status(State(app): State<Shared>) -> Result<impl IntoResponse, Error> {
    let (empty, seq) = with_db(&app, |c| Ok((server::is_empty(c)?, server::seq(c)?))).await?;
    Ok(Json(serde_json::json!({ "empty": empty, "seq": seq })))
}

async fn sync(State(app): State<Shared>, Json(req): Json<SyncRequest>) -> Result<impl IntoResponse, Error> {
    let resp = with_db(&app, move |c| server::sync(c, req)).await?;
    Ok(Json(resp))
}

fn router(app: Shared) -> Router {
    let api = Router::new()
        .route("/status", get(status))
        .route("/sync", post(sync))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_token));
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .nest("/api", api)
        // Images live inside rows as data URLs, so a first upload can be large.
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .with_state(app)
}

/// Copies the database to `dir` once a day, keeping the last 14 copies.
fn backup(app: &App, dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let conn = app.db.lock().map_err(|_| "database lock poisoned")?;
    let day: String = conn.query_row("SELECT strftime('%Y-%m-%d','now')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let path = dir.join(format!("design-desk-{day}.db"));
    if path.exists() { return Ok(()); }
    conn.execute("VACUUM INTO ?", [path.to_string_lossy()]).map_err(|e| e.to_string())?;
    drop(conn);
    let mut old: Vec<PathBuf> = std::fs::read_dir(dir).map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("design-desk-") && n.ends_with(".db")))
        .collect();
    old.sort();
    let extra = old.len().saturating_sub(14);
    for p in &old[..extra] { let _ = std::fs::remove_file(p); }
    println!("backed up to {}", path.display());
    Ok(())
}

/// `design-desk-server healthcheck`: exit 0 if the running server answers /health. Used by
/// Docker, whose image has no curl.
fn healthcheck(addr: &str) -> ! {
    use std::io::{Read, Write};
    let port = addr.rsplit(':').next().unwrap_or("8080");
    let ok = (|| -> std::io::Result<bool> {
        let mut s = std::net::TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().map_err(std::io::Error::other)?, Duration::from_secs(3))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
        let mut reply = String::new();
        s.read_to_string(&mut reply)?;
        Ok(reply.starts_with("HTTP/1.0 200") || reply.starts_with("HTTP/1.1 200"))
    })().unwrap_or(false);
    std::process::exit(if ok { 0 } else { 1 })
}

#[tokio::main]
async fn main() {
    let env = |k: &str, d: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| d.to_string());
    if std::env::args().nth(1).as_deref() == Some("healthcheck") { healthcheck(&env("DD_ADDR", "0.0.0.0:8080")); }
    let token = env("DD_TOKEN", "");
    if token.len() < 32 {
        eprintln!("DD_TOKEN must be set to a secret of at least 32 characters (try: openssl rand -hex 32)");
        std::process::exit(2);
    }
    let db_path = PathBuf::from(env("DD_DB", "/data/design-desk.db"));
    if let Some(dir) = db_path.parent() { let _ = std::fs::create_dir_all(dir); }
    let conn = server::open(&db_path).unwrap_or_else(|e| { eprintln!("cannot open {}: {e}", db_path.display()); std::process::exit(1) });
    let app = Arc::new(App { db: Mutex::new(conn), token });

    let backups = env("DD_BACKUPS", "");
    if backups != "off" {
        let dir = if backups.is_empty() { db_path.parent().unwrap_or(std::path::Path::new(".")).join("backups") } else { PathBuf::from(backups) };
        let app = app.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(60 * 60));
            loop {
                every.tick().await;
                let (app, dir) = (app.clone(), dir.clone());
                if let Ok(Err(e)) = tokio::task::spawn_blocking(move || backup(&app, &dir)).await { eprintln!("backup failed: {e}"); }
            }
        });
    }

    let addr = env("DD_ADDR", "0.0.0.0:8080");
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap_or_else(|e| { eprintln!("cannot listen on {addr}: {e}"); std::process::exit(1) });
    println!("Design Desk server on {addr}, data in {}", db_path.display());
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
        })
        .await
        .expect("server error");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const TOKEN: &str = "test-token-0123456789abcdef0123456789";

    fn app() -> Router {
        router(Arc::new(App { db: Mutex::new(server::open_in_memory().unwrap()), token: TOKEN.into() }))
    }

    async fn call(app: &Router, method: &str, path: &str, token: Option<&str>, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(t) = token { req = req.header(header::AUTHORIZATION, format!("Bearer {t}")); }
        let req = match body {
            Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }.unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    #[tokio::test]
    async fn health_is_open_but_the_api_needs_the_token() {
        let app = app();
        assert_eq!(call(&app, "GET", "/health", None, None).await.0, StatusCode::OK);
        assert_eq!(call(&app, "GET", "/api/status", None, None).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&app, "GET", "/api/status", Some("wrong"), None).await.0, StatusCode::UNAUTHORIZED);
        let (s, body) = call(&app, "GET", "/api/status", Some(TOKEN), None).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["empty"], true);
        let (s, _) = call(&app, "POST", "/api/sync", Some("nope"), Some(serde_json::json!({"since":0,"changes":[]}))).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn sync_round_trip_over_http() {
        let app = app();
        let note = serde_json::json!({"tbl":"notes","id":"42","fields":{
            "title":{"v":"Hello","ts":1},"created_at":{"v":"2026-12-03T00:00:00Z","ts":1},"updated_at":{"v":"2026-12-03T00:00:00Z","ts":1}}});
        let (s, body) = call(&app, "POST", "/api/sync", Some(TOKEN), Some(serde_json::json!({"since":0,"changes":[note]}))).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["rejected"], 0);
        assert_eq!(body["changes"][0]["fields"]["title"]["v"], "Hello");
        let (_, st) = call(&app, "GET", "/api/status", Some(TOKEN), None).await;
        assert_eq!(st["empty"], false);
        // nothing new after the latest sequence number
        let seq = body["seq"].as_i64().unwrap();
        let (_, again) = call(&app, "POST", "/api/sync", Some(TOKEN), Some(serde_json::json!({"since":seq,"changes":[]}))).await;
        assert_eq!(again["changes"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn daily_backup_is_written_once_and_pruned() {
        let dir = std::env::temp_dir().join(format!("dd-backup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for d in 1..=15 { std::fs::write(dir.join(format!("design-desk-2000-01-{d:02}.db")), b"old").unwrap(); }
        let app = App { db: Mutex::new(server::open_in_memory().unwrap()), token: TOKEN.into() };
        backup(&app, &dir).unwrap();
        backup(&app, &dir).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names.len(), 14);
        assert!(!names.contains(&"design-desk-2000-01-01.db".to_string()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
