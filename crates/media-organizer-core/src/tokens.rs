use chrono::{DateTime, Datelike, Local, NaiveDateTime, Timelike};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Context values used to resolve user-defined folder and filename token templates.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenContext {
    pub timestamp: Option<NaiveDateTime>,
    pub author: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub orig_name: String,
    pub ext: String,
    pub unknown_date_folder: String,
}

impl TokenContext {
    pub fn device_display(&self) -> String {
        match (&self.make, &self.model) {
            (Some(make), Some(model)) => {
                let make_t = make.trim();
                let model_t = model.trim();
                if model_t.to_ascii_lowercase().starts_with(&make_t.to_ascii_lowercase()) {
                    model_t.to_string()
                } else {
                    format!("{make_t} {model_t}")
                }
            }
            (None, Some(model)) => model.trim().to_string(),
            (Some(make), None) => make.trim().to_string(),
            (None, None) => "Nieznane_Urzadzenie".to_string(),
        }
    }
}

fn token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{([A-Za-z0-9_-]+)\}").expect("valid token regex"))
}

/// Sanitizes a single path segment so it is safe on Windows and POSIX filesystems.
pub fn sanitize_segment(input: &str) -> String {
    let invalid = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let mut cleaned: String = input
        .chars()
        .map(|c| if invalid.contains(&c) || c.is_control() { '_' } else { c })
        .collect();
    cleaned = cleaned.trim().trim_end_matches('.').to_string();
    if cleaned.is_empty() {
        "_".to_string()
    } else {
        cleaned
    }
}

/// Resolves a folder template such as `{YYYY}/{MM}/{DD}` or `{YYYY-MM}/{Author}` into a relative `PathBuf`.
/// If `timestamp` is `None` and the template uses date tokens, returns `<unknown_date_folder>`.
pub fn resolve_folder_template(template: &str, ctx: &TokenContext) -> PathBuf {
    let uses_date = ["YYYY", "YY", "MM", "DD", "HH", "mm", "ss", "YYYY-MM", "YYYY-MM-DD"]
        .iter()
        .any(|t| template.contains(&format!("{{{t}}}")));

    if uses_date && ctx.timestamp.is_none() {
        let fallback = if ctx.unknown_date_folder.trim().is_empty() {
            "_Nieznana_Data"
        } else {
            ctx.unknown_date_folder.trim()
        };
        return PathBuf::from(sanitize_segment(fallback));
    }

    let normalized = template.replace('\\', "/");
    let mut out = PathBuf::new();
    for raw_seg in normalized.split('/') {
        let seg = raw_seg.trim();
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        let expanded = expand_tokens(seg, ctx);
        out.push(sanitize_segment(&expanded));
    }
    out
}

/// Resolves an optional filename template (without extension; extension is preserved from `ctx.ext`).
/// If `template` is `None` or empty, returns `ctx.orig_name` + `.` + `ctx.ext`.
pub fn resolve_filename_template(template: Option<&str>, ctx: &TokenContext) -> String {
    let stem = match template.map(str::trim).filter(|s| !s.is_empty()) {
        Some(tpl) => sanitize_segment(&expand_tokens(tpl, ctx)),
        None => sanitize_segment(&ctx.orig_name),
    };
    if ctx.ext.is_empty() {
        stem
    } else {
        format!("{stem}.{}", ctx.ext.trim_start_matches('.'))
    }
}

/// Computes a non-colliding path in `dir` by appending `_1`, `_2`, ... if a different file already exists.
pub fn unique_target_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let path_obj = Path::new(filename);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = path_obj.extension().and_then(|s| s.to_str());

    let mut idx = 1usize;
    loop {
        let next_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem}_{idx}.{e}"),
            _ => format!("{stem}_{idx}"),
        };
        let next_path = dir.join(next_name);
        if !next_path.exists() {
            return next_path;
        }
        idx += 1;
    }
}

fn expand_tokens(segment: &str, ctx: &TokenContext) -> String {
    let dt = ctx
        .timestamp
        .unwrap_or_else(|| DateTime::<Local>::from(std::time::SystemTime::now()).naive_local());

    token_regex()
        .replace_all(segment, |caps: &regex::Captures| {
            let key = &caps[1];
            match key {
                "YYYY" => format!("{:04}", dt.year()),
                "YY" => format!("{:02}", dt.year().rem_euclid(100)),
                "MM" => format!("{:02}", dt.month()),
                "DD" => format!("{:02}", dt.day()),
                "HH" => format!("{:02}", dt.hour()),
                "mm" => format!("{:02}", dt.minute()),
                "ss" => format!("{:02}", dt.second()),
                "YYYY-MM" => format!("{:04}-{:02}", dt.year(), dt.month()),
                "YYYY-MM-DD" => format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day()),
                "Author" => ctx
                    .author
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Nieznany_Autor")
                    .to_string(),
                "Device" => ctx.device_display(),
                "Make" => ctx
                    .make
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Nieznany_Producent")
                    .to_string(),
                "Model" => ctx
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Nieznany_Model")
                    .to_string(),
                "OrigName" => ctx.orig_name.clone(),
                "Ext" => ctx.ext.clone(),
                _ => format!("{{{key}}}"),
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn resolves_nested_and_flat_templates() {
        let dt = NaiveDate::from_ymd_opt(2025, 7, 14)
            .unwrap()
            .and_hms_opt(18, 30, 5)
            .unwrap();
        let ctx = TokenContext {
            timestamp: Some(dt),
            author: Some("Jan Kowalski".into()),
            make: Some("Sony".into()),
            model: Some("ILCE-7M4".into()),
            orig_name: "DSC00123".into(),
            ext: "ARW".into(),
            unknown_date_folder: "_Nieznana_Data".into(),
        };

        assert_eq!(
            resolve_folder_template("{YYYY}/{MM}/{DD}", &ctx),
            PathBuf::from("2025").join("07").join("14")
        );
        assert_eq!(
            resolve_folder_template("{YYYY-MM}/{Author}", &ctx),
            PathBuf::from("2025-07").join("Jan Kowalski")
        );
        assert_eq!(
            resolve_filename_template(Some("{YYYY}{MM}{DD}_{HH}{mm}{ss}_{OrigName}"), &ctx),
            "20250714_183005_DSC00123.ARW"
        );
    }

    #[test]
    fn uses_unknown_folder_when_date_missing() {
        let ctx = TokenContext {
            timestamp: None,
            author: None,
            make: None,
            model: None,
            orig_name: "IMG_1".into(),
            ext: "jpg".into(),
            unknown_date_folder: "_Bez_Daty".into(),
        };
        assert_eq!(
            resolve_folder_template("{YYYY}/{MM}", &ctx),
            PathBuf::from("_Bez_Daty")
        );
    }
}
