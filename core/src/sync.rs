//! Sync between devices through a server.
//!
//! Every device keeps its own full copy of the data, so the app works offline, and swaps
//! changes with the server when it can reach it.
//!
//! - **Recording.** Triggers write every local change to `_outbox` as (table, row, column,
//!   time). A deleted row is recorded with an empty column name. Changes that arrive from
//!   the server are applied while the `applying` flag is set, so they are not recorded again.
//! - **Syncing.** A device sends its outbox, with each changed field's current value, and
//!   gets back everything the server has taken in since the device last synced.
//! - **Merging is per field.** For the same field, the edit made last (by the editing
//!   device's clock) wins. Different fields of one row never conflict, so editing a
//!   project's brief on one device and its goals on another keeps both. A delete wins
//!   over any edit, and a deleted row never comes back.
//! - **The server** stores the same tables plus `_meta`: per field, the time of the edit it
//!   holds and a sequence number, so a device can ask for "everything after number N".

use crate::db::{self, e, to_sql, Res};
use rusqlite::{params, types::Value as Sql, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// Synced tables and their key column, parents before children so inserts keep
/// foreign keys happy.
pub const TABLES: &[(&str, &str)] = &[
    ("projects", "id"),
    ("process_stages", "id"),
    ("process_items", "id"),
    ("project_links", "id"),
    ("decisions", "id"),
    ("resources", "id"),
    ("ideas", "id"),
    ("notes", "id"),
    ("settings", "key"),
];

/// Columns that only mean something on one device, such as a folder path on this computer.
const LOCAL_COLUMNS: &[(&str, &str)] = &[("projects", "folder")];
/// Settings that belong to one device.
const LOCAL_SETTINGS: &[&str] = &["seeded"];

const NOW_MS: &str = "CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)";
const NOT_APPLYING: &str = "NOT EXISTS (SELECT 1 FROM _flags WHERE name = 'applying')";

/// One edited field: its value now and when it was edited (ms since 1970, editing device's clock).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub v: Value,
    pub ts: i64,
}

/// Everything that changed about one row. `deleted` holds when it was deleted;
/// otherwise `fields` holds the changed fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub tbl: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Field>,
}

/// What a device sends: its changes, and the last server sequence number it has seen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncRequest {
    pub since: i64,
    pub changes: Vec<Change>,
}

/// What the server sends back: everything after `since`, and the number to ask from next time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncResponse {
    pub seq: i64,
    pub changes: Vec<Change>,
    /// How many of the device's changes the server could not use (unknown table, a row
    /// that was deleted elsewhere, ...). They are dropped, not retried.
    #[serde(default)]
    pub rejected: usize,
}

// ---------- shared helpers ----------

fn table(name: &str) -> Option<(usize, &'static str, &'static str)> {
    TABLES.iter().enumerate().find(|(_, (t, _))| *t == name).map(|(i, (t, k))| (i, *t, *k))
}

/// The columns that sync for a table: everything except its key and device-only columns.
pub fn synced_columns(conn: &Connection, tbl: &str) -> Res<Vec<String>> {
    let (_, tbl, key) = table(tbl).ok_or_else(|| format!("not a synced table: {tbl}"))?;
    Ok(db::columns(conn, tbl)?
        .into_iter()
        .filter(|c| c != key && !LOCAL_COLUMNS.contains(&(tbl, c.as_str())))
        .collect())
}

/// A row key as SQL: tables keyed by `id` use integers, `settings` uses text.
fn key_sql(key: &str, id: &str) -> Option<Sql> {
    if key == "id" { id.parse::<i64>().ok().filter(|n| *n > 0).map(Sql::Integer) } else { Some(Sql::Text(id.to_string())) }
}

fn is_local_row(tbl: &str, id: &str) -> bool {
    tbl == "settings" && LOCAL_SETTINGS.contains(&id)
}

fn exists(conn: &Connection, tbl: &str, key: &str, id: &Sql) -> Res<bool> {
    conn.query_row(&format!("SELECT 1 FROM {tbl} WHERE {key}=?"), [id], |_| Ok(()))
        .optional().map_err(e).map(|r| r.is_some())
}

/// Writes fields to a row, creating it if needed. Returns false if a new row could not be
/// created because a required field was missing.
fn write_row(conn: &Connection, tbl: &str, key: &str, id: &Sql, fields: &[(&String, &Value)]) -> Res<bool> {
    if fields.is_empty() { return Ok(true); }
    if exists(conn, tbl, key, id)? {
        let sets: Vec<String> = fields.iter().map(|(c, _)| format!("{c}=?")).collect();
        let mut ps: Vec<Sql> = fields.iter().map(|(_, v)| to_sql(v)).collect();
        ps.push(id.clone());
        conn.execute(&format!("UPDATE {tbl} SET {} WHERE {key}=?", sets.join(",")), rusqlite::params_from_iter(ps)).map_err(e)?;
        Ok(true)
    } else {
        let names: Vec<&str> = std::iter::once(key).chain(fields.iter().map(|(c, _)| c.as_str())).collect();
        let marks = vec!["?"; names.len()].join(",");
        let ps: Vec<Sql> = std::iter::once(id.clone()).chain(fields.iter().map(|(_, v)| to_sql(v))).collect();
        // OR IGNORE: a missing NOT NULL field skips the row instead of failing the whole sync.
        let n = conn.execute(&format!("INSERT OR IGNORE INTO {tbl} ({}) VALUES ({marks})", names.join(",")), rusqlite::params_from_iter(ps)).map_err(e)?;
        Ok(n == 1)
    }
}

/// Rows whose parent no longer exists (a step added offline to a project deleted
/// elsewhere). Foreign keys are checked at commit, so these are found and removed first.
fn orphans(conn: &Connection) -> Res<Vec<(String, i64)>> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check").map_err(e)?;
    let mut out: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))
        .map_err(e)?
        .filter_map(|r| r.ok())
        .filter_map(|(t, id)| id.map(|id| (t, id)))
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

fn sort_changes(changes: &mut [Change]) {
    changes.sort_by_key(|c| table(&c.tbl).map(|(i, _, _)| i).unwrap_or(usize::MAX));
}

// ---------- device side ----------

/// Creates the triggers that record local changes. Run on every start, so a new column in
/// a migration is picked up automatically.
pub fn install_triggers(conn: &Connection) -> Res<()> {
    let mut sql = String::new();
    for (tbl, key) in TABLES {
        let cols = synced_columns(conn, tbl)?;
        let local = |row: &str| -> String {
            if *tbl != "settings" { return String::new(); }
            let names: Vec<String> = LOCAL_SETTINGS.iter().map(|k| format!("'{k}'")).collect();
            format!(" AND {row}.key NOT IN ({})", names.join(","))
        };
        let inserts: Vec<String> = cols.iter().map(|c| format!("('{tbl}', NEW.{key}, '{c}', {NOW_MS})")).collect();
        let updates: Vec<String> = cols.iter()
            .map(|c| format!("SELECT '{tbl}', NEW.{key}, '{c}', {NOW_MS} WHERE OLD.{c} IS NOT NEW.{c}"))
            .collect();
        sql += &format!(
            "DROP TRIGGER IF EXISTS _sync_ins_{tbl};
             CREATE TRIGGER _sync_ins_{tbl} AFTER INSERT ON {tbl} WHEN {NOT_APPLYING}{ni} BEGIN
                INSERT INTO _outbox (tbl,row_id,col,ts) VALUES {ins};
             END;
             DROP TRIGGER IF EXISTS _sync_upd_{tbl};
             CREATE TRIGGER _sync_upd_{tbl} AFTER UPDATE ON {tbl} WHEN {NOT_APPLYING}{ni} BEGIN
                INSERT INTO _outbox (tbl,row_id,col,ts) {upd};
             END;
             DROP TRIGGER IF EXISTS _sync_del_{tbl};
             CREATE TRIGGER _sync_del_{tbl} AFTER DELETE ON {tbl} WHEN {NOT_APPLYING}{od} BEGIN
                INSERT INTO _outbox (tbl,row_id,col,ts) VALUES ('{tbl}', OLD.{key}, '', {NOW_MS});
             END;\n",
            ni = local("NEW"), od = local("OLD"),
            ins = inserts.join(", "), upd = updates.join(" UNION ALL "),
        );
    }
    conn.execute_batch(&sql).map_err(e)
}

/// The changes waiting to be sent, and the outbox position they go up to (pass it to [`ack`]
/// once the server has them).
pub fn pending(conn: &Connection) -> Res<(Vec<Change>, i64)> {
    let mut stmt = conn
        .prepare("SELECT tbl, row_id, col, MAX(ts), MAX(seq) FROM _outbox GROUP BY tbl, row_id, col ORDER BY MIN(seq)")
        .map_err(e)?;
    let rows: Vec<(String, String, String, i64, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)?;
    let upto = rows.iter().map(|r| r.4).max().unwrap_or(0);

    // (tbl, id) -> (deleted at, {col: ts})
    let mut by_row: BTreeMap<(String, String), (Option<i64>, BTreeMap<String, i64>)> = BTreeMap::new();
    for (tbl, id, col, ts, _) in rows {
        let entry = by_row.entry((tbl, id)).or_default();
        if col.is_empty() { entry.0 = Some(ts); } else { entry.1.insert(col, ts); }
    }

    let mut out = vec![];
    for ((tbl, id), (deleted, cols)) in by_row {
        let Some((_, t, key)) = table(&tbl) else { continue };
        if let Some(ts) = deleted {
            out.push(Change { tbl, id, deleted: Some(ts), fields: BTreeMap::new() });
            continue;
        }
        let Some(k) = key_sql(key, &id) else { continue };
        // The row can be gone without a delete of its own when a change from the server
        // removed its parent: nothing to send then.
        let Some(row) = db::query(conn, &format!("SELECT * FROM {t} WHERE {key}=?"), vec![k])?.into_iter().next() else { continue };
        let synced = synced_columns(conn, t)?;
        let fields: BTreeMap<String, Field> = cols
            .into_iter()
            .filter(|(c, _)| synced.contains(c))
            .filter_map(|(c, ts)| row.get(&c).map(|v| (c, Field { v: v.clone(), ts })))
            .collect();
        if !fields.is_empty() { out.push(Change { tbl, id, deleted: None, fields }); }
    }
    sort_changes(&mut out);
    Ok((out, upto))
}

/// Forgets outbox entries up to `upto` once the server has them.
pub fn ack(conn: &Connection, upto: i64) -> Res<()> {
    conn.execute("DELETE FROM _outbox WHERE seq <= ?", [upto]).map_err(e)?;
    Ok(())
}

/// How many rows have changes waiting to be sent.
pub fn pending_rows(conn: &Connection) -> Res<i64> {
    conn.query_row("SELECT COUNT(*) FROM (SELECT DISTINCT tbl, row_id FROM _outbox)", [], |r| r.get(0)).map_err(e)
}

/// Applies changes from the server. Fields this device has changed since it last sent its
/// outbox are left alone: those edits are newer and go up on the next sync. Returns how many
/// rows changed, so the UI knows whether to refresh.
pub fn apply_remote(conn: &mut Connection, changes: &[Change]) -> Res<usize> {
    let tx = conn.transaction().map_err(e)?;
    tx.execute_batch("PRAGMA defer_foreign_keys=ON; INSERT OR IGNORE INTO _flags (name) VALUES ('applying');").map_err(e)?;

    let pending: HashSet<(String, String, String)> = {
        let mut stmt = tx.prepare("SELECT DISTINCT tbl, row_id, col FROM _outbox").map_err(e)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?.collect::<Result<_, _>>().map_err(e)?
    };

    let mut sorted = changes.to_vec();
    sort_changes(&mut sorted);
    let mut changed = 0;
    for ch in &sorted {
        let Some((_, tbl, key)) = table(&ch.tbl) else { continue };
        if is_local_row(tbl, &ch.id) { continue; }
        let Some(id) = key_sql(key, &ch.id) else { continue };
        if ch.deleted.is_some() {
            changed += tx.execute(&format!("DELETE FROM {tbl} WHERE {key}=?"), [&id]).map_err(e)?;
            tx.execute("DELETE FROM _outbox WHERE tbl=? AND row_id=?", params![tbl, ch.id]).map_err(e)?;
            continue;
        }
        let synced = synced_columns(&tx, tbl)?;
        let fields: Vec<(&String, &Value)> = ch.fields.iter()
            .filter(|(c, _)| synced.contains(c) && !pending.contains(&(tbl.to_string(), ch.id.clone(), (*c).clone())))
            .map(|(c, f)| (c, &f.v))
            .collect();
        if fields.is_empty() { continue; }
        if write_row(&tx, tbl, key, &id, &fields)? { changed += 1; }
    }
    for (tbl, rowid) in orphans(&tx)? {
        changed += tx.execute(&format!("DELETE FROM {tbl} WHERE rowid=?"), [rowid]).map_err(e)?;
    }

    tx.execute("DELETE FROM _flags WHERE name='applying'", []).map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(changed)
}

/// Queues every row for sending: used once, when this device is the first to join an
/// empty server.
pub fn queue_everything(conn: &Connection) -> Res<()> {
    let tx = conn.unchecked_transaction().map_err(e)?;
    for (tbl, key) in TABLES {
        let skip = if *tbl == "settings" {
            format!(" WHERE key NOT IN ({})", LOCAL_SETTINGS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(","))
        } else { String::new() };
        for c in synced_columns(&tx, tbl)? {
            tx.execute(&format!("INSERT INTO _outbox (tbl,row_id,col,ts) SELECT '{tbl}', {key}, '{c}', {NOW_MS} FROM {tbl}{skip}"), []).map_err(e)?;
        }
    }
    tx.commit().map_err(e)
}

/// Clears this device's data so it can take the server's copy: used when joining a server
/// that already has data. Back up the database file before calling this.
pub fn clear_local(conn: &Connection) -> Res<()> {
    let tx = conn.unchecked_transaction().map_err(e)?;
    tx.execute_batch("INSERT OR IGNORE INTO _flags (name) VALUES ('applying');").map_err(e)?;
    for (tbl, _) in TABLES.iter().rev() {
        let keep = if *tbl == "settings" {
            format!(" WHERE key NOT IN ({})", LOCAL_SETTINGS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(","))
        } else { String::new() };
        tx.execute(&format!("DELETE FROM {tbl}{keep}"), []).map_err(e)?;
    }
    tx.execute_batch("DELETE FROM _outbox; DELETE FROM _flags WHERE name='applying';").map_err(e)?;
    tx.execute("DELETE FROM _sync WHERE key='since'", []).map_err(e)?;
    tx.commit().map_err(e)
}

/// This device's sync settings and progress (`server_url`, `token`, `since`, `last_synced`).
pub fn get_state(conn: &Connection, key: &str) -> Res<Option<String>> {
    conn.query_row("SELECT value FROM _sync WHERE key=?", [key], |r| r.get(0)).optional().map_err(e)
}

pub fn set_state(conn: &Connection, key: &str, value: Option<&str>) -> Res<()> {
    match value {
        Some(v) => conn.execute("INSERT INTO _sync (key,value) VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", (key, v)),
        None => conn.execute("DELETE FROM _sync WHERE key=?", [key]),
    }.map_err(e)?;
    Ok(())
}

// ---------- server side ----------

pub mod server {
    use super::*;

    /// Opens the server's database: the same tables as the app, without starter content
    /// or change tracking.
    pub fn open(path: &std::path::Path) -> Res<Connection> {
        let conn = Connection::open(path).map_err(e)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;").map_err(e)?;
        db::migrate_only(&conn)?;
        Ok(conn)
    }

    pub fn open_in_memory() -> Res<Connection> {
        let conn = Connection::open_in_memory().map_err(e)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(e)?;
        db::migrate_only(&conn)?;
        Ok(conn)
    }

    pub fn seq(conn: &Connection) -> Res<i64> {
        conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM _meta", [], |r| r.get(0)).map_err(e)
    }

    /// True until the first device has uploaded its data.
    pub fn is_empty(conn: &Connection) -> Res<bool> { Ok(seq(conn)? == 0) }

    fn now_ms() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
    }

    fn stamp(conn: &Connection, tbl: &str, id: &str, col: &str, ts: i64, seq: &mut i64) -> Res<()> {
        *seq += 1;
        conn.execute(
            "INSERT INTO _meta (tbl,row_id,col,ts,seq) VALUES (?,?,?,?,?)
             ON CONFLICT(tbl,row_id,col) DO UPDATE SET ts=excluded.ts, seq=excluded.seq",
            params![tbl, id, col, ts, *seq],
        ).map_err(e)?;
        Ok(())
    }

    /// Takes in a device's changes. Returns how many were rejected.
    pub fn apply(conn: &mut Connection, changes: Vec<Change>) -> Res<usize> {
        let tx = conn.transaction().map_err(e)?;
        tx.execute_batch("PRAGMA defer_foreign_keys=ON;").map_err(e)?;
        let mut seq = seq(&tx)?;
        let mut rejected = 0;
        let mut sorted = changes;
        sort_changes(&mut sorted);

        for ch in sorted {
            let Some((_, tbl, key)) = table(&ch.tbl) else { rejected += 1; continue };
            let Some(id) = key_sql(key, &ch.id).filter(|_| !is_local_row(tbl, &ch.id)) else { rejected += 1; continue };
            let tombstoned = tx
                .query_row("SELECT 1 FROM _meta WHERE tbl=? AND row_id=? AND col=''", params![tbl, ch.id], |_| Ok(()))
                .optional().map_err(e)?.is_some();
            if tombstoned {
                if ch.deleted.is_none() {
                    // Re-send the delete so this device drops the row too.
                    let ts: i64 = tx.query_row("SELECT ts FROM _meta WHERE tbl=? AND row_id=? AND col=''", params![tbl, ch.id], |r| r.get(0)).map_err(e)?;
                    stamp(&tx, tbl, &ch.id, "", ts, &mut seq)?;
                    rejected += 1;
                }
                continue;
            }

            if let Some(ts) = ch.deleted {
                tx.execute(&format!("DELETE FROM {tbl} WHERE {key}=?"), [&id]).map_err(e)?;
                stamp(&tx, tbl, &ch.id, "", ts, &mut seq)?;
                continue;
            }

            let synced = synced_columns(&tx, tbl)?;
            // Unknown columns (from a newer app version, say) are dropped, not fatal.
            let known: Vec<(&String, &Field)> = ch.fields.iter().filter(|(c, _)| synced.contains(c)).collect();
            if known.is_empty() { rejected += 1; continue; }
            let is_new = !exists(&tx, tbl, key, &id)?;
            let mut winners = vec![];
            for (col, f) in known {
                let held: Option<i64> = tx
                    .query_row("SELECT ts FROM _meta WHERE tbl=? AND row_id=? AND col=?", params![tbl, ch.id, col], |r| r.get(0))
                    .optional().map_err(e)?;
                // Newest edit wins; on a tie the one arriving now wins.
                match held {
                    Some(h) if !is_new && f.ts < h => {
                        // Older than what the server holds: keep the server's value, and
                        // re-send it so the device that sent this one switches back to it.
                        stamp(&tx, tbl, &ch.id, col, h, &mut seq)?;
                    }
                    _ => winners.push((col, f)),
                }
            }
            let values: Vec<(&String, &Value)> = winners.iter().map(|(c, f)| (*c, &f.v)).collect();
            if !write_row(&tx, tbl, key, &id, &values)? { rejected += 1; continue; }
            for (col, f) in winners { stamp(&tx, tbl, &ch.id, col, f.ts, &mut seq)?; }
        }

        // A row whose parent was deleted elsewhere: delete it, and tell devices so.
        loop {
            let found = orphans(&tx)?;
            if found.is_empty() { break; }
            for (tbl, rowid) in found {
                let Some((_, t, _)) = table(&tbl) else { continue };
                tx.execute(&format!("DELETE FROM {t} WHERE rowid=?"), [rowid]).map_err(e)?;
                stamp(&tx, t, &rowid.to_string(), "", now_ms(), &mut seq)?;
                rejected += 1;
            }
        }
        tx.commit().map_err(e)?;
        Ok(rejected)
    }

    /// Everything the server took in after sequence number `since`.
    pub fn changes_since(conn: &Connection, since: i64) -> Res<SyncResponse> {
        let mut stmt = conn.prepare("SELECT tbl, row_id, col, ts FROM _meta WHERE seq > ? ORDER BY seq").map_err(e)?;
        let rows: Vec<(String, String, String, i64)> = stmt
            .query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;

        let mut by_row: BTreeMap<(String, String), Vec<(String, i64)>> = BTreeMap::new();
        for (tbl, id, col, ts) in rows { by_row.entry((tbl, id)).or_default().push((col, ts)); }

        let mut changes = vec![];
        for ((tbl, id), cols) in by_row {
            let Some((_, t, key)) = table(&tbl) else { continue };
            let latest = cols.iter().map(|c| c.1).max().unwrap_or(0);
            if let Some((_, ts)) = cols.iter().find(|(c, _)| c.is_empty()) {
                changes.push(Change { tbl, id, deleted: Some(*ts), fields: BTreeMap::new() });
                continue;
            }
            let Some(k) = key_sql(key, &id) else { continue };
            let row = db::query(conn, &format!("SELECT * FROM {t} WHERE {key}=?"), vec![k])?.into_iter().next();
            // Gone without a tombstone of its own: its parent was deleted.
            let Some(row) = row else {
                changes.push(Change { tbl, id, deleted: Some(latest), fields: BTreeMap::new() });
                continue;
            };
            let fields = cols.into_iter()
                .filter_map(|(c, ts)| row.get(&c).map(|v| (c, Field { v: v.clone(), ts })))
                .collect();
            changes.push(Change { tbl, id, deleted: None, fields });
        }
        sort_changes(&mut changes);
        Ok(SyncResponse { seq: seq(conn)?, changes, rejected: 0 })
    }

    /// One round trip: take the device's changes, then send back everything it hasn't seen.
    pub fn sync(conn: &mut Connection, req: SyncRequest) -> Res<SyncResponse> {
        let rejected = apply(conn, req.changes)?;
        let mut resp = changes_since(conn, req.since)?;
        resp.rejected = rejected;
        Ok(resp)
    }
}

#[cfg(test)]
mod tests;
