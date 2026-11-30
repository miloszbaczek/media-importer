use chrono::{DateTime, Local, NaiveDateTime};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
struct TakeoutJson {
    #[serde(rename = "photoTakenTime")]
    photo_taken_time: Option<TakeoutTime>,
    #[serde(rename = "creationTime")]
    creation_time: Option<TakeoutTime>,
}

#[derive(Debug, Deserialize)]
struct TakeoutTime {
    timestamp: Option<String>,
}

/// Finds a matching Google Takeout JSON sidecar for a given media file path
/// (handles both `<file>.json` and `<file>.supplemental-metadata.json`) and extracts its timestamp.
pub fn read_takeout_timestamp(media_path: &Path) -> Option<NaiveDateTime> {
    let candidates = takeout_sidecar_candidates(media_path);
    for cand in candidates {
        if cand.is_file() {
            if let Ok(content) = std::fs::read_to_string(&cand) {
                if let Some(ts) = parse_takeout_json(&content) {
                    return Some(ts);
                }
            }
        }
    }
    None
}

fn takeout_sidecar_candidates(media_path: &Path) -> Vec<PathBuf> {
    let file_name = match media_path.file_name().and_then(|n| n.to_str()) {
        Some(n) => n,
        None => return Vec::new(),
    };
    let parent = media_path.parent().unwrap_or_else(|| Path::new("."));
    vec![
        parent.join(format!("{file_name}.json")),
        parent.join(format!("{file_name}.supplemental-metadata.json")),
        parent.join(format!("{file_name}.supplemental-metadat.json")),
    ]
}

pub fn parse_takeout_json(json_str: &str) -> Option<NaiveDateTime> {
    let parsed: TakeoutJson = serde_json::from_str(json_str).ok()?;
    let ts_str = parsed
        .photo_taken_time
        .and_then(|t| t.timestamp)
        .or_else(|| parsed.creation_time.and_then(|t| t.timestamp))?;
    let secs: i64 = ts_str.trim().parse().ok()?;
    let dt = DateTime::from_timestamp(secs, 0)?;
    Some(dt.with_timezone(&Local).naive_local())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_takeout_photo_taken_time() {
        let raw = r#"{
            "title": "IMG_2024.jpg",
            "photoTakenTime": { "timestamp": "1720974605", "formatted": "14 Jul 2024" }
        }"#;
        assert!(parse_takeout_json(raw).is_some());
    }
}
