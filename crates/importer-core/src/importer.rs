use crate::db::{AppSettings, Database, MediaMode};
use crate::formats::{classify_extension, MediaKind};
use crate::metadata::{find_exiftool, read_metadata_hybrid, ExifToolRunner};
use crate::sources::mtp::{download_mtp_object, scan_mtp_device};
use crate::sources::{scan_local_directory, scan_takeout_zip, DiscoveredMedia, SourceKind};
use crate::tokens::{resolve_filename_template, resolve_folder_template, unique_target_path, TokenContext};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictResolution {
    Rename,
    Overwrite,
    Skip,
}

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
    pub has_name_conflict: bool,
    pub conflict_resolution: Option<ConflictResolution>,
    pub detected_make: Option<String>,
    pub detected_model: Option<String>,
    pub detected_serial: Option<String>,
    pub existing_author: Option<String>,
    pub resolved_author: Option<String>,
    pub will_write_author: bool,
    pub timestamp_display: Option<String>,
    pub size_bytes: u64,
    pub media_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPlanSummary {
    pub total_scanned: usize,
    pub to_import: usize,
    pub duplicates: usize,
    pub conflicts_count: usize,
    pub image_count: usize,
    pub raw_count: usize,
    pub video_count: usize,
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

/// For JPEG files, hashes only the compressed image bitstream from the Start-Of-Scan (`0xFF 0xDA`)
/// marker to EOF, ignoring EXIF/XMP/IPTC metadata headers added after import.
pub fn compute_jpeg_scan_blake3(path: &Path) -> Option<String> {
    let ext = path.extension().and_then(|e| e.to_str())?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "jpe" | "jfif") {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 3 < data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = data[i + 1];
        if marker == 0xDA {
            // SOS marker: hash from here to end of file
            let hash = blake3::hash(&data[i..]);
            return Some(hash.to_hex().to_string());
        }
        if marker == 0xD9 || marker == 0x00 {
            break;
        }
        if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            i += 2;
            continue;
        }
        let seg_len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        if seg_len < 2 {
            break;
        }
        i += 2 + seg_len;
    }
    None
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
    let raw_dest_root = if settings.raw_dest_root.trim().is_empty() {
        dest_root.clone()
    } else {
        PathBuf::from(settings.raw_dest_root.trim())
    };
    let video_dest_root = if settings.video_dest_root.trim().is_empty() {
        dest_root.clone()
    } else {
        PathBuf::from(settings.video_dest_root.trim())
    };
    let has_any_dest = !settings.dest_root.trim().is_empty()
        || (settings.media_mode == MediaMode::RawOnly && !settings.raw_dest_root.trim().is_empty())
        || (settings.media_mode == MediaMode::VideosOnly
            && !settings.video_dest_root.trim().is_empty());
    anyhow::ensure!(
        has_any_dest,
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
    let mut conflicts_count = 0usize;
    let mut image_count = 0usize;
    let mut raw_count = 0usize;
    let mut video_count = 0usize;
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

        let kind = classify_extension(&media.ext).unwrap_or(MediaKind::Image);
        match kind {
            MediaKind::Image => image_count += 1,
            MediaKind::Raw => raw_count += 1,
            MediaKind::Video => video_count += 1,
        }

        let include = match settings.media_mode {
            MediaMode::AllSameRule | MediaMode::SeparateRules => true,
            MediaMode::ImagesOnly => kind == MediaKind::Image,
            MediaMode::RawOnly => kind == MediaKind::Raw,
            MediaMode::VideosOnly => kind == MediaKind::Video,
            MediaMode::ImagesAndRawOnly => matches!(kind, MediaKind::Image | MediaKind::Raw),
            MediaMode::ImagesAndVideosOnly => matches!(kind, MediaKind::Image | MediaKind::Video),
            MediaMode::RawAndVideosOnly => matches!(kind, MediaKind::Raw | MediaKind::Video),
        };
        if !include {
            continue;
        }
        let local_path = media
            .local_path
            .as_ref()
            .context("Missing staged or local file path")?;

        let meta = read_metadata_hybrid(local_path, exiftool.as_ref());
        let hash = compute_blake3(local_path)?;
        let pixel_hash = compute_jpeg_scan_blake3(local_path).unwrap_or_default();
        let existing_dup = if settings.dedup_global_history {
            let by_hash = match db.has_hash(&hash)? {
                Some(p) if Path::new(&p).exists() => Some(p),
                Some(_) => {
                    let _ = db.remove_import_hash(&hash);
                    None
                }
                None => None,
            };
            if by_hash.is_some() {
                by_hash
            } else if !pixel_hash.is_empty() {
                match db.has_pixel_hash(&pixel_hash)? {
                    Some(p) if Path::new(&p).exists() => Some(p),
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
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

        let use_separate = settings.media_mode == MediaMode::SeparateRules;
        let active_template = match kind {
            MediaKind::Raw if use_separate => {
                let rt = settings.raw_folder_template.trim();
                if rt.is_empty() { settings.folder_template.as_str() } else { rt }
            }
            MediaKind::Video if use_separate => {
                let vt = settings.video_folder_template.trim();
                if vt.is_empty() { settings.folder_template.as_str() } else { vt }
            }
            _ => settings.folder_template.as_str(),
        };

        let active_root = match kind {
            MediaKind::Raw if use_separate || settings.media_mode == MediaMode::RawOnly => {
                &raw_dest_root
            }
            MediaKind::Video if use_separate || settings.media_mode == MediaMode::VideosOnly => {
                &video_dest_root
            }
            _ => &dest_root,
        };

        let rel_dir = resolve_folder_template(active_template, &ctx);
        let target_dir = active_root.join(rel_dir);
        let target_name =
            resolve_filename_template(Some(settings.filename_template.as_str()), &ctx);
        let raw_target = target_dir.join(&target_name);

        let mut is_duplicate = is_duplicate;
        let mut existing_dup = existing_dup;
        let mut has_name_conflict = false;
        let target_path = if !is_duplicate && raw_target.exists() {
            if let Ok(disk_hash) = compute_blake3(&raw_target) {
                let raw_target_str = raw_target.to_string_lossy();
                let same_by_bytes = disk_hash == hash;
                let same_by_record = db
                    .matches_dest_record(&hash, &raw_target_str, &disk_hash)
                    .unwrap_or(false);
                let same_by_jpeg_pixels = if !same_by_bytes && !same_by_record {
                    match (
                        compute_jpeg_scan_blake3(local_path),
                        compute_jpeg_scan_blake3(&raw_target),
                    ) {
                        (Some(a), Some(b)) => a == b,
                        _ => false,
                    }
                } else {
                    false
                };

                if same_by_bytes || same_by_record || same_by_jpeg_pixels {
                    is_duplicate = true;
                    existing_dup = Some(raw_target_str.to_string());
                    raw_target
                } else {
                    has_name_conflict = true;
                    conflicts_count += 1;
                    raw_target
                }
            } else {
                has_name_conflict = true;
                conflicts_count += 1;
                raw_target
            }
        } else {
            raw_target
        };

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
            has_name_conflict,
            conflict_resolution: None,
            detected_make: meta.make,
            detected_model: meta.model,
            detected_serial: meta.serial_number,
            existing_author: meta.author,
            resolved_author,
            will_write_author,
            timestamp_display: effective_ts.map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string()),
            size_bytes: media.size_bytes,
            media_kind: match kind {
                MediaKind::Image => "image",
                MediaKind::Raw => "raw",
                MediaKind::Video => "video",
            }
            .to_string(),
        });
    }

    Ok(ImportPlanSummary {
        total_scanned: total_discovered,
        to_import,
        duplicates,
        conflicts_count,
        image_count,
        raw_count,
        video_count,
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

        let file_name = item
            .target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file");

        let final_target = if item.has_name_conflict {
            match item.conflict_resolution.unwrap_or(ConflictResolution::Rename) {
                ConflictResolution::Skip => {
                    skipped_duplicates += 1;
                    continue;
                }
                ConflictResolution::Overwrite => item.target_path.clone(),
                ConflictResolution::Rename => unique_target_path(target_dir, file_name),
            }
        } else {
            unique_target_path(target_dir, file_name)
        };

        let transfer_res = if settings.move_local_files && item.source_kind == SourceKind::Local {
            if final_target.exists() {
                let _ = std::fs::remove_file(&final_target);
            }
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

        let dest_hash = compute_blake3(&final_target).unwrap_or_else(|_| item.blake3_hash.clone());
        let pixel_hash = compute_jpeg_scan_blake3(&final_target).unwrap_or_default();
        if let Err(e) = db.record_import(
            &item.blake3_hash,
            &dest_hash,
            &pixel_hash,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveIndexReport {
    pub scanned: usize,
    pub newly_indexed: usize,
    pub already_indexed: usize,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

/// Scans an existing media archive (e.g. on a NAS) and indexes file hashes into `import_history`.
/// Skips files whose destination path is already indexed, making it safe to cancel and resume.
pub fn index_existing_archive_with_progress<F>(
    db: &Database,
    archive_root: &Path,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<ArchiveIndexReport>
where
    F: FnMut(ProgressEvent),
{
    anyhow::ensure!(
        archive_root.is_dir(),
        "Wskazana ścieżka archiwum nie istnieje lub nie jest folderem"
    );

    let files: Vec<PathBuf> = WalkDir::new(archive_root)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .and_then(classify_extension)
                .is_some()
        })
        .collect();

    let total = files.len();
    let mut scanned = 0usize;
    let mut newly_indexed = 0usize;
    let mut already_indexed = 0usize;
    let mut cancelled = false;
    let mut errors = Vec::new();

    for (idx, path) in files.into_iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        scanned += 1;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        on_progress(ProgressEvent {
            phase: "indexing".to_string(),
            current: idx + 1,
            total,
            current_file: file_name,
        });

        let path_str = path.to_string_lossy().to_string();
        if db.has_dest_path(&path_str).unwrap_or(false) {
            already_indexed += 1;
            continue;
        }

        match compute_blake3(&path) {
            Ok(hash) => {
                let pixel_hash = compute_jpeg_scan_blake3(&path).unwrap_or_default();
                if let Err(e) = db.record_import(&hash, &hash, &pixel_hash, &path_str, &path_str) {
                    errors.push(format!("{path_str}: {e}"));
                } else {
                    newly_indexed += 1;
                }
            }
            Err(e) => errors.push(format!("{path_str}: {e}")),
        }
    }

    Ok(ArchiveIndexReport {
        scanned,
        newly_indexed,
        already_indexed,
        cancelled,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_videos_into_video_dest_root() {
        let base = std::env::temp_dir().join(format!("imp_sep_test_{}", std::process::id()));
        let src = base.join("src");
        let photo_dest = base.join("photos");
        let raw_dest = base.join("raws");
        let video_dest = base.join("videos");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.jpg"), b"fakejpg").unwrap();
        std::fs::write(src.join("b.cr3"), b"fakecr3").unwrap();
        std::fs::write(src.join("c.mp4"), b"fakemp4").unwrap();

        let db = Database::open_in_memory().unwrap();
        let mut settings = AppSettings::default();
        settings.dest_root = photo_dest.to_string_lossy().to_string();
        settings.raw_dest_root = raw_dest.to_string_lossy().to_string();
        settings.video_dest_root = video_dest.to_string_lossy().to_string();
        settings.folder_template = "{YYYY-MM}".to_string();
        settings.raw_folder_template = "RAW/{YYYY}".to_string();
        settings.video_folder_template = "Filmy/{YYYY}".to_string();
        settings.media_mode = MediaMode::SeparateRules;

        let plan = build_import_plan(
            &db,
            &settings,
            &ImportSourceRequest::LocalFolder {
                path: src.to_string_lossy().to_string(),
            },
            None,
        )
        .unwrap();

        assert_eq!(plan.image_count, 1);
        assert_eq!(plan.raw_count, 1);
        assert_eq!(plan.video_count, 1);
        let jpg_item = plan.items.iter().find(|i| i.media_kind == "image").unwrap();
        let raw_item = plan.items.iter().find(|i| i.media_kind == "raw").unwrap();
        let mp4_item = plan.items.iter().find(|i| i.media_kind == "video").unwrap();
        assert!(jpg_item.target_path.starts_with(&photo_dest));
        assert!(raw_item.target_path.starts_with(&raw_dest));
        assert!(mp4_item.target_path.starts_with(&video_dest));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn detects_identical_and_conflicting_files_on_disk_without_history() {
        let base = std::env::temp_dir().join(format!("imp_conf_test_{}", std::process::id()));
        let src = base.join("src");
        let dest = base.join("dest");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dest).unwrap();

        std::fs::write(src.join("same.jpg"), b"identical-content").unwrap();
        std::fs::write(dest.join("same.jpg"), b"identical-content").unwrap();

        std::fs::write(src.join("diff.jpg"), b"new-content").unwrap();
        std::fs::write(dest.join("diff.jpg"), b"old-content").unwrap();

        let db = Database::open_in_memory().unwrap();
        let mut settings = AppSettings::default();
        settings.dest_root = dest.to_string_lossy().to_string();
        settings.folder_template = ".".to_string();

        let plan = build_import_plan(
            &db,
            &settings,
            &ImportSourceRequest::LocalFolder {
                path: src.to_string_lossy().to_string(),
            },
            None,
        )
        .unwrap();

        assert_eq!(plan.duplicates, 1);
        assert_eq!(plan.conflicts_count, 1);
        let same_item = plan.items.iter().find(|i| i.source_display.ends_with("same.jpg")).unwrap();
        let diff_item = plan.items.iter().find(|i| i.source_display.ends_with("diff.jpg")).unwrap();
        assert!(same_item.is_duplicate);
        assert!(!same_item.has_name_conflict);
        assert!(!diff_item.is_duplicate);
        assert!(diff_item.has_name_conflict);

        let _ = std::fs::remove_dir_all(&base);
    }
}
