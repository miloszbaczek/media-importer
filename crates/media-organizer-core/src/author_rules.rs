use serde::{Deserialize, Serialize};

/// Maps EXIF camera/phone identifiers (`make`, `model`, optional `serial_number`)
/// to an `author_name` when `Artist` / `Creator` metadata is missing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceAuthorRule {
    pub make: String,
    pub model: String,
    pub serial_number: Option<String>,
    pub author_name: String,
}

/// Result of matching a device against `DeviceAuthorRule`s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthorMatch {
    None,
    Resolved(String),
    Ambiguous(Vec<String>),
}

/// Resolves an author match for a device against a slice of `DeviceAuthorRule`s.
///
/// Matching priority:
/// 1. Exact case-insensitive `make` + `model` + `serial_number` (when `serial` is provided).
/// 2. Case-insensitive `make` + `model` for rules without a serial number.
/// 3. Fallback for rules where `make` is empty and `model` equals either `model` or `"{make} {model}"`.
///
/// If multiple distinct authors match at the same priority level, returns `AuthorMatch::Ambiguous`.
pub fn resolve_author_match(
    rules: &[DeviceAuthorRule],
    make: Option<&str>,
    model: Option<&str>,
    serial: Option<&str>,
) -> AuthorMatch {
    let make_n = make.unwrap_or("").trim().to_ascii_lowercase();
    let model_n = model.unwrap_or("").trim().to_ascii_lowercase();
    if make_n.is_empty() && model_n.is_empty() {
        return AuthorMatch::None;
    }

    let collect_unique = |iter: Vec<&DeviceAuthorRule>| -> AuthorMatch {
        let mut names = Vec::new();
        for r in iter {
            let name = r.author_name.trim();
            if !name.is_empty() && !names.iter().any(|n: &String| n.eq_ignore_ascii_case(name)) {
                names.push(name.to_string());
            }
        }
        match names.len() {
            0 => AuthorMatch::None,
            1 => AuthorMatch::Resolved(names.into_iter().next().unwrap()),
            _ => AuthorMatch::Ambiguous(names),
        }
    };

    if let Some(sn) = serial.map(str::trim).filter(|s| !s.is_empty()) {
        let sn_n = sn.to_ascii_lowercase();
        let matches: Vec<&DeviceAuthorRule> = rules
            .iter()
            .filter(|r| {
                r.make.trim().to_ascii_lowercase() == make_n
                    && r.model.trim().to_ascii_lowercase() == model_n
                    && r.serial_number
                        .as_deref()
                        .map(|s| s.trim().to_ascii_lowercase())
                        .as_deref()
                        == Some(sn_n.as_str())
            })
            .collect();
        let res = collect_unique(matches);
        if res != AuthorMatch::None {
            return res;
        }
    }

    let no_serial_matches: Vec<&DeviceAuthorRule> = rules
        .iter()
        .filter(|r| {
            r.make.trim().to_ascii_lowercase() == make_n
                && r.model.trim().to_ascii_lowercase() == model_n
                && r.serial_number
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
        })
        .collect();
    let res = collect_unique(no_serial_matches);
    if res != AuthorMatch::None {
        return res;
    }

    let combined = if make_n.is_empty() {
        model_n.clone()
    } else if model_n.is_empty() {
        make_n.clone()
    } else {
        format!("{make_n} {model_n}")
    };

    let fallback_matches: Vec<&DeviceAuthorRule> = rules
        .iter()
        .filter(|r| {
            let rm = r.make.trim();
            let rmod = r.model.trim().to_ascii_lowercase();
            let no_serial = r
                .serial_number
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none();
            rm.is_empty() && no_serial && (rmod == model_n || rmod == combined)
        })
        .collect();
    collect_unique(fallback_matches)
}

/// Convenience wrapper returning `Some(author)` only when uniquely resolved.
pub fn resolve_author_for_device(
    rules: &[DeviceAuthorRule],
    make: Option<&str>,
    model: Option<&str>,
    serial: Option<&str>,
) -> Option<String> {
    match resolve_author_match(rules, make, model, serial) {
        AuthorMatch::Resolved(name) => Some(name),
        AuthorMatch::None | AuthorMatch::Ambiguous(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_by_serial_then_model_then_combined() {
        let rules = vec![
            DeviceAuthorRule {
                make: "Apple".into(),
                model: "iPhone 15 Pro".into(),
                serial_number: Some("SN111".into()),
                author_name: "Jan".into(),
            },
            DeviceAuthorRule {
                make: "Apple".into(),
                model: "iPhone 15 Pro".into(),
                serial_number: None,
                author_name: "Anna".into(),
            },
            DeviceAuthorRule {
                make: "".into(),
                model: "Xiaomi M2012K11G".into(),
                serial_number: None,
                author_name: "Miłosz".into(),
            },
        ];

        assert_eq!(
            resolve_author_for_device(&rules, Some("Apple"), Some("iPhone 15 Pro"), Some("SN111"))
                .as_deref(),
            Some("Jan")
        );
        assert_eq!(
            resolve_author_for_device(&rules, Some("Apple"), Some("iPhone 15 Pro"), Some("OTHER"))
                .as_deref(),
            Some("Anna")
        );
        assert_eq!(
            resolve_author_for_device(&rules, Some("Xiaomi"), Some("M2012K11G"), None).as_deref(),
            Some("Miłosz")
        );
    }

    #[test]
    fn detects_ambiguous_same_model_without_serial() {
        let rules = vec![
            DeviceAuthorRule {
                make: "Samsung".into(),
                model: "SM-A515F".into(),
                serial_number: None,
                author_name: "Jan".into(),
            },
            DeviceAuthorRule {
                make: "Samsung".into(),
                model: "SM-A515F".into(),
                serial_number: None,
                author_name: "Ewa".into(),
            },
        ];

        assert_eq!(
            resolve_author_match(&rules, Some("Samsung"), Some("SM-A515F"), None),
            AuthorMatch::Ambiguous(vec!["Jan".into(), "Ewa".into()])
        );
        assert_eq!(
            resolve_author_for_device(&rules, Some("Samsung"), Some("SM-A515F"), None),
            None
        );
    }
}
