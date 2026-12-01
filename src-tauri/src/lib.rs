use importer_core::db::{
    load_db_config, save_db_config, AppSettings, Author, Database, DbConfig, Device,
};
use importer_core::importer::{
    build_import_plan_with_progress, execute_import_plan_with_progress,
    index_existing_archive_with_progress, ArchiveIndexReport, ImportExecutionReport,
    ImportPlanSummary, ImportSourceRequest,
};
use importer_core::metadata::find_exiftool;
use importer_core::sources::list_removable_and_local_drives;
use importer_core::sources::mtp::{list_mtp_devices, MtpDeviceInfo};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

struct AppState {
    db: Arc<Mutex<Database>>,
    index_cancel: Arc<AtomicBool>,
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
fn get_db_path() -> Result<String, String> {
    Ok(load_db_config().db_path)
}

#[tauri::command]
fn set_db_path(
    state: State<'_, AppState>,
    new_path: String,
    copy_if_missing: bool,
) -> Result<String, String> {
    let trimmed = new_path.trim().to_string();
    if trimmed.is_empty() {
        return Err("Ścieżka do bazy danych nie może być pusta".to_string());
    }
    let target = std::path::PathBuf::from(&trimmed);
    let mut db_guard = state.db.lock().map_err(|e| e.to_string())?;

    if !target.exists() && copy_if_missing {
        db_guard.export_copy_to(&target).map_err(|e| e.to_string())?;
    }

    let new_db = Database::open(&target).map_err(|e| e.to_string())?;
    save_db_config(&DbConfig {
        db_path: trimmed.clone(),
    })
    .map_err(|e| e.to_string())?;
    *db_guard = new_db;
    Ok(trimmed)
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
fn read_file_preview(path: String) -> Result<serde_json::Value, String> {
    let p = std::path::Path::new(&path);
    let size_bytes = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mime = match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => Some("image/jpeg"),
        "png" | "apng" => Some("image/png"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        "avif" => Some("image/avif"),
        _ => None,
    };

    let data_url = if let Some(m) = mime {
        // Limit inline preview to 25 MB to keep modal snappy
        if size_bytes <= 25 * 1024 * 1024 {
            std::fs::read(p)
                .ok()
                .map(|bytes| format!("data:{m};base64,{}", encode_base64(&bytes)))
        } else {
            None
        }
    } else {
        None
    };

    Ok(serde_json::json!({
        "data_url": data_url,
        "size_bytes": size_bytes,
        "ext": ext,
    }))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[tauri::command]
async fn plan_import(
    app: AppHandle,
    state: State<'_, AppState>,
    source: ImportSourceRequest,
    manual_author_override: Option<String>,
    device_overrides: Option<std::collections::HashMap<String, String>>,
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
            device_overrides.as_ref(),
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

#[tauri::command]
async fn start_archive_index(
    app: AppHandle,
    state: State<'_, AppState>,
    root_path: String,
) -> Result<ArchiveIndexReport, String> {
    let db_arc = Arc::clone(&state.db);
    let cancel_arc = Arc::clone(&state.index_cancel);
    cancel_arc.store(false, Ordering::Relaxed);
    tokio::task::spawn_blocking(move || {
        let db = db_arc.lock().map_err(|e| e.to_string())?;
        index_existing_archive_with_progress(
            &db,
            std::path::Path::new(root_path.trim()),
            &cancel_arc,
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
fn cancel_archive_index(state: State<'_, AppState>) {
    state.index_cancel.store(true, Ordering::Relaxed);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let db = Database::open_default().expect("Nie można otworzyć bazy SQLite");
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            db: Arc::new(Mutex::new(db)),
            index_cancel: Arc::new(AtomicBool::new(false)),
        })
        .invoke_handler(tauri::generate_handler![
            get_environment_status,
            list_mtp,
            get_db_path,
            set_db_path,
            get_settings,
            save_settings,
            list_authors,
            create_author,
            delete_author,
            list_devices,
            upsert_device,
            delete_device,
            clear_import_history,
            read_file_preview,
            plan_import,
            run_import,
            start_archive_index,
            cancel_archive_index,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
