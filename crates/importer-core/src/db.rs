use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Author {
    pub id: i64,
    pub name: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: i64,
    pub label: String,
    pub make: String,
    pub model: String,
    pub serial_number: Option<String>,
    pub author_id: i64,
    pub author_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MediaMode {
    #[default]
    #[serde(alias = "BothSameRule")]
    AllSameRule,
    #[serde(alias = "BothSeparateRules")]
    SeparateRules,
    ImagesOnly,
    RawOnly,
    VideosOnly,
    ImagesAndRawOnly,
    ImagesAndVideosOnly,
    RawAndVideosOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub dest_root: String,
    pub raw_dest_root: String,
    pub video_dest_root: String,
    pub folder_template: String,
    pub raw_folder_template: String,
    pub video_folder_template: String,
    pub media_mode: MediaMode,
    pub filename_template: String,
    pub unknown_date_folder: String,
    pub write_missing_author: bool,
    pub date_fallback_mtime: bool,
    pub move_local_files: bool,
    pub dedup_global_history: bool,
    pub exiftool_path: Option<String>,
    pub language: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            dest_root: String::new(),
            raw_dest_root: String::new(),
            video_dest_root: String::new(),
            folder_template: "{YYYY}/{MM}/{DD}".to_string(),
            raw_folder_template: "{YYYY}/{MM}/{DD}".to_string(),
            video_folder_template: "{YYYY}/{MM}/{DD}".to_string(),
            media_mode: MediaMode::AllSameRule,
            filename_template: String::new(),
            unknown_date_folder: "_Nieznana_Data".to_string(),
            write_missing_author: true,
            date_fallback_mtime: true,
            move_local_files: false,
            dedup_global_history: false,
            exiftool_path: None,
            language: "pl".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbConfig {
    pub db_path: String,
}

pub fn db_config_file_path() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("MediaImporter").join("db_config.json")
}

pub fn default_db_path() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("MediaImporter").join("importer.db")
}

pub fn load_db_config() -> DbConfig {
    let cfg_path = db_config_file_path();
    if let Ok(raw) = std::fs::read_to_string(&cfg_path) {
        if let Ok(cfg) = serde_json::from_str::<DbConfig>(&raw) {
            if !cfg.db_path.trim().is_empty() {
                return cfg;
            }
        }
    }
    DbConfig {
        db_path: default_db_path().to_string_lossy().to_string(),
    }
}

pub fn save_db_config(cfg: &DbConfig) -> Result<()> {
    let cfg_path = db_config_file_path();
    if let Some(parent) = cfg_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(cfg_path, serde_json::to_string_pretty(cfg)?)?;
    Ok(())
}

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open_default() -> Result<Self> {
        let cfg = load_db_config();
        let db_path = PathBuf::from(cfg.db_path.trim());
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Self::open(&db_path)
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Failed to open SQLite database at {}", path.display()))?;
        let db = Self { conn };
        db.configure_multiuser_pragmas()?;
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    /// Configures SQLite for safe multi-user access over SMB/NAS shares:
    /// - `busy_timeout = 10000` waits up to 10s when another user holds a write lock.
    /// - `journal_mode = DELETE` avoids WAL shared-memory issues across SMB network hosts.
    /// - `synchronous = FULL` ensures durability on network storage.
    fn configure_multiuser_pragmas(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA busy_timeout = 10000;
            PRAGMA journal_mode = DELETE;
            PRAGMA synchronous = FULL;
            "#,
        )?;
        Ok(())
    }

    /// Safely copies the current database to `dest_path` using SQLite `VACUUM INTO`.
    pub fn export_copy_to(&self, dest_path: &Path) -> Result<()> {
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let dest_str = dest_path.to_string_lossy().replace('\'', "''");
        self.conn
            .execute(&format!("VACUUM INTO '{dest_str}'"), [])
            .with_context(|| format!("Nie udało się skopiować bazy do {}", dest_path.display()))?;
        Ok(())
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS authors (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE IF NOT EXISTS devices (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                label TEXT NOT NULL,
                make TEXT NOT NULL DEFAULT '',
                model TEXT NOT NULL DEFAULT '',
                serial_number TEXT,
                author_id INTEGER NOT NULL REFERENCES authors(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS import_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                blake3_hash TEXT NOT NULL UNIQUE,
                dest_hash TEXT NOT NULL DEFAULT '',
                pixel_hash TEXT NOT NULL DEFAULT '',
                source_path TEXT NOT NULL,
                dest_path TEXT NOT NULL,
                imported_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )?;
        // Migrate existing databases that lack `dest_hash` or `pixel_hash`
        let _ = self.conn.execute(
            "ALTER TABLE import_history ADD COLUMN dest_hash TEXT NOT NULL DEFAULT ''",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE import_history ADD COLUMN pixel_hash TEXT NOT NULL DEFAULT ''",
            [],
        );
        let _ = self.conn.execute_batch(
            r#"
            CREATE INDEX IF NOT EXISTS idx_import_history_dest_path ON import_history(dest_path);
            CREATE INDEX IF NOT EXISTS idx_import_history_pixel_hash ON import_history(pixel_hash);
            "#,
        );
        Ok(())
    }

    pub fn list_authors(&self) -> Result<Vec<Author>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, created_at FROM authors ORDER BY name COLLATE NOCASE")?;
        let rows = stmt.query_map([], |row| {
            Ok(Author {
                id: row.get(0)?,
                name: row.get(1)?,
                created_at: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn create_author(&self, name: &str) -> Result<Author> {
        let trimmed = name.trim();
        anyhow::ensure!(!trimmed.is_empty(), "Nazwa autora nie może być pusta");
        self.conn
            .execute("INSERT INTO authors (name) VALUES (?1)", params![trimmed])?;
        let id = self.conn.last_insert_rowid();
        let created_at: String = self.conn.query_row(
            "SELECT created_at FROM authors WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        Ok(Author {
            id,
            name: trimmed.to_string(),
            created_at,
        })
    }

    pub fn delete_author(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM authors WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_devices(&self) -> Result<Vec<Device>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.id, d.label, d.make, d.model, d.serial_number, d.author_id, a.name
             FROM devices d
             JOIN authors a ON a.id = d.author_id
             ORDER BY d.label COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Device {
                id: row.get(0)?,
                label: row.get(1)?,
                make: row.get(2)?,
                model: row.get(3)?,
                serial_number: row.get(4)?,
                author_id: row.get(5)?,
                author_name: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn upsert_device(
        &self,
        id: Option<i64>,
        label: &str,
        make: &str,
        model: &str,
        serial_number: Option<&str>,
        author_id: i64,
    ) -> Result<i64> {
        let serial = serial_number.map(str::trim).filter(|s| !s.is_empty());
        if let Some(existing_id) = id {
            self.conn.execute(
                "UPDATE devices SET label = ?1, make = ?2, model = ?3, serial_number = ?4, author_id = ?5 WHERE id = ?6",
                params![label.trim(), make.trim(), model.trim(), serial, author_id, existing_id],
            )?;
            Ok(existing_id)
        } else {
            self.conn.execute(
                "INSERT INTO devices (label, make, model, serial_number, author_id) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![label.trim(), make.trim(), model.trim(), serial, author_id],
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    pub fn delete_device(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM devices WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Resolves the author name for a device using Make + Model + optional SerialNumber.
    /// Prefers an exact serial match when `serial` is present; falls back to Make + Model without serial.
    pub fn find_author_for_device(
        &self,
        make: Option<&str>,
        model: Option<&str>,
        serial: Option<&str>,
    ) -> Result<Option<String>> {
        let make_n = make.unwrap_or("").trim().to_ascii_lowercase();
        let model_n = model.unwrap_or("").trim().to_ascii_lowercase();
        if make_n.is_empty() && model_n.is_empty() {
            return Ok(None);
        }

        if let Some(sn) = serial.map(str::trim).filter(|s| !s.is_empty()) {
            let found: Option<String> = self
                .conn
                .query_row(
                    "SELECT a.name FROM devices d
                     JOIN authors a ON a.id = d.author_id
                     WHERE lower(trim(d.make)) = ?1
                       AND lower(trim(d.model)) = ?2
                       AND lower(trim(coalesce(d.serial_number, ''))) = ?3
                     LIMIT 1",
                    params![make_n, model_n, sn.to_ascii_lowercase()],
                    |r| r.get(0),
                )
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }

        let found: Option<String> = self
            .conn
            .query_row(
                "SELECT a.name FROM devices d
                 JOIN authors a ON a.id = d.author_id
                 WHERE lower(trim(d.make)) = ?1
                   AND lower(trim(d.model)) = ?2
                   AND (d.serial_number IS NULL OR trim(d.serial_number) = '')
                 LIMIT 1",
                params![make_n, model_n],
                |r| r.get(0),
            )
            .optional()?;
        if found.is_some() {
            return Ok(found);
        }

        // Fallback: match when user left `make` empty and put "Make Model" or just "Model" into `model`
        let combined = if make_n.is_empty() {
            model_n.clone()
        } else if model_n.is_empty() {
            make_n.clone()
        } else {
            format!("{make_n} {model_n}")
        };
        let fallback: Option<String> = self
            .conn
            .query_row(
                "SELECT a.name FROM devices d
                 JOIN authors a ON a.id = d.author_id
                 WHERE trim(d.make) = ''
                   AND (lower(trim(d.model)) = ?1 OR lower(trim(d.model)) = ?2)
                   AND (d.serial_number IS NULL OR trim(d.serial_number) = '')
                 LIMIT 1",
                params![model_n, combined],
                |r| r.get(0),
            )
            .optional()?;
        Ok(fallback)
    }

    pub fn has_hash(&self, blake3_hash: &str) -> Result<Option<String>> {
        let dest: Option<String> = self
            .conn
            .query_row(
                "SELECT dest_path FROM import_history WHERE blake3_hash = ?1 LIMIT 1",
                params![blake3_hash],
                |r| r.get(0),
            )
            .optional()?;
        Ok(dest)
    }

    pub fn has_pixel_hash(&self, pixel_hash: &str) -> Result<Option<String>> {
        if pixel_hash.is_empty() {
            return Ok(None);
        }
        let dest: Option<String> = self
            .conn
            .query_row(
                "SELECT dest_path FROM import_history WHERE pixel_hash = ?1 LIMIT 1",
                params![pixel_hash],
                |r| r.get(0),
            )
            .optional()?;
        Ok(dest)
    }

    pub fn has_dest_path(&self, dest_path: &str) -> Result<bool> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM import_history WHERE dest_path = ?1 LIMIT 1",
                params![dest_path],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn record_import(
        &self,
        blake3_hash: &str,
        dest_hash: &str,
        pixel_hash: &str,
        source_path: &str,
        dest_path: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO import_history (blake3_hash, dest_hash, pixel_hash, source_path, dest_path, imported_at)
             VALUES (?1, ?2, ?3, ?4, ?5, datetime('now'))
             ON CONFLICT(blake3_hash) DO UPDATE SET
               dest_hash = excluded.dest_hash,
               pixel_hash = excluded.pixel_hash,
               source_path = excluded.source_path,
               dest_path = excluded.dest_path,
               imported_at = datetime('now')",
            params![blake3_hash, dest_hash, pixel_hash, source_path, dest_path],
        )?;
        Ok(())
    }

    pub fn matches_dest_record(
        &self,
        source_hash: &str,
        dest_path: &str,
        disk_hash: &str,
    ) -> Result<bool> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM import_history
                 WHERE blake3_hash = ?1
                   AND dest_path = ?2
                   AND (dest_hash = ?3 OR dest_hash = '')
                 LIMIT 1",
                params![source_hash, dest_path, disk_hash],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn remove_import_hash(&self, blake3_hash: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM import_history WHERE blake3_hash = ?1",
            params![blake3_hash],
        )?;
        Ok(())
    }

    pub fn clear_import_history(&self) -> Result<usize> {
        let count = self.conn.execute("DELETE FROM import_history", [])?;
        Ok(count)
    }

    pub fn load_settings(&self) -> Result<AppSettings> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'app_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match json {
            Some(s) => Ok(serde_json::from_str(&s).unwrap_or_default()),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let json = serde_json::to_string(settings)?;
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![json],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_device_with_serial_priority() {
        let db = Database::open_in_memory().unwrap();
        let jan = db.create_author("Jan").unwrap();
        let anna = db.create_author("Anna").unwrap();

        db.upsert_device(None, "iPhone Jana", "Apple", "iPhone 15 Pro", Some("SN111"), jan.id)
            .unwrap();
        db.upsert_device(None, "iPhone Anny", "Apple", "iPhone 15 Pro", None, anna.id)
            .unwrap();

        assert_eq!(
            db.find_author_for_device(Some("Apple"), Some("iPhone 15 Pro"), Some("SN111"))
                .unwrap()
                .as_deref(),
            Some("Jan")
        );
        assert_eq!(
            db.find_author_for_device(Some("Apple"), Some("iPhone 15 Pro"), Some("OTHER"))
                .unwrap()
                .as_deref(),
            Some("Anna")
        );
    }
}
