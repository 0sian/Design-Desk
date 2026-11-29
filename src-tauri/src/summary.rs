//! Turns a project into one markdown document: enough context for someone (or Claude)
//! to understand what the project is for, what has been decided and why.

use crate::db::{self, Res, Row};
use rusqlite::Connection;
use serde_json::{Map, Value};

fn s<'a>(r: &'a Row, k: &str) -> &'a str { r.get(k).and_then(|v| v.as_str()).unwrap_or("").trim() }
fn date(r: &Row, k: &str) -> String { s(r, k).chars().take(10).collect() }
fn filter(pairs: &[(&str, Value)]) -> Option<Row> {
    Some(Map::from_iter(pairs.iter().map(|(k, v)| (k.to_string(), v.clone()))))
}

fn section(out: &mut String, title: &str, body: &str) {
    if !body.trim().is_empty() { out.push_str(&format!("\n## {title}\n\n{}\n", body.trim())); }
}

/// Where screenshots go, relative to the folder holding DESIGN-CONTEXT.md.
const SHOT_DIR: &str = "design-context/screenshots";

/// Decodes a `data:image/...;base64,...` URL into (extension, bytes).
fn decode_data_url(url: &str) -> Option<(&'static str, Vec<u8>)> {
    use base64::Engine;
    let rest = url.strip_prefix("data:image/")?;
    let (kind, data) = rest.split_once(";base64,")?;
    let ext = match kind { "png" => "png", "jpeg" | "jpg" => "jpg", "webp" => "webp", "gif" => "gif", _ => return None };
    Some((ext, base64::engine::general_purpose::STANDARD.decode(data).ok()?))
}

fn slug(t: &str) -> String {
    let s: String = t.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.split('-').filter(|x| !x.is_empty()).collect::<Vec<_>>().join("-");
    s.chars().take(40).collect::<String>().trim_matches('-').to_string()
}

/// Describes a link's screenshot. With `out` set, writes the image file and gives its path.
fn shot_note(l: &Row, out: Option<&std::path::Path>) -> String {
    if s(l, "screenshot").is_empty() { return String::new(); }
    let Some(root) = out else { return " [screenshot attached in Design Desk; use Write DESIGN-CONTEXT.md to export it as a file]".into() };
    let Some((ext, bytes)) = decode_data_url(s(l, "screenshot")) else { return String::new() };
    let id = l.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
    let name = format!("{id}-{}.{ext}", slug(if s(l, "title").is_empty() { "link" } else { s(l, "title") }));
    let dir = root.join(SHOT_DIR);
    if std::fs::create_dir_all(&dir).is_err() || std::fs::write(dir.join(&name), bytes).is_err() { return String::new(); }
    format!(" [screenshot: {SHOT_DIR}/{name}]")
}

fn links(rows: &[Row], out: Option<&std::path::Path>) -> String {
    rows.iter().map(|l| {
        let title = if s(l, "title").is_empty() { s(l, "url") } else { s(l, "title") };
        let mut line = if s(l, "url").is_empty() { format!("- {title}") } else { format!("- [{title}]({})", s(l, "url")) };
        if !s(l, "type").is_empty() { line += &format!(" ({})", s(l, "type")); }
        if !s(l, "note").is_empty() { line += &format!(": {}", s(l, "note")); }
        line += &shot_note(l, out);
        line
    }).collect::<Vec<_>>().join("\n")
}

pub fn project_summary(conn: &Connection, id: i64) -> Res<String> { build(conn, id, None) }

/// `shots`: folder to write screenshot files into (None = just note that they exist).
fn build(conn: &Connection, id: i64, shots: Option<&std::path::Path>) -> Res<String> {
    let p = db::list(conn, "projects", filter(&[("id", id.into())]), None)?
        .into_iter().next().ok_or("project not found")?;
    let hidden: Vec<&str> = s(&p, "hidden_sections").split(',').filter(|x| !x.is_empty()).collect();
    let shown = |k: &str| !hidden.contains(&k);

    let mut out = format!("# {}\n\n", s(&p, "name"));
    out += &format!("Status: {} · Category: {} · Created {} · Last modified {}\n", s(&p, "status"), s(&p, "category"), date(&p, "created_at"), date(&p, "updated_at"));
    if !s(&p, "description").is_empty() { out += &format!("\n> {}\n", s(&p, "description")); }
    out += "\n_Exported from Design Desk. The app is the source of truth: re-export rather than editing this by hand._\n";

    section(&mut out, "Brief", s(&p, "brief"));
    section(&mut out, "Problem being solved", s(&p, "problem"));
    section(&mut out, "Target audience", s(&p, "audience"));
    section(&mut out, "Goals and objectives", s(&p, "goals"));

    if shown("research") {
        let mut r = String::new();
        if !s(&p, "research_notes").is_empty() { r += &format!("### Research notes\n\n{}\n\n", s(&p, "research_notes")); }
        if !s(&p, "competitor_analysis").is_empty() { r += &format!("### Competitor analysis\n\n{}\n\n", s(&p, "competitor_analysis")); }
        let l = db::list(conn, "project_links", filter(&[("project_id", id.into()), ("kind", "research".into())]), Some(vec!["created_at".into()]))?;
        if !l.is_empty() { r += &format!("### References\n\n{}\n", links(&l, shots)); }
        section(&mut out, "Research", &r);
    }

    if shown("process") {
        let stages = db::list(conn, "process_stages", filter(&[("project_id", id.into())]), Some(vec!["position".into()]))?;
        let items = db::list(conn, "process_items", filter(&[("project_id", id.into())]), Some(vec!["position".into()]))?;
        if !stages.is_empty() {
            let done = items.iter().filter(|i| i["done"].as_i64() == Some(1)).count();
            let mut r = format!("{done} of {} steps done.\n", items.len());
            for st in &stages {
                r += &format!("\n**{}**\n", s(st, "name"));
                for i in items.iter().filter(|i| i["stage_id"] == st["id"]) {
                    r += &format!("- [{}] {}\n", if i["done"].as_i64() == Some(1) { "x" } else { " " }, s(i, "text"));
                }
            }
            section(&mut out, "Design process", &r);
        }
    }

    if shown("decisions") {
        let ds = db::list(conn, "decisions", filter(&[("project_id", id.into())]), Some(vec!["-created_at".into()]))?;
        let r = ds.iter().map(|d| {
            let mut x = format!("### {} ({}, {})\n", if s(d, "title").is_empty() { "Untitled decision" } else { s(d, "title") }, s(d, "area"), date(d, "created_at"));
            if !s(d, "decision").is_empty() { x += &format!("\n{}\n", s(d, "decision")); }
            if !s(d, "rationale").is_empty() { x += &format!("\n**Why:** {}\n", s(d, "rationale")); }
            x
        }).collect::<Vec<_>>().join("\n");
        section(&mut out, "Design decisions (newest first)", &r);
    }

    if shown("assets") {
        let l = db::list(conn, "project_links", filter(&[("project_id", id.into()), ("kind", "asset".into())]), Some(vec!["created_at".into()]))?;
        if !l.is_empty() { section(&mut out, "Assets and references", &links(&l, shots)); }
    }

    if shown("reflection") {
        let mut r = String::new();
        for (k, t) in [("reflect_well", "What went well"), ("reflect_not_well", "What didn't work"), ("reflect_change", "What I would change"), ("reflect_learned", "What I learned")] {
            if !s(&p, k).is_empty() { r += &format!("**{t}:** {}\n\n", s(&p, k)); }
        }
        section(&mut out, "Reflection", &r);
    }
    Ok(out)
}

/// Writes the summary to `<folder>/DESIGN-CONTEXT.md` and returns the file path.
pub fn write_to_folder(conn: &Connection, id: i64, folder: &str) -> Res<String> {
    let f = folder.trim();
    let expanded = if let Some(rest) = f.strip_prefix("~/") {
        format!("{}/{rest}", std::env::var("HOME").map_err(|_| "HOME is not set")?)
    } else { f.to_string() };
    let dir = std::path::Path::new(&expanded);
    if f.is_empty() || !dir.is_dir() { return Err(format!("'{f}' is not an existing folder")); }
    let path = dir.join("DESIGN-CONTEXT.md");
    // Screenshots are regenerated each export, so clear out stale ones first.
    let _ = std::fs::remove_dir_all(dir.join(SHOT_DIR));
    std::fs::write(&path, build(conn, id, Some(dir))?).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_has_context_and_skips_hidden_and_empty() {
        let mut c = Connection::open_in_memory().unwrap();
        db::migrate_for_tests(&c);
        let v = |j: Value| j.as_object().unwrap().clone();
        let p = db::create_project(&mut c, v(serde_json::json!({"name":"Cafe","brief":"A site","hidden_sections":"reflection","reflect_well":"secret"})), true).unwrap();
        let id = p["id"].as_i64().unwrap();
        db::insert(&c, "decisions", v(serde_json::json!({"project_id":id,"title":"Big type","area":"Typography","decision":"18px","rationale":"older readers"}))).unwrap();
        let md = project_summary(&c, id).unwrap();
        assert!(md.starts_with("# Cafe"));
        assert!(md.contains("## Brief") && md.contains("A site"));
        assert!(md.contains("**Why:** older readers"));
        assert!(md.contains("0 of 24 steps done") && md.contains("- [ ] Define the problem"));
        assert!(!md.contains("Reflection") && !md.contains("secret"), "hidden section leaked");
        assert!(!md.contains("Target audience"), "empty section should be omitted");
    }

    #[test]
    fn writes_file_and_rejects_bad_folder() {
        let mut c = Connection::open_in_memory().unwrap();
        db::migrate_for_tests(&c);
        let p = db::create_project(&mut c, serde_json::json!({"name":"X"}).as_object().unwrap().clone(), false).unwrap();
        let id = p["id"].as_i64().unwrap();
        let dir = std::env::temp_dir().join(format!("dd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = write_to_folder(&c, id, dir.to_str().unwrap()).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("# X"));
        assert!(write_to_folder(&c, id, "/definitely/not/a/folder").is_err());
        assert!(write_to_folder(&c, id, "").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn screenshots_become_files_with_paths() {
        let mut c = Connection::open_in_memory().unwrap();
        db::migrate_for_tests(&c);
        let p = db::create_project(&mut c, serde_json::json!({"name":"S"}).as_object().unwrap().clone(), false).unwrap();
        let id = p["id"].as_i64().unwrap();
        // 1x1 PNG
        let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
        db::insert(&c, "project_links", serde_json::json!({"project_id":id,"kind":"research","title":"Lando card!","url":"https://x.test","screenshot":png}).as_object().unwrap().clone()).unwrap();
        assert!(project_summary(&c, id).unwrap().contains("screenshot attached in Design Desk"));
        let dir = std::env::temp_dir().join(format!("dd-shot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_to_folder(&c, id, dir.to_str().unwrap()).unwrap();
        let md = std::fs::read_to_string(dir.join("DESIGN-CONTEXT.md")).unwrap();
        let rel = md.split("[screenshot: ").nth(1).unwrap().split(']').next().unwrap();
        assert!(rel.ends_with("-lando-card.png"), "{rel}");
        assert!(std::fs::read(dir.join(rel)).unwrap().starts_with(&[0x89, b'P', b'N', b'G']));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
