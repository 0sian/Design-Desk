use design_desk_core::db::{self, Db, Res, Row};
use crate::sync_client::{self, Syncer};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

pub struct DataPath(pub std::path::PathBuf);

fn lock<'a>(db: &'a State<Db>) -> Res<std::sync::MutexGuard<'a, rusqlite::Connection>> {
    db.0.lock().map_err(|_| "database lock poisoned".to_string())
}

#[tauri::command]
pub fn db_list(db: State<Db>, table: String, filter: Option<Row>, order: Option<Vec<String>>) -> Res<Vec<Row>> {
    db::list(&*lock(&db)?, &table, filter, order)
}
#[tauri::command]
pub fn db_insert(db: State<Db>, sync: State<Syncer>, table: String, values: Row) -> Res<Row> {
    let out = db::insert(&*lock(&db)?, &table, values);
    sync.poke();
    out
}
#[tauri::command]
pub fn db_update(db: State<Db>, sync: State<Syncer>, table: String, id: i64, values: Row) -> Res<Row> {
    let out = db::update(&*lock(&db)?, &table, id, values);
    sync.poke();
    out
}
#[tauri::command]
pub fn db_delete(db: State<Db>, sync: State<Syncer>, table: String, id: i64) -> Res<()> {
    let out = db::delete(&*lock(&db)?, &table, id);
    sync.poke();
    out
}
#[tauri::command]
pub fn list_projects(db: State<Db>) -> Res<Vec<Row>> {
    db::list_projects(&*lock(&db)?)
}
#[tauri::command]
pub fn create_project(db: State<Db>, sync: State<Syncer>, values: Row, use_template: bool) -> Res<Row> {
    let out = db::create_project(&mut *lock(&db)?, values, use_template);
    sync.poke();
    out
}
#[tauri::command]
pub fn apply_template(db: State<Db>, sync: State<Syncer>, project_id: i64) -> Res<()> {
    let out = db::apply_template(&*lock(&db)?, project_id);
    sync.poke();
    out
}
#[tauri::command]
pub fn touch_project(db: State<Db>, sync: State<Syncer>, id: i64) -> Res<()> {
    let out = db::touch_project(&*lock(&db)?, id);
    sync.poke();
    out
}
#[tauri::command]
pub fn get_setting(db: State<Db>, key: String) -> Res<Option<String>> {
    db::get_setting(&*lock(&db)?, &key)
}
#[tauri::command]
pub fn set_setting(db: State<Db>, sync: State<Syncer>, key: String, value: String) -> Res<()> {
    let out = db::set_setting(&*lock(&db)?, &key, &value);
    sync.poke();
    out
}

/// Opens a link in the system browser. Only web/mail links are allowed.
#[tauri::command]
pub fn open_url(app: AppHandle, url: String) -> Res<()> {
    let u = url.trim();
    let lower = u.to_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")) {
        return Err("only http(s) and mailto links can be opened".into());
    }
    app.opener().open_url(u, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn data_location(path: State<DataPath>) -> String {
    path.0.to_string_lossy().to_string()
}

#[tauri::command]
pub fn project_summary(db: State<Db>, id: i64) -> Res<String> {
    crate::summary::project_summary(&*lock(&db)?, id)
}
#[tauri::command]
pub fn write_project_context(db: State<Db>, id: i64, folder: String) -> Res<String> {
    crate::summary::write_to_folder(&*lock(&db)?, id, &folder)
}

#[tauri::command]
pub fn sync_status(app: AppHandle) -> sync_client::Status {
    sync_client::status(&app)
}
#[tauri::command]
pub async fn sync_connect(app: AppHandle, url: String, token: String, replace_local: bool) -> Res<sync_client::Connected> {
    sync_client::connect(&app, url, token, replace_local).await
}
#[tauri::command]
pub fn sync_disconnect(app: AppHandle) -> Res<()> {
    sync_client::disconnect(&app)
}
#[tauri::command]
pub fn sync_now(sync: State<Syncer>) {
    sync.poke();
}
