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

fn links(rows: &[Row]) -> String {
    rows.iter().map(|l| {
        let title = if s(l, "title").is_empty() { s(l, "url") } else { s(l, "title") };
        let mut line = if s(l, "url").is_empty() { format!("- {title}") } else { format!("- [{title}]({})", s(l, "url")) };
        if !s(l, "type").is_empty() { line += &format!(" ({})", s(l, "type")); }
        if !s(l, "note").is_empty() { line += &format!(": {}", s(l, "note")); }
        line
    }).collect::<Vec<_>>().join("\n")
}

pub fn project_summary(conn: &Connection, id: i64) -> Res<String> {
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
        if !l.is_empty() { r += &format!("### References\n\n{}\n", links(&l)); }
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
        if !l.is_empty() { section(&mut out, "Assets and references", &links(&l)); }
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
    std::fs::write(&path, project_summary(conn, id)?).map_err(|e| e.to_string())?;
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
}
