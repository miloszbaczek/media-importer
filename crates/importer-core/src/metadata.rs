use crate::formats::supports_fast_rust_read;
use crate::ports::MetadataAuthorWriter;
use anyhow::{Context, Result};
use chrono::NaiveDateTime;
use nom_exif::{MediaParser, MediaSource, TrackInfo, TrackInfoTag};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaMetadata {
    pub timestamp: Option<NaiveDateTime>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub author: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub source_engine: String,
}

/// Discovers an `exiftool` executable from explicit config, PATH, or common Windows install locations.
pub fn find_exiftool(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }

    // Check bundled ExifTool next to the installed/running executable
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let bundled_candidates = [
                exe_dir.join("resources").join("exiftool").join("ExifTool.exe"),
                exe_dir.join("exiftool").join("ExifTool.exe"),
                exe_dir.join("resources").join("ExifTool.exe"),
                exe_dir.join("ExifTool.exe"),
            ];
            for cand in bundled_candidates {
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }

    let candidates = [
        "exiftool",
        "exiftool.exe",
        r"C:\Program Files\ExifTool\exiftool.exe",
        r"C:\Program Files (x86)\ExifTool\exiftool.exe",
    ];
    for cand in candidates {
        let pb = PathBuf::from(cand);
        if pb.is_file() {
            return Some(pb);
        }
        if let Ok(output) = Command::new(cand).arg("-ver").output() {
            if output.status.success() {
                return Some(pb);
            }
        }
    }

    if let Some(local) = dirs::data_local_dir() {
        let p = local.join("Programs").join("ExifTool").join("exiftool.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

struct ExifToolProcess {
    _child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

/// Persistent ExifTool sidecar runner using `-stay_open True -@ -`.
pub struct ExifToolRunner {
    exe_path: PathBuf,
    process: Mutex<Option<ExifToolProcess>>,
}

impl ExifToolRunner {
    pub fn new(exe_path: PathBuf) -> Self {
        Self {
            exe_path,
            process: Mutex::new(None),
        }
    }

    fn ensure_started(guard: &mut Option<ExifToolProcess>, exe: &Path) -> Result<()> {
        if guard.is_some() {
            return Ok(());
        }
        let mut child = Command::new(exe)
            .args(["-stay_open", "True", "-@", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("Failed to start ExifTool at {}", exe.display()))?;

        let stdin = BufWriter::new(child.stdin.take().context("No stdin")?);
        let stdout = BufReader::new(child.stdout.take().context("No stdout")?);
        *guard = Some(ExifToolProcess {
            _child: child,
            stdin,
            stdout,
        });
        Ok(())
    }

    fn run_args(&self, args: &[&str]) -> Result<String> {
        let mut guard = self.process.lock().expect("exiftool mutex poisoned");
        Self::ensure_started(&mut guard, &self.exe_path)?;
        let proc = guard.as_mut().unwrap();

        for arg in args {
            writeln!(proc.stdin, "{arg}")?;
        }
        writeln!(proc.stdin, "-execute")?;
        proc.stdin.flush()?;

        let mut output = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            let n = proc.stdout.read_line(&mut line)?;
            if n == 0 {
                *guard = None;
                break;
            }
            if line.trim_end() == "{ready}" {
                break;
            }
            output.push_str(&line);
        }
        Ok(output)
    }

    pub fn read_metadata(&self, path: &Path) -> Result<MediaMetadata> {
        let path_str = path.to_string_lossy();
        let raw = self.run_args(&[
            "-charset",
            "UTF8",
            "-j",
            "-n",
            "-DateTimeOriginal",
            "-CreateDate",
            "-MediaCreateDate",
            "-Make",
            "-Model",
            "-BodySerialNumber",
            "-SerialNumber",
            "-InternalSerialNumber",
            "-Artist",
            "-XPAuthor",
            "-Creator",
            "-Author",
            "-ImageWidth",
            "-ImageHeight",
            &path_str,
        ])?;

        let arr: Vec<serde_json::Value> = serde_json::from_str(&raw)
            .with_context(|| format!("Invalid ExifTool JSON output: {raw}"))?;
        let obj = arr.first().context("Empty ExifTool JSON array")?;

        let get_str = |keys: &[&str]| -> Option<String> {
            for k in keys {
                if let Some(v) = obj.get(*k) {
                    let s = match v {
                        serde_json::Value::String(s) => s.trim().to_string(),
                        serde_json::Value::Number(n) => n.to_string(),
                        _ => String::new(),
                    };
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
            None
        };

        let dt_str = get_str(&["DateTimeOriginal", "CreateDate", "MediaCreateDate"]);
        let timestamp = dt_str.as_deref().and_then(parse_exif_datetime);

        Ok(MediaMetadata {
            timestamp,
            make: get_str(&["Make"]),
            model: get_str(&["Model"]),
            serial_number: get_str(&[
                "BodySerialNumber",
                "SerialNumber",
                "InternalSerialNumber",
            ]),
            author: get_str(&["Artist", "XPAuthor", "Creator", "Author"]),
            width: obj.get("ImageWidth").and_then(|v| v.as_u64()).map(|n| n as u32),
            height: obj.get("ImageHeight").and_then(|v| v.as_u64()).map(|n| n as u32),
            source_engine: "ExifTool".to_string(),
        })
    }

    /// Writes the author tag onto the target file (never called on source files).
    pub fn write_author(&self, path: &Path, author: &str) -> Result<()> {
        let path_str = path.to_string_lossy();
        let artist = format!("-Artist={author}");
        let xp_author = format!("-XPAuthor={author}");
        let xmp_creator = format!("-XMP:Creator={author}");
        let iptc_byline = format!("-IPTC:By-line={author}");
        let qt_author = format!("-QuickTime:Author={author}");

        self.run_args(&[
            "-charset",
            "UTF8",
            "-charset",
            "iptc=UTF8",
            "-IPTC:CodedCharacterSet=UTF8",
            "-overwrite_original",
            &artist,
            &xp_author,
            &xmp_creator,
            &iptc_byline,
            &qt_author,
            &path_str,
        ])?;
        Ok(())
    }
}

impl MetadataAuthorWriter for ExifToolRunner {
    fn write_author(&self, path: &Path, author: &str) -> Result<()> {
        ExifToolRunner::write_author(self, path, author)
    }
}

/// Reads metadata using fast pure-Rust parsers first, falling back to `ExifTool` when needed.
pub fn read_metadata_hybrid(path: &Path, exiftool: Option<&ExifToolRunner>) -> MediaMetadata {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if supports_fast_rust_read(ext) {
        if let Some(fast) = try_fast_rust_read(path, ext) {
            // If we got timestamp and device info (or ExifTool isn't available), return fast result.
            if fast.timestamp.is_some() && (fast.make.is_some() || fast.model.is_some()) {
                return fast;
            }
            if exiftool.is_none() {
                return fast;
            }
            if let Some(et) = exiftool {
                if let Ok(full) = et.read_metadata(path) {
                    return full;
                }
            }
            return fast;
        }
    }

    if let Some(et) = exiftool {
        if let Ok(full) = et.read_metadata(path) {
            return full;
        }
    }

    MediaMetadata::default()
}

fn try_fast_rust_read(path: &Path, ext: &str) -> Option<MediaMetadata> {
    let lower = ext.to_ascii_lowercase();
    if matches!(lower.as_str(), "mp4" | "mov" | "m4v" | "3gp" | "heic" | "heif" | "avif") {
        if let Some(meta) = try_nom_exif(path) {
            return Some(meta);
        }
    }
    try_kamadak_exif(path).or_else(|| try_nom_exif(path))
}

fn try_kamadak_exif(path: &Path) -> Option<MediaMetadata> {
    let file = std::fs::File::open(path).ok()?;
    let mut bufreader = std::io::BufReader::new(&file);
    let exif = exif::Reader::new().read_from_container(&mut bufreader).ok()?;

    let get_field = |tag: exif::Tag| -> Option<String> {
        exif.get_field(tag, exif::In::PRIMARY)
            .map(|f| f.display_value().to_string().trim_matches('"').trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let dt_str = get_field(exif::Tag::DateTimeOriginal)
        .or_else(|| get_field(exif::Tag::DateTimeDigitized))
        .or_else(|| get_field(exif::Tag::DateTime));

    Some(MediaMetadata {
        timestamp: dt_str.as_deref().and_then(parse_exif_datetime),
        make: get_field(exif::Tag::Make),
        model: get_field(exif::Tag::Model),
        serial_number: get_field(exif::Tag::BodySerialNumber),
        author: get_field(exif::Tag::Artist),
        width: None,
        height: None,
        source_engine: "kamadak-exif".to_string(),
    })
}

fn try_nom_exif(path: &Path) -> Option<MediaMetadata> {
    let mut parser = MediaParser::new();
    let ms = MediaSource::file_path(path).ok()?;
    if ms.has_exif() {
        let iter: nom_exif::ExifIter = parser.parse(ms).ok()?;
        let exif: nom_exif::Exif = iter.into();
        let dt = exif
            .get(nom_exif::ExifTag::DateTimeOriginal)
            .or_else(|| exif.get(nom_exif::ExifTag::CreateDate))
            .and_then(|v| v.as_time().map(|t| t.naive_local()));
        let make = exif
            .get(nom_exif::ExifTag::Make)
            .and_then(|v| v.as_str().map(|s| s.trim().to_string()));
        let model = exif
            .get(nom_exif::ExifTag::Model)
            .and_then(|v| v.as_str().map(|s| s.trim().to_string()));
        return Some(MediaMetadata {
            timestamp: dt,
            make,
            model,
            serial_number: None,
            author: None,
            width: None,
            height: None,
            source_engine: "nom-exif".to_string(),
        });
    } else if ms.has_track() {
        let info: TrackInfo = parser.parse(ms).ok()?;
        let dt = info
            .get(TrackInfoTag::CreateDate)
            .and_then(|v| v.as_time().map(|t| t.naive_local()));
        let make = info
            .get(TrackInfoTag::Make)
            .and_then(|v| v.as_str().map(|s| s.trim().to_string()));
        let model = info
            .get(TrackInfoTag::Model)
            .and_then(|v| v.as_str().map(|s| s.trim().to_string()));
        let author = info
            .get(TrackInfoTag::Author)
            .and_then(|v| v.as_str().map(|s| s.trim().to_string()));
        return Some(MediaMetadata {
            timestamp: dt,
            make,
            model,
            serial_number: None,
            author,
            width: None,
            height: None,
            source_engine: "nom-exif".to_string(),
        });
    }
    None
}

/// Parses common EXIF/QuickTime date formats such as `2025:07:14 18:30:05` or `2025-07-14T18:30:05Z`.
pub fn parse_exif_datetime(raw: &str) -> Option<NaiveDateTime> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("0000:00:00") {
        return None;
    }
    let formats = [
        "%Y:%m:%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y:%m:%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
    ];
    let no_tz = trimmed
        .split(['+', 'Z'])
        .next()
        .unwrap_or(trimmed)
        .trim();

    for fmt in formats {
        if let Ok(dt) = NaiveDateTime::parse_from_str(no_tz, fmt) {
            return Some(dt);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exif_dates() {
        assert!(parse_exif_datetime("2025:07:14 18:30:05").is_some());
        assert!(parse_exif_datetime("2025-07-14T18:30:05+02:00").is_some());
        assert!(parse_exif_datetime("0000:00:00 00:00:00").is_none());
    }
}
