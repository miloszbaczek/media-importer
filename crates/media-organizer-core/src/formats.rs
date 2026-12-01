/// Media format classification covering formats supported by ExifTool / exifinfo.org.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Raw,
    Video,
}

/// Returns the `MediaKind` for a given file extension (case-insensitive, without leading dot),
/// or `None` if the extension is not a supported photo/RAW/video format.
///
/// Covers standard raster images, camera RAW formats, and video containers listed on
/// https://exifinfo.org/supported-files (backed by ExifTool).
pub fn classify_extension(ext: &str) -> Option<MediaKind> {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    match lower.as_str() {
        // Standard & modern raster images
        "jpg" | "jpeg" | "jpe" | "jif" | "jfif" | "tif" | "tiff" | "png" | "apng"
        | "webp" | "heic" | "heif" | "hif" | "avif" | "jxl" | "jp2" | "j2k" | "jpx"
        | "jpm" | "gif" | "bmp" | "dib" | "ico" | "cur" | "psd" | "psb" | "exr"
        | "hdr" | "svg" | "tga" | "pcx" | "pbm" | "pgm" | "ppm" | "pnm" | "bpg"
        | "flif" | "insp" | "lrv" | "thm" => Some(MediaKind::Image),

        // Camera RAW formats (all major vendors on exifinfo.org)
        "dng" | "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2"
        | "orf" | "ori" | "raf" | "rw2" | "raw" | "pef" | "ptx" | "srw" | "x3f"
        | "3fr" | "fff" | "iiq" | "eip" | "erf" | "kdc" | "dcr" | "k25" | "mrw"
        | "mdc" | "mos" | "mef" | "rwl" | "rwz" | "gpr" | "cin" | "dpx" => {
            Some(MediaKind::Raw)
        }

        // Video & motion photo containers
        "mp4" | "m4v" | "mov" | "qt" | "avi" | "mkv" | "webm" | "wmv" | "asf"
        | "flv" | "f4v" | "3gp" | "3g2" | "mts" | "m2ts" | "ts" | "mxf" | "mpg"
        | "mpeg" | "m2v" | "vob" | "ogv" | "rm" | "rmvb" | "dv" | "insv" => {
            Some(MediaKind::Video)
        }

        _ => None,
    }
}

/// Returns `true` if the extension can be parsed quickly by our pure-Rust EXIF/ISO-BMFF readers
/// (`kamadak-exif` or `nom-exif`) without spawning ExifTool for read-only inspection.
pub fn supports_fast_rust_read(ext: &str) -> bool {
    matches!(
        ext.trim_start_matches('.').to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "tif" | "tiff" | "png" | "webp" | "heic" | "heif" | "avif"
            | "dng" | "cr2" | "nef" | "arw" | "orf" | "raf" | "rw2" | "mp4" | "mov" | "m4v"
            | "3gp"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_and_raw_formats() {
        assert_eq!(classify_extension("JPG"), Some(MediaKind::Image));
        assert_eq!(classify_extension(".heic"), Some(MediaKind::Image));
        assert_eq!(classify_extension("CR3"), Some(MediaKind::Raw));
        assert_eq!(classify_extension("nef"), Some(MediaKind::Raw));
        assert_eq!(classify_extension("mp4"), Some(MediaKind::Video));
        assert_eq!(classify_extension("json"), None);
    }
}
