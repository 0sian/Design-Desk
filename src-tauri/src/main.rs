// Prevents an extra console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod summary;
mod sync_client;

use design_desk_core::db;

use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("design-desk.db");
            let conn = db::open(&path)?;
            app.manage(db::Db(std::sync::Mutex::new(conn)));
            app.manage(commands::DataPath(path));
            app.manage(sync_client::Syncer::new());
            sync_client::start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::db_list,
            commands::db_insert,
            commands::db_update,
            commands::db_delete,
            commands::list_projects,
            commands::create_project,
            commands::apply_template,
            commands::touch_project,
            commands::get_setting,
            commands::set_setting,
            commands::open_url,
            commands::data_location,
            commands::project_summary,
            commands::write_project_context,
            commands::sync_status,
            commands::sync_connect,
            commands::sync_disconnect,
            commands::sync_now,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Design Desk");
}
