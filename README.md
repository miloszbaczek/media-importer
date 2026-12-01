# Media Importer

A standalone desktop application written in **Rust** and **Tauri v2** for importing and organizing photos, camera RAW files, and videos from local folders, SD cards, USB drives, Google Takeout archives, and phones/cameras connected via USB (MTP/WPD).

---

## Key Features

- **Broad Metadata Support (`exifinfo.org` formats)**
  - Fast pure-Rust reading via `kamadak-exif` and `nom-exif` for common image and video containers.
  - Bundled **ExifTool** sidecar (`-stay_open` mode) for full RAW/video format coverage and safe UTF-8 metadata writing.
- **Token-Based Folder & Filename Organization**
  - Configure custom folder and filename templates using tokens such as `{YYYY}`, `{YY}`, `{MM}`, `{DD}`, `{HH}`, `{mm}`, `{ss}`, `{YYYY-MM}`, `{YYYY-MM-DD}`, `{Author}`, `{Device}`, `{Make}`, `{Model}`, and `{OrigName}`.
  - Dynamic handling for **Photos**, **RAW**, and **Videos** — use a shared rule, separate root folders and subfolder templates per media type, or filter to specific types.
  - Configurable date fallback hierarchy: EXIF (`DateTimeOriginal` / `CreateDate`) → Google Takeout `.json` (`photoTakenTime`) → file `mtime` or dedicated fallback folder (`_Nieznana_Data`).
- **Authors & Devices Database**
  - Assign multiple cameras, phones, or camcorders (`Make`, `Model`, optional `SerialNumber`) to authors.
  - Automatically detects ambiguous devices when multiple authors share the same model without a serial number, allowing per-import selection.
  - Optionally writes missing `Artist`, `XPAuthor`, `XMP:Creator`, `IPTC:By-line` (UTF-8), and `QuickTime:Author` tags onto **copied destination files only** (never modifying source originals).
- **Dry Run Preview, Folder Tree & Conflict Resolution**
  - Interactive Dry Run with a sortable file table, live destination folder tree (with clipboard export for cataloging software), and real-time progress bar for NAS/network transfers.
  - Content-based deduplication using **BLAKE3** + JPEG SOS pixel-stream hashing (`compute_jpeg_scan_blake3`) so identical photos with updated EXIF tags are still recognized as duplicates.
  - Interactive conflict modal with side-by-side image thumbnails (*Rename*, *Overwrite*, *Skip*, and *Apply to all*).
- **Multi-User NAS Support & Archive Indexer**
  - Configurable SQLite database path (e.g., on a NAS/SMB share) using `PRAGMA busy_timeout = 10000`, `journal_mode = DELETE`, and `synchronous = FULL`.
  - Optional resumable and cancellable existing-archive indexer.
- **5 UI Languages**
  - Polski, English, Deutsch, Español, Italiano (persisted in SQLite).

---

## Workspace Architecture

- [`crates/media-organizer-core`](crates/media-organizer-core) (`MIT OR Apache-2.0`) — Pure-Rust domain library (format classification, token templates, `DeviceAuthorRule` matching with ambiguity detection, BLAKE3 & JPEG scan hashing, and port traits `MetadataReader`, `MetadataAuthorWriter`, `DeviceRuleStore`, `HashDedupeStore`).
- [`crates/importer-core`](crates/importer-core) — Application core implementing SQLite persistence (`rusqlite`), hybrid EXIF/ExifTool metadata, Google Takeout `.zip`/`.json` parsing, Windows Portable Devices (MTP/WPD) scanning, and import execution.
- [`src-tauri`](src-tauri) — Tauri v2 desktop backend and installer bundler.
- [`src`](src) — Lightweight TypeScript + Vite frontend.

---

## Download

Pre-built Windows 10/11 (x64) installers (with bundled ExifTool) are available on the [Releases](https://github.com/miloszbaczek/media-importer/releases) page.

> **Note:** Since the installers are not signed with a paid Code Signing certificate, Windows SmartScreen may display *"Windows protected your PC"*. Click **More info → Run anyway**.

---

## Building from Source

### Prerequisites
- **Rust** toolchain (1.85+ / 1.100+ recommended; `x86_64-pc-windows-msvc` or `x86_64-pc-windows-gnu`)
- **Node.js** 20+ and `npm`
- **ExifTool** (for bundling installers, place `ExifTool.exe` and `exiftool_files/` in `src-tauri/resources/exiftool/`)

### Commands
```powershell
# Install frontend dependencies
npm install

# Run unit tests for both Rust crates
cargo test -p media-organizer-core -p importer-core

# Start in development mode
npm run tauri dev

# Build production installers (.exe and .msi)
npm run tauri build
```

---

## License

- `crates/media-organizer-core` is dual-licensed under **MIT OR Apache-2.0**.
