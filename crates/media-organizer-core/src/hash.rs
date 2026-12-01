use anyhow::Result;
use std::path::Path;

/// Computes the full-file BLAKE3 hex digest.
pub fn compute_blake3(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// For JPEG files, hashes only the compressed image bitstream from the Start-Of-Scan (`0xFF 0xDA`)
/// marker to EOF, ignoring EXIF/XMP/IPTC metadata headers added or modified after import.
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
