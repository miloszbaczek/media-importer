use crate::author_rules::DeviceAuthorRule;
use anyhow::Result;
use chrono::NaiveDateTime;
use std::path::Path;

/// Minimal metadata snapshot required for folder/filename organization and author resolution.
#[derive(Debug, Clone, Default)]
pub struct BasicMediaMetadata {
    pub timestamp: Option<NaiveDateTime>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub author: Option<String>,
}

/// Port for reading media metadata (implemented by ExifTool/kamadak-exif in `importer-core`,
/// or by `crates/meta` / `craft-metadata` in LightCraft).
pub trait MetadataReader {
    fn read_basic_metadata(&self, path: &Path) -> BasicMediaMetadata;
}

/// Port for writing a missing Author/Creator tag onto a media file or sidecar.
pub trait MetadataAuthorWriter {
    fn write_author(&self, path: &Path, author: &str) -> Result<()>;
}

/// Port for loading device-to-author mapping rules (from SQLite in `importer-core`,
/// or from LightCraft's catalog/config).
pub trait DeviceRuleStore {
    fn list_device_author_rules(&self) -> Result<Vec<DeviceAuthorRule>>;
}

/// Port for content-hash deduplication lookups.
pub trait HashDedupeStore {
    fn find_by_file_hash(&self, blake3_hash: &str) -> Result<Option<String>>;
    fn find_by_pixel_hash(&self, pixel_hash: &str) -> Result<Option<String>>;
}
