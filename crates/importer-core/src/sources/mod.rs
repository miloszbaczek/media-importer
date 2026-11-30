pub mod mtp;
pub mod takeout;

use crate::formats::classify_extension;
use anyhow::Result;
use chrono::{DateTime, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SourceKind {
    Local,
    GoogleTakeoutZip,
    MtpDevice,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredMedia {
    pub source_kind: SourceKind,
    pub display_source: String,
    pub local_path: Option<PathBuf>,
    pub mtp_device_id: Option<String>,
    pub mtp_object_id: Option<String>,
    pub takeout_timestamp: Option<NaiveDateTime>,
    pub file_mtime: Option<NaiveDateTime>,
    pub size_bytes: u64,
    pub orig_name: String,
    pub ext: String,
}

/// Scans a local folder, SD card, USB drive, or extracted Google Takeout directory.
pub fn scan_local_directory(root: &Path) -> Result<Vec<DiscoveredMedia>> {
    let mut results = Vec::new();
    for entry in WalkDir::new(root).follow_links(false).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(e) if classify_extension(e).is_some() => e.to_string(),
            _ => continue,
        };
        let orig_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();

        let meta = entry.metadata().ok();
        let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let file_mtime = meta
            .and_then(|m| m.modified().ok())
            .map(|st| DateTime::<Local>::from(st).naive_local());

        let takeout_timestamp = takeout::read_takeout_timestamp(path);

        results.push(DiscoveredMedia {
            source_kind: SourceKind::Local,
            display_source: path.to_string_lossy().to_string(),
            local_path: Some(path.to_path_buf()),
            mtp_device_id: None,
            mtp_object_id: None,
            takeout_timestamp,
            file_mtime,
            size_bytes,
            orig_name,
            ext,
        });
    }
    Ok(results)
}

/// Extracts a Google Takeout `.zip` archive into `staging_dir` and scans the extracted media + `.json` sidecars.
pub fn scan_takeout_zip(zip_path: &Path, staging_dir: &Path) -> Result<Vec<DiscoveredMedia>> {
    std::fs::create_dir_all(staging_dir)?;
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = staging_dir.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out_file = std::fs::File::create(&out_path)?;
            std::io::copy(&mut entry, &mut out_file)?;
        }
    }

    let mut items = scan_local_directory(staging_dir)?;
    for item in &mut items {
        item.source_kind = SourceKind::GoogleTakeoutZip;
    }
    Ok(items)
}

/// Lists available drive roots on Windows (e.g. `C:\`, `E:\`) or `/` on Unix.
pub fn list_removable_and_local_drives() -> Vec<String> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .filter_map(|letter| {
                let p = format!("{}:\\", letter as char);
                if Path::new(&p).exists() {
                    Some(p)
                } else {
                    None
                }
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".to_string()]
    }
}
