use importer_core::db::{AppSettings, Author, Database, Device};
use importer_core::importer::{
    build_import_plan_with_progress, execute_import_plan_with_progress, ImportExecutionReport,
    ImportPlanSummary, ImportSourceRequest,
};
use importer_core::metadata::find_exiftool;
use importer_core::sources::list_removable_and_local_drives;
use importer_core::sources::mtp::{list_mtp_devices, MtpDeviceInfo};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

struct AppState {
    db: Arc<Mutex<Database>>,
}

#[tauri::command]
fn get_environment_status(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    let settings = db.load_settings().map_err(|e| e.to_string())?;
    let exiftool = find_exiftool(settings.exiftool_path.as_deref());
    let drives = list_removable_and_local_drives();
    let mtp_devices = list_mtp_devices().unwrap_or_default();
    Ok(serde_json::json!({
        "exiftool_path": exiftool.map(|p| p.to_string_lossy().to_string()),
        "drives": drives,
        "mtp_devices": mtp_devices,
    }))
}

#[tauri::command]
fn list_mtp() -> Result<Vec<MtpDeviceInfo>, String> {
    list_mtp_devices().map_err(|e| e.to_string())
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.load_settings().map_err(|e| e.to_string())
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, settings: AppSettings) -> Result<(), String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.save_settings(&settings).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_authors(state: State<'_, AppState>) -> Result<Vec<Author>, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.list_authors().map_err(|e| e.to_string())
}

#[tauri::command]
fn create_author(state: State<'_, AppState>, name: String) -> Result<Author, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.create_author(&name).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_author(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.delete_author(id).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_devices(state: State<'_, AppState>) -> Result<Vec<Device>, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.list_devices().map_err(|e| e.to_string())
}

#[tauri::command]
fn upsert_device(
    state: State<'_, AppState>,
    id: Option<i64>,
    label: String,
    make: String,
    model: String,
    serial_number: Option<String>,
    author_id: i64,
) -> Result<i64, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.upsert_device(
        id,
        &label,
        &make,
        &model,
        serial_number.as_deref(),
        author_id,
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_device(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.delete_device(id).map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_import_history(state: State<'_, AppState>) -> Result<usize, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.clear_import_history().map_err(|e| e.to_string())
}

#[tauri::command]
async fn plan_import(
    app: AppHandle,
    state: State<'_, AppState>,
    source: ImportSourceRequest,
    manual_author_override: Option<String>,
) -> Result<ImportPlanSummary, String> {
    let db_arc = Arc::clone(&state.db);
    tokio::task::spawn_blocking(move || {
        let db = db_arc.lock().map_err(|e| e.to_string())?;
        let settings = db.load_settings().map_err(|e| e.to_string())?;
        build_import_plan_with_progress(
            &db,
            &settings,
            &source,
            manual_author_override.as_deref(),
            |ev| {
                let _ = app.emit("import-progress", &ev);
            },
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_import(
    app: AppHandle,
    state: State<'_, AppState>,
    plan: ImportPlanSummary,
) -> Result<ImportExecutionReport, String> {
    let db_arc = Arc::clone(&state.db);
    tokio::task::spawn_blocking(move || {
        let db = db_arc.lock().map_err(|e| e.to_string())?;
        let settings = db.load_settings().map_err(|e| e.to_string())?;
        execute_import_plan_with_progress(&db, &settings, &plan, |ev| {
            let _ = app.emit("import-progress", &ev);
        })
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let db = Database::open_default().expect("Nie można otworzyć bazy SQLite");
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            db: Arc::new(Mutex::new(db)),
        })
        .invoke_handler(tauri::generate_handler![
            get_environment_status,
            list_mtp,
            get_settings,
            save_settings,
            list_authors,
            create_author,
            delete_author,
            list_devices,
            upsert_device,
            delete_device,
            clear_import_history,
            plan_import,
            run_import,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
