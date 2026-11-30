use crate::db::{AppSettings, Database};
use crate::metadata::{find_exiftool, read_metadata_hybrid, ExifToolRunner};
use crate::sources::mtp::{download_mtp_object, scan_mtp_device};
use crate::sources::{scan_local_directory, scan_takeout_zip, DiscoveredMedia, SourceKind};
use crate::tokens::{resolve_filename_template, resolve_folder_template, unique_target_path, TokenContext};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPlanItem {
    pub source_display: String,
    pub source_kind: SourceKind,
    pub local_path: Option<PathBuf>,
    pub mtp_device_id: Option<String>,
    pub mtp_object_id: Option<String>,
    pub target_path: PathBuf,
    pub blake3_hash: String,
    pub is_duplicate: bool,
    pub duplicate_existing_path: Option<String>,
    pub detected_make: Option<String>,
    pub detected_model: Option<String>,
    pub detected_serial: Option<String>,
    pub existing_author: Option<String>,
    pub resolved_author: Option<String>,
    pub will_write_author: bool,
    pub timestamp_display: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPlanSummary {
    pub total_scanned: usize,
    pub to_import: usize,
    pub duplicates: usize,
    pub missing_author_count: usize,
    pub unknown_date_count: usize,
    pub exiftool_available: bool,
    pub items: Vec<ImportPlanItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportExecutionReport {
    pub imported: usize,
    pub skipped_duplicates: usize,
    pub authors_written: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub phase: String,
    pub current: usize,
    pub total: usize,
    pub current_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum ImportSourceRequest {
    LocalFolder { path: String },
    TakeoutZip { path: String },
    MtpDevice { device_id: String },
}

pub fn compute_blake3(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

pub fn build_import_plan(
    db: &Database,
    settings: &AppSettings,
    source: &ImportSourceRequest,
    manual_author_override: Option<&str>,
) -> Result<ImportPlanSummary> {
    build_import_plan_with_progress(db, settings, source, manual_author_override, |_| {})
}

/// Scans the selected source with progress callbacks, reads EXIF/Takeout/mtime metadata,
/// resolves device->author mappings, and computes BLAKE3 hashes for deduplication.
pub fn build_import_plan_with_progress<F>(
    db: &Database,
    settings: &AppSettings,
    source: &ImportSourceRequest,
    manual_author_override: Option<&str>,
    mut on_progress: F,
) -> Result<ImportPlanSummary>
where
    F: FnMut(ProgressEvent),
{
    let dest_root = PathBuf::from(settings.dest_root.trim());
    anyhow::ensure!(
        !settings.dest_root.trim().is_empty(),
        "Wskaż folder docelowy (główny) przed planowaniem importu"
    );

    let exiftool_path = find_exiftool(settings.exiftool_path.as_deref());
    let exiftool = exiftool_path.map(ExifToolRunner::new);

    let staging_base = std::env::temp_dir().join("media_importer_staging");
    let discovered: Vec<DiscoveredMedia> = match source {
        ImportSourceRequest::LocalFolder { path } => scan_local_directory(Path::new(path))?,
        ImportSourceRequest::TakeoutZip { path } => {
            let zip_stage = staging_base.join(format!("takeout_{}", std::process::id()));
            scan_takeout_zip(Path::new(path), &zip_stage)?
        }
        ImportSourceRequest::MtpDevice { device_id } => {
            let mtp_stage = staging_base.join(format!("mtp_{}", std::process::id()));
            let mtp_items = scan_mtp_device(device_id)?;
            let mut list = Vec::with_capacity(mtp_items.len());
            for item in mtp_items {
                let staged = mtp_stage.join(&item.relative_path);
                download_mtp_object(&item.device_id, &item.object_id, &staged)?;
                let p = Path::new(&item.name);
                list.push(DiscoveredMedia {
                    source_kind: SourceKind::MtpDevice,
                    display_source: format!("MTP: {}", item.relative_path),
                    local_path: Some(staged),
                    mtp_device_id: Some(item.device_id),
                    mtp_object_id: Some(item.object_id),
                    takeout_timestamp: None,
                    file_mtime: None,
                    size_bytes: item.size_bytes,
                    orig_name: p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file")
                        .to_string(),
                    ext: p
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_string(),
                });
            }
            list
        }
    };

    let mut items = Vec::with_capacity(discovered.len());
    let mut to_import = 0usize;
    let mut duplicates = 0usize;
    let mut missing_author_count = 0usize;
    let mut unknown_date_count = 0usize;

    let total_discovered = discovered.len();
    for (idx, media) in discovered.into_iter().enumerate() {
        on_progress(ProgressEvent {
            phase: "scanning".to_string(),
            current: idx + 1,
            total: total_discovered,
            current_file: format!("{}.{}", media.orig_name, media.ext),
        });
        let local_path = media
            .local_path
            .as_ref()
            .context("Missing staged or local file path")?;

        let meta = read_metadata_hybrid(local_path, exiftool.as_ref());
        let hash = compute_blake3(local_path)?;
        let existing_dup = match db.has_hash(&hash)? {
            Some(p) if Path::new(&p).exists() => Some(p),
            Some(_) => {
                // Stale record: file was deleted from disk, allow re-import
                let _ = db.remove_import_hash(&hash);
                None
            }
            None => None,
        };
        let is_duplicate = existing_dup.is_some();

        let effective_ts = meta
            .timestamp
            .or(media.takeout_timestamp)
            .or_else(|| {
                if settings.date_fallback_mtime {
                    media.file_mtime
                } else {
                    None
                }
            });

        if effective_ts.is_none() {
            unknown_date_count += 1;
        }

        let mapped_author = db.find_author_for_device(
            meta.make.as_deref(),
            meta.model.as_deref(),
            meta.serial_number.as_deref(),
        )?;

        let resolved_author = meta
            .author
            .clone()
            .or(mapped_author)
            .or_else(|| {
                manual_author_override
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            });

        let will_write_author =
            settings.write_missing_author && meta.author.is_none() && resolved_author.is_some();

        if resolved_author.is_none() {
            missing_author_count += 1;
        }

        let ctx = TokenContext {
            timestamp: effective_ts,
            author: resolved_author.clone(),
            make: meta.make.clone(),
            model: meta.model.clone(),
            orig_name: media.orig_name.clone(),
            ext: media.ext.clone(),
            unknown_date_folder: settings.unknown_date_folder.clone(),
        };

        let rel_dir = resolve_folder_template(&settings.folder_template, &ctx);
        let target_dir = dest_root.join(rel_dir);
        let target_name =
            resolve_filename_template(Some(settings.filename_template.as_str()), &ctx);
        let target_path = unique_target_path(&target_dir, &target_name);

        if is_duplicate {
            duplicates += 1;
        } else {
            to_import += 1;
        }

        items.push(ImportPlanItem {
            source_display: media.display_source,
            source_kind: media.source_kind,
            local_path: media.local_path,
            mtp_device_id: media.mtp_device_id,
            mtp_object_id: media.mtp_object_id,
            target_path,
            blake3_hash: hash,
            is_duplicate,
            duplicate_existing_path: existing_dup,
            detected_make: meta.make,
            detected_model: meta.model,
            detected_serial: meta.serial_number,
            existing_author: meta.author,
            resolved_author,
            will_write_author,
            timestamp_display: effective_ts.map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string()),
            size_bytes: media.size_bytes,
        });
    }

    Ok(ImportPlanSummary {
        total_scanned: items.len(),
        to_import,
        duplicates,
        missing_author_count,
        unknown_date_count,
        exiftool_available: exiftool.is_some(),
        items,
    })
}

pub fn execute_import_plan(
    db: &Database,
    settings: &AppSettings,
    plan: &ImportPlanSummary,
) -> Result<ImportExecutionReport> {
    execute_import_plan_with_progress(db, settings, plan, |_| {})
}

/// Executes a previously generated `ImportPlanSummary`, emitting progress events for each file.
pub fn execute_import_plan_with_progress<F>(
    db: &Database,
    settings: &AppSettings,
    plan: &ImportPlanSummary,
    mut on_progress: F,
) -> Result<ImportExecutionReport>
where
    F: FnMut(ProgressEvent),
{
    let exiftool = find_exiftool(settings.exiftool_path.as_deref()).map(ExifToolRunner::new);
    let mut imported = 0usize;
    let mut skipped_duplicates = 0usize;
    let mut authors_written = 0usize;
    let mut errors = Vec::new();
    let total_to_copy = plan.items.iter().filter(|i| !i.is_duplicate).count();
    let mut processed_copy = 0usize;

    for item in &plan.items {
        if item.is_duplicate {
            skipped_duplicates += 1;
            continue;
        }
        processed_copy += 1;
        let file_label = item
            .target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&item.source_display)
            .to_string();
        on_progress(ProgressEvent {
            phase: "importing".to_string(),
            current: processed_copy,
            total: total_to_copy,
            current_file: file_label,
        });

        let Some(src) = item.local_path.as_ref() else {
            errors.push(format!("Brak ścieżki źródłowej dla {}", item.source_display));
            continue;
        };

        let target_dir = item
            .target_path
            .parent()
            .unwrap_or_else(|| Path::new("."));
        if let Err(e) = std::fs::create_dir_all(target_dir) {
            errors.push(format!("Nie można utworzyć folderu {}: {e}", target_dir.display()));
            continue;
        }

        let final_target = unique_target_path(
            target_dir,
            item.target_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file"),
        );

        let transfer_res = if settings.move_local_files && item.source_kind == SourceKind::Local {
            std::fs::rename(src, &final_target).or_else(|_| {
                std::fs::copy(src, &final_target)?;
                std::fs::remove_file(src)
            })
        } else {
            std::fs::copy(src, &final_target).map(|_| ())
        };

        if let Err(e) = transfer_res {
            errors.push(format!("Błąd kopiowania {}: {e}", item.source_display));
            continue;
        }

        if item.will_write_author {
            if let (Some(et), Some(author)) = (exiftool.as_ref(), item.resolved_author.as_deref())
            {
                match et.write_author(&final_target, author) {
                    Ok(()) => authors_written += 1,
                    Err(e) => errors.push(format!(
                        "Skopiowano {}, ale nie udało się zapisać autora w EXIF: {e}",
                        final_target.display()
                    )),
                }
            }
        }

        if let Err(e) = db.record_import(
            &item.blake3_hash,
            &item.source_display,
            &final_target.to_string_lossy(),
        ) {
            errors.push(format!("Błąd zapisu historii w bazie: {e}"));
        }

        imported += 1;
    }

    Ok(ImportExecutionReport {
        imported,
        skipped_duplicates,
        authors_written,
        errors,
    })
}
