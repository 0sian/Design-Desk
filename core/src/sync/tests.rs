//! Sync scenarios with an in-memory server and devices, no network.

use super::*;
use crate::db::{self, Row};
use serde_json::json;

fn row(v: Value) -> Row { v.as_object().unwrap().clone() }

fn sync(dev: &mut Connection, srv: &mut Connection) -> SyncResponse {
    let since = get_state(dev, "since").unwrap().and_then(|s| s.parse().ok()).unwrap_or(0);
    let (changes, upto) = pending(dev).unwrap();
    let resp = server::sync(srv, SyncRequest { since, changes }).unwrap();
    ack(dev, upto).unwrap();
    apply_remote(dev, &resp.changes).unwrap();
    set_state(dev, "since", Some(&resp.seq.to_string())).unwrap();
    resp
}

/// A server with one device (`a`) that uploaded its data, and a second (`b`) that joined after.
fn setup() -> (Connection, Connection, Connection) {
    let mut srv = server::open_in_memory().unwrap();
    let mut a = db::open_in_memory().unwrap();
    let mut b = db::open_in_memory().unwrap();
    assert!(server::is_empty(&srv).unwrap());
    ack(&a, pending(&a).unwrap().1).unwrap(); // starter content is uploaded below, all at once
    queue_everything(&a).unwrap();
    sync(&mut a, &mut srv);
    assert!(!server::is_empty(&srv).unwrap());
    clear_local(&b).unwrap();
    sync(&mut b, &mut srv);
    (srv, a, b)
}

fn get(c: &Connection, tbl: &str, id: i64) -> Option<Row> {
    db::list(c, tbl, Some(row(json!({"id": id}))), None).unwrap().into_iter().next()
}

fn count(c: &Connection, tbl: &str) -> usize { db::list(c, tbl, None, None).unwrap().len() }

#[test]
fn local_writes_are_recorded_and_remote_ones_are_not() {
    let mut c = db::open_in_memory().unwrap();
    ack(&c, pending(&c).unwrap().1).unwrap();
    let n = db::insert(&c, "notes", row(json!({"title": "T"}))).unwrap();
    let id = n["id"].as_i64().unwrap();
    db::update(&c, "notes", id, row(json!({"body": "B"}))).unwrap();
    let (changes, _) = pending(&c).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].fields["title"].v, "T");
    assert_eq!(changes[0].fields["body"].v, "B");
    // an update that changes nothing is not a change
    ack(&c, pending(&c).unwrap().1).unwrap();
    db::update(&c, "notes", id, row(json!({"body": "B", "updated_at": n["updated_at"]}))).unwrap();
    assert!(pending(&c).unwrap().0.iter().all(|ch| !ch.fields.contains_key("body")));
    ack(&c, pending(&c).unwrap().1).unwrap();

    let remote = Change { tbl: "notes".into(), id: "77".into(), deleted: None, fields: BTreeMap::from([
        ("title".into(), Field { v: json!("From server"), ts: 1 }),
        ("created_at".into(), Field { v: json!("2026-01-01T00:00:00Z"), ts: 1 }),
        ("updated_at".into(), Field { v: json!("2026-01-01T00:00:00Z"), ts: 1 }),
    ]) };
    assert_eq!(apply_remote(&mut c, &[remote]).unwrap(), 1);
    assert_eq!(get(&c, "notes", 77).unwrap()["title"], "From server");
    assert_eq!(pending_rows(&c).unwrap(), 0);
}

#[test]
fn second_device_gets_everything_the_first_uploaded() {
    let (_srv, a, b) = setup();
    for t in ["process_stages", "process_items", "resources"] {
        assert_eq!(count(&a, t), count(&b, t), "{t}");
    }
    assert_eq!(count(&b, "process_stages"), 6);
    assert_eq!(pending_rows(&b).unwrap(), 0);
}

#[test]
fn edits_flow_both_ways() {
    let (mut srv, mut a, mut b) = setup();
    let p = db::create_project(&mut a, row(json!({"name": "Cafe", "folder": "/home/a/cafe"})), true).unwrap();
    let pid = p["id"].as_i64().unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);
    let on_b = get(&b, "projects", pid).unwrap();
    assert_eq!(on_b["name"], "Cafe");
    assert_eq!(on_b["folder"], "", "a folder path is per device and must not sync");
    assert_eq!(db::list(&b, "process_items", Some(row(json!({"project_id": pid}))), None).unwrap().len(), 24);

    db::update(&b, "projects", pid, row(json!({"brief": "From B"}))).unwrap();
    sync(&mut b, &mut srv);
    sync(&mut a, &mut srv);
    let on_a = get(&a, "projects", pid).unwrap();
    assert_eq!(on_a["brief"], "From B");
    assert_eq!(on_a["folder"], "/home/a/cafe", "syncing must not touch the local folder");
}

#[test]
fn different_fields_edited_offline_both_survive() {
    let (mut srv, mut a, mut b) = setup();
    let p = db::insert(&a, "projects", row(json!({"name": "P"}))).unwrap();
    let pid = p["id"].as_i64().unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);
    db::update(&a, "projects", pid, row(json!({"brief": "A's brief"}))).unwrap();
    db::update(&b, "projects", pid, row(json!({"goals": "B's goals"}))).unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);
    sync(&mut a, &mut srv);
    for c in [&a, &b] {
        let r = get(c, "projects", pid).unwrap();
        assert_eq!((r["brief"].as_str(), r["goals"].as_str()), (Some("A's brief"), Some("B's goals")));
    }
}

/// Sets a field's recorded edit time to `offset` ms after a fixed point later than any
/// real edit in the test, to stage who edited first.
fn backdate(c: &Connection, col: &str, offset: i64) {
    const LATER: i64 = 4_000_000_000_000; // 2096
    c.execute("UPDATE _outbox SET ts=? WHERE col=?", params![LATER + offset, col]).unwrap();
}

#[test]
fn same_field_newest_edit_wins_whichever_syncs_first() {
    let (mut srv, mut a, mut b) = setup();
    let n = db::insert(&a, "notes", row(json!({"title": "N"}))).unwrap();
    let id = n["id"].as_i64().unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);

    // B edits later but syncs first; A's older edit arrives after and must lose.
    db::update(&a, "notes", id, row(json!({"body": "older (A)"}))).unwrap();
    backdate(&a, "body", 1_000);
    db::update(&b, "notes", id, row(json!({"body": "newer (B)"}))).unwrap();
    backdate(&b, "body", 2_000);
    sync(&mut b, &mut srv);
    let resp = sync(&mut a, &mut srv);
    assert_eq!(resp.rejected, 0);
    sync(&mut b, &mut srv);
    assert_eq!(get(&a, "notes", id).unwrap()["body"], "newer (B)", "A must switch to the newer value");
    assert_eq!(get(&b, "notes", id).unwrap()["body"], "newer (B)");

    // A device whose clock is behind, editing after it already has the newer value, still
    // converges on the server's value instead of keeping its own.
    db::update(&a, "notes", id, row(json!({"body": "stale clock (A)"}))).unwrap();
    backdate(&a, "body", 1_500);
    sync(&mut a, &mut srv);
    assert_eq!(get(&a, "notes", id).unwrap()["body"], "newer (B)");
}

#[test]
fn deletes_spread_cascade_and_beat_edits() {
    let (mut srv, mut a, mut b) = setup();
    let p = db::create_project(&mut a, row(json!({"name": "Doomed"})), true).unwrap();
    let pid = p["id"].as_i64().unwrap();
    db::insert(&a, "decisions", row(json!({"project_id": pid, "title": "d"}))).unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);
    assert_eq!(count(&b, "decisions"), 1);

    // B edits and adds a step offline while A deletes the project.
    db::update(&b, "projects", pid, row(json!({"brief": "edit after delete"}))).unwrap();
    let stage = db::list(&b, "process_stages", Some(row(json!({"project_id": pid}))), None).unwrap()[0]["id"].as_i64().unwrap();
    db::insert(&b, "process_items", row(json!({"stage_id": stage, "project_id": pid, "text": "orphan"}))).unwrap();
    db::delete(&a, "projects", pid).unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);
    sync(&mut a, &mut srv);

    for (name, c) in [("a", &a), ("b", &b), ("server", &srv)] {
        assert!(get(c, "projects", pid).is_none(), "{name}: project should be gone");
        assert_eq!(db::list(c, "process_items", Some(row(json!({"project_id": pid}))), None).unwrap().len(), 0, "{name}: steps should be gone");
        assert_eq!(count(c, "decisions"), 0, "{name}");
    }
    assert_eq!(pending_rows(&b).unwrap(), 0);
}

#[test]
fn settings_sync_except_device_ones() {
    let (mut srv, mut a, mut b) = setup();
    db::set_setting(&a, "quick_notes", "scratch").unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);
    assert_eq!(db::get_setting(&b, "quick_notes").unwrap().as_deref(), Some("scratch"));
    // 'seeded' never leaves a device, and clearing one for joining keeps it so starter
    // content is not added again on the next start.
    assert!(pending(&a).unwrap().0.iter().all(|c| c.id != "seeded"));
    assert_eq!(db::get_setting(&b, "seeded").unwrap().as_deref(), Some("1"));
}

#[test]
fn server_rejects_junk() {
    let mut srv = server::open_in_memory().unwrap();
    let f = |c: &str| BTreeMap::from([(c.to_string(), Field { v: json!("x"), ts: 1 })]);
    let bad = vec![
        Change { tbl: "sqlite_master".into(), id: "1".into(), deleted: None, fields: f("name") },
        Change { tbl: "_meta".into(), id: "1".into(), deleted: Some(1), fields: BTreeMap::new() },
        Change { tbl: "notes".into(), id: "1; DROP TABLE notes".into(), deleted: None, fields: f("title") },
        Change { tbl: "notes".into(), id: "5".into(), deleted: None, fields: f("title; --") },
        Change { tbl: "settings".into(), id: "seeded".into(), deleted: None, fields: f("value") },
        // a new row missing a required field
        Change { tbl: "projects".into(), id: "9".into(), deleted: None, fields: f("brief") },
    ];
    let resp = server::sync(&mut srv, SyncRequest { since: 0, changes: bad }).unwrap();
    assert_eq!(resp.rejected, 6);
    assert!(resp.changes.is_empty());
    assert_eq!(count(&srv, "notes"), 0);
    assert_eq!(count(&srv, "projects"), 0);
}

#[test]
fn edits_made_during_a_sync_are_kept_for_the_next_one() {
    let (mut srv, mut a, mut b) = setup();
    let n = db::insert(&a, "notes", row(json!({"title": "N"}))).unwrap();
    let id = n["id"].as_i64().unwrap();
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);

    db::update(&b, "notes", id, row(json!({"body": "from B"}))).unwrap();
    sync(&mut b, &mut srv);
    // A sends nothing, then types while the response is in flight: the server's older value
    // must not overwrite what A just typed.
    let since = get_state(&a, "since").unwrap().unwrap().parse().unwrap();
    let (changes, upto) = pending(&a).unwrap();
    let resp = server::sync(&mut srv, SyncRequest { since, changes }).unwrap();
    db::update(&a, "notes", id, row(json!({"body": "typed mid-sync"}))).unwrap();
    ack(&a, upto).unwrap();
    apply_remote(&mut a, &resp.changes).unwrap();
    set_state(&a, "since", Some(&resp.seq.to_string())).unwrap();
    assert_eq!(get(&a, "notes", id).unwrap()["body"], "typed mid-sync");
    sync(&mut a, &mut srv);
    sync(&mut b, &mut srv);
    assert_eq!(get(&b, "notes", id).unwrap()["body"], "typed mid-sync");
}

#[test]
fn existing_numbered_rows_upload_fine() {
    // A database from before sync (small sequential ids) joining an empty server.
    let mut srv = server::open_in_memory().unwrap();
    let mut a = db::open_in_memory().unwrap();
    a.execute_batch("INSERT INTO projects (id,name,created_at,updated_at) VALUES (1,'Old','x','x');
                     INSERT INTO decisions (id,project_id,title,created_at,updated_at) VALUES (1,1,'d','x','x');").unwrap();
    ack(&a, pending(&a).unwrap().1).unwrap();
    queue_everything(&a).unwrap();
    let resp = sync(&mut a, &mut srv);
    assert_eq!(resp.rejected, 0);
    assert_eq!(get(&srv, "decisions", 1).unwrap()["title"], "d");
    assert_eq!(pending_rows(&a).unwrap(), 0);
}
