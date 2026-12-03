//! Background sync with the Design Desk server. The merge rules are in
//! `design_desk_core::sync`; this sends and receives, and tells the UI how it went.
//!
//! It syncs on start, a moment after every local change, and every 30 seconds, so
//! edits made on another device show up without restarting.

use design_desk_core::{
    db::{Db, Res},
    sync::{self, SyncRequest, SyncResponse},
};
use serde::{Deserialize, Serialize};
use std::{sync::Mutex, time::Duration};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;

const EVERY: Duration = Duration::from_secs(30);
/// Wait this long after a change before syncing, so typing becomes one sync, not dozens.
const SETTLE: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Serialize, Default)]
pub struct Status {
    /// off | syncing | ok | offline | error
    pub state: String,
    pub message: String,
    pub server_url: Option<String>,
    pub last_synced: Option<String>,
    /// Rows with changes the server hasn't got yet.
    pub pending: i64,
}

pub struct Syncer {
    poke: Notify,
    status: Mutex<Status>,
    http: reqwest::Client,
}

impl Syncer {
    pub fn new() -> Self {
        Syncer {
            poke: Notify::new(),
            status: Mutex::new(Status { state: "off".into(), ..Default::default() }),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .connect_timeout(Duration::from_secs(8))
                .user_agent("design-desk")
                .build()
                .expect("http client"),
        }
    }
    /// Ask for a sync soon (after a local change).
    pub fn poke(&self) { self.poke.notify_one(); }
}

fn db_lock(app: &AppHandle) -> Res<std::sync::MutexGuard<'_, rusqlite::Connection>> {
    app.state::<Db>().inner().0.lock().map_err(|_| "database lock poisoned".to_string())
}

fn base(url: &str) -> String { url.trim().trim_end_matches('/').to_string() }

fn now_iso() -> String {
    // Seconds since 1970 is enough for "synced N minutes ago"; the UI formats it.
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    s.to_string()
}

fn publish(app: &AppHandle, f: impl FnOnce(&mut Status)) {
    let syncer = app.state::<Syncer>();
    let snapshot = {
        let mut st = syncer.status.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut st);
        if let Ok(conn) = db_lock(app) {
            st.pending = sync::pending_rows(&conn).unwrap_or(0);
            st.server_url = sync::get_state(&conn, "server_url").ok().flatten();
            st.last_synced = sync::get_state(&conn, "last_synced").ok().flatten();
        }
        st.clone()
    };
    let _ = app.emit("dd://sync-status", snapshot);
}

pub fn status(app: &AppHandle) -> Status {
    publish(app, |_| {});
    app.state::<Syncer>().status.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

fn describe(err: &reqwest::Error) -> (&'static str, String) {
    if err.is_connect() || err.is_timeout() {
        ("offline", "Can't reach the server. Changes are kept and will sync when it's back.".into())
    } else {
        ("error", format!("Sync failed: {err}"))
    }
}

async fn http_error(resp: reqwest::Response) -> String {
    let code = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if code == reqwest::StatusCode::UNAUTHORIZED { "The server rejected the token.".into() } else { format!("Server error {code}: {body}") }
}

/// One sync: send this device's changes, apply what comes back.
async fn sync_once(app: &AppHandle) {
    let prepared = (|| -> Res<Option<(String, String, SyncRequest, i64)>> {
        let conn = db_lock(app)?;
        let (Some(url), Some(token)) = (sync::get_state(&conn, "server_url")?, sync::get_state(&conn, "token")?) else { return Ok(None) };
        let since = sync::get_state(&conn, "since")?.and_then(|s| s.parse().ok()).unwrap_or(0);
        let (changes, upto) = sync::pending(&conn)?;
        Ok(Some((url, token, SyncRequest { since, changes }, upto)))
    })();
    let (url, token, req, upto) = match prepared {
        Ok(Some(p)) => p,
        Ok(None) => return publish(app, |s| { s.state = "off".into(); s.message.clear(); }),
        Err(e) => return publish(app, |s| { s.state = "error".into(); s.message = e; }),
    };
    publish(app, |s| s.state = "syncing".into());

    let http = &app.state::<Syncer>().http;
    let sent = http.post(format!("{}/api/sync", base(&url))).bearer_auth(&token).json(&req).send().await;
    let resp = match sent {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => { let m = http_error(r).await; return publish(app, |s| { s.state = "error".into(); s.message = m; }); }
        Err(e) => { let (st, m) = describe(&e); return publish(app, |s| { s.state = st.into(); s.message = m; }); }
    };
    let body: SyncResponse = match resp.json().await {
        Ok(b) => b,
        Err(e) => return publish(app, |s| { s.state = "error".into(); s.message = format!("Unexpected reply from the server: {e}"); }),
    };

    let applied = (|| -> Res<usize> {
        let mut conn = db_lock(app)?;
        sync::ack(&conn, upto)?;
        let n = sync::apply_remote(&mut conn, &body.changes)?;
        sync::set_state(&conn, "since", Some(&body.seq.to_string()))?;
        sync::set_state(&conn, "last_synced", Some(&now_iso()))?;
        Ok(n)
    })();
    match applied {
        Ok(n) => {
            if n > 0 { let _ = app.emit("dd://changed", n); }
            let note = if body.rejected > 0 { format!("{} change(s) were dropped because the row was deleted on another device.", body.rejected) } else { String::new() };
            publish(app, |s| { s.state = "ok".into(); s.message = note; });
        }
        Err(e) => publish(app, |s| { s.state = "error".into(); s.message = e; }),
    }
}

/// Runs for the life of the app.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            sync_once(&app).await;
            let syncer = app.state::<Syncer>();
            tokio::select! {
                _ = syncer.poke.notified() => tokio::time::sleep(SETTLE).await,
                _ = tokio::time::sleep(EVERY) => {}
            }
        }
    });
}

#[derive(Serialize)]
pub struct Connected {
    /// uploaded: this device's data went to an empty server.
    /// downloaded: the server's data replaced this device's (see `backup`).
    /// needs_confirm: the server has data and so does this device; ask before replacing it.
    pub action: String,
    pub backup: Option<String>,
}

#[derive(Deserialize)]
struct ServerStatus { empty: bool }

/// Joins a server. The first device to join uploads its data; every later device takes the
/// server's copy, after backing its own up next to the database.
pub async fn connect(app: &AppHandle, url: String, token: String, replace_local: bool) -> Res<Connected> {
    let url = base(&url);
    if !(url.starts_with("https://") || url.starts_with("http://")) { return Err("The server address should start with https://".into()); }
    let token = token.trim().to_string();
    let resp = app.state::<Syncer>().http.get(format!("{url}/api/status")).bearer_auth(&token).send().await
        .map_err(|e| format!("Can't reach {url}: {e}"))?;
    if !resp.status().is_success() { return Err(http_error(resp).await); }
    let server: ServerStatus = resp.json().await.map_err(|_| format!("{url} doesn't look like a Design Desk server"))?;

    let data_path = app.state::<crate::commands::DataPath>().0.clone();
    let result = {
        let conn = db_lock(app)?;
        let result = if server.empty {
            // Whatever is in the outbox is part of "everything" now.
            sync::ack(&conn, i64::MAX)?;
            sync::queue_everything(&conn)?;
            Connected { action: "uploaded".into(), backup: None }
        } else {
            let has_content: i64 = conn.query_row(
                "SELECT (SELECT COUNT(*) FROM projects)+(SELECT COUNT(*) FROM notes)+(SELECT COUNT(*) FROM ideas)+(SELECT COUNT(*) FROM decisions)",
                [], |r| r.get(0)).map_err(|e| e.to_string())?;
            if has_content > 0 && !replace_local {
                return Ok(Connected { action: "needs_confirm".into(), backup: None });
            }
            let day: String = conn.query_row("SELECT strftime('%Y-%m-%d-%H%M%S','now')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            let backup = data_path.with_file_name(format!("design-desk-before-sync-{day}.db"));
            conn.execute("VACUUM INTO ?", [backup.to_string_lossy()]).map_err(|e| format!("Couldn't back up this device's data first, so nothing was changed: {e}"))?;
            sync::clear_local(&conn)?;
            Connected { action: "downloaded".into(), backup: Some(backup.to_string_lossy().to_string()) }
        };
        sync::set_state(&conn, "server_url", Some(&url))?;
        sync::set_state(&conn, "token", Some(&token))?;
        sync::set_state(&conn, "since", Some("0"))?;
        result
    };
    if result.action == "downloaded" { let _ = app.emit("dd://changed", 0); }
    sync_once(app).await;
    Ok(result)
}

/// Stops syncing. This device keeps its data.
pub fn disconnect(app: &AppHandle) -> Res<()> {
    {
        let conn = db_lock(app)?;
        for k in ["server_url", "token", "since", "last_synced"] { sync::set_state(&conn, k, None)?; }
        sync::ack(&conn, i64::MAX)?;
    }
    publish(app, |s| { s.state = "off".into(); s.message.clear(); });
    Ok(())
}
