//! EdgeTX / OpenTX SD card fingerprinting and log discovery.
//!
//! FAT32 volumes vary in case sensitivity across OSes and mount flags
//! (`LOGS` vs `logs`, `RADIO` vs `radio`), so every root-level lookup matches
//! ASCII case-insensitively.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::import::edgetx::parse_model_name;

use super::{DetectedEdgeTxDevice, VolumeInfo};

/// Maximum recursion depth inside `LOGS/` so a malformed symlink or deep tree
/// can never stall the watcher thread.
const MAX_LOGS_DEPTH: usize = 3;

/// Whether `volume` is eligible to be inspected as a removable storage device.
///
/// Accepts volumes flagged `is_removable` by the OS, plus common desktop
/// removable-media mount prefixes (`/media/`, `/run/media/`, `/Volumes/`) to
/// cover USB-C SD card readers that report `is_removable == false` via sysfs.
/// System roots (`/`, `/boot`, `/home`, `C:\`, etc.) are always excluded.
pub fn is_candidate_volume(volume: &VolumeInfo) -> bool {
    let mount = &volume.mount_point;
    if is_system_mount(mount) {
        return false;
    }
    if volume.is_removable {
        return true;
    }
    let mount_str = mount.to_string_lossy();
    mount_str.starts_with("/media/")
        || mount_str.starts_with("/run/media/")
        || mount_str.starts_with("/Volumes/")
}

fn is_system_mount(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s == "/"
        || s == "/boot"
        || s.starts_with("/boot/")
        || s == "/home"
        || s == "/usr"
        || s == "/var"
        || s == "/etc"
        || s == "/proc"
        || s == "/sys"
        || s == "/dev"
        || s == "/run"
        || s == "/snap"
        || s.starts_with("/snap/")
        || s == "/System"
        || s.starts_with("/System/")
    {
        return true;
    }
    // Windows system drive (`C:\` or `C:/`) — never removable EdgeTX storage.
    let bytes = s.as_bytes();
    if bytes.len() <= 3
        && bytes.len() >= 2
        && bytes[0].eq_ignore_ascii_case(&b'C')
        && bytes[1] == b':'
    {
        return true;
    }
    false
}

/// Inspect a mounted volume root and return a [`DetectedEdgeTxDevice`] if it
/// looks like an EdgeTX / OpenTX SD card containing at least one valid log file.
///
/// Detection requires:
/// 1. An unambiguous EdgeTX/OpenTX root signature:
///    - `edgetx.sdcard.version` or `opentx.sdcard.version` file at root, **or**
///    - both `RADIO/` (containing `radio.yml` or `radio.bin`) and `MODELS/` directories.
/// 2. A `LOGS/` directory at root containing at least one `.csv` matching
///    [`parse_model_name`] (`<MODEL>-YYYY-MM-DD-HHMMSS.csv`).
pub fn inspect_volume(volume: &VolumeInfo) -> Option<DetectedEdgeTxDevice> {
    let root = &volume.mount_point;
    if !root.is_dir() {
        return None;
    }

    let entries = read_root_entries(root)?;

    let version_file = find_file_ci(&entries, "edgetx.sdcard.version")
        .or_else(|| find_file_ci(&entries, "opentx.sdcard.version"));

    let has_radio_and_models = match (
        find_dir_ci(&entries, "RADIO"),
        find_dir_ci(&entries, "MODELS"),
    ) {
        (Some(radio_dir), Some(_models_dir)) => has_radio_config(&radio_dir),
        _ => false,
    };

    if version_file.is_none() && !has_radio_and_models {
        return None;
    }

    let logs_dir = find_dir_ci(&entries, "LOGS")?;
    let log_files = collect_edgetx_logs(&logs_dir);
    if log_files.is_empty() {
        return None;
    }

    let sdcard_version = version_file.and_then(|path| read_version_line(&path));
    let label = resolve_display_label(&volume.label, root);

    Some(DetectedEdgeTxDevice {
        id: volume.id.clone(),
        label,
        mount_point: root.clone(),
        logs_dir,
        sdcard_version,
        log_files,
    })
}

fn read_root_entries(root: &Path) -> Option<Vec<(String, PathBuf, bool)>> {
    let dir = fs::read_dir(root).ok()?;
    let mut out = Vec::new();
    for entry in dir.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        out.push((name, path, is_dir));
    }
    Some(out)
}

fn find_file_ci(entries: &[(String, PathBuf, bool)], target: &str) -> Option<PathBuf> {
    entries
        .iter()
        .find(|(name, _, is_dir)| !*is_dir && name.eq_ignore_ascii_case(target))
        .map(|(_, path, _)| path.clone())
}

fn find_dir_ci(entries: &[(String, PathBuf, bool)], target: &str) -> Option<PathBuf> {
    entries
        .iter()
        .find(|(name, _, is_dir)| *is_dir && name.eq_ignore_ascii_case(target))
        .map(|(_, path, _)| path.clone())
}

fn has_radio_config(radio_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(radio_dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.eq_ignore_ascii_case("radio.yml") || name.eq_ignore_ascii_case("radio.bin")
    })
}

fn read_version_line(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let first = raw.lines().next()?.trim();
    if first.is_empty() || first.len() > 64 {
        None
    } else {
        Some(first.to_owned())
    }
}

/// Collect valid EdgeTX CSV log files under `logs_dir`, deduped by filename
/// and sorted deterministically by filename.
fn collect_edgetx_logs(logs_dir: &Path) -> Vec<PathBuf> {
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut files: Vec<PathBuf> = Vec::new();
    walk_logs(logs_dir, 0, &mut seen_names, &mut files);
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    files
}

fn walk_logs(
    dir: &Path,
    depth: usize,
    seen_names: &mut HashSet<String>,
    out: &mut Vec<PathBuf>,
) {
    if depth > MAX_LOGS_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            walk_logs(&path, depth + 1, seen_names, out);
        } else if ft.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if parse_model_name(&name).is_some() && seen_names.insert(name) {
                out.push(path);
            }
        }
    }
}

fn resolve_display_label(os_label: &str, mount_point: &Path) -> String {
    let trimmed = os_label.trim();
    if !trimmed.is_empty() && !is_generic_label(trimmed) {
        return trimmed.to_owned();
    }
    if let Some(folder) = mount_point.file_name().and_then(|n| n.to_str()) {
        let folder = folder.trim();
        if !folder.is_empty() && !is_generic_label(folder) {
            return folder.to_owned();
        }
    }
    "EdgeTX SD".to_owned()
}

fn is_generic_label(label: &str) -> bool {
    label.eq_ignore_ascii_case("NO NAME")
        || label.eq_ignore_ascii_case("UNTITLED")
        || label.eq_ignore_ascii_case("REMOVABLE DISK")
        || label.eq_ignore_ascii_case("USB DRIVE")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TempVol {
        dir: PathBuf,
    }

    impl TempVol {
        fn new(name: &str) -> Self {
            let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "helilog-edgetx-vol-{name}-{}-{serial}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp vol");
            Self { dir }
        }

        fn info(&self, label: &str) -> VolumeInfo {
            VolumeInfo {
                id: self.dir.to_string_lossy().into_owned(),
                label: label.to_owned(),
                mount_point: self.dir.clone(),
                is_removable: true,
            }
        }
    }

    impl Drop for TempVol {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn detects_standard_edgetx_sd_card_with_version_file() {
        let vol = TempVol::new("std");
        fs::write(vol.dir.join("edgetx.sdcard.version"), "2.10V0063\n").unwrap();
        fs::create_dir_all(vol.dir.join("LOGS")).unwrap();
        fs::write(
            vol.dir.join("LOGS/Logo700-2026-08-29-152349.csv"),
            "Date,Time\n",
        )
        .unwrap();
        fs::write(vol.dir.join("LOGS/notes.csv"), "not a flight\n").unwrap();
        fs::write(vol.dir.join("LOGS/readme.txt"), "ignore\n").unwrap();

        let detected = inspect_volume(&vol.info("TX16S")).expect("should detect EdgeTX card");
        assert_eq!(detected.label, "TX16S");
        assert_eq!(detected.sdcard_version.as_deref(), Some("2.10V0063"));
        assert_eq!(detected.log_files.len(), 1);
        assert_eq!(
            detected.log_files[0].file_name().unwrap(),
            "Logo700-2026-08-29-152349.csv"
        );
    }

    #[test]
    fn detects_lowercase_fat32_via_radio_and_models_without_version_file() {
        let vol = TempVol::new("lowercase");
        fs::create_dir_all(vol.dir.join("radio")).unwrap();
        fs::write(vol.dir.join("radio/radio.yml"), "semver: 2.10.0\n").unwrap();
        fs::create_dir_all(vol.dir.join("models")).unwrap();
        fs::create_dir_all(vol.dir.join("logs")).unwrap();
        fs::write(
            vol.dir.join("logs/Oxy5-2026-08-15-142457.CSV"),
            "Date,Time\n",
        )
        .unwrap();

        let detected = inspect_volume(&vol.info("NO NAME")).expect("should detect lowercase SD");
        // Generic FAT32 label falls back to mount folder name.
        assert_ne!(detected.label, "NO NAME");
        assert_eq!(detected.sdcard_version, None);
        assert_eq!(detected.log_files.len(), 1);
    }

    #[test]
    fn ignores_random_usb_drive_with_logs_folder() {
        let vol = TempVol::new("random-usb");
        fs::create_dir_all(vol.dir.join("LOGS")).unwrap();
        fs::write(
            vol.dir.join("LOGS/Logo700-2026-08-29-152349.csv"),
            "Date,Time\n",
        )
        .unwrap();

        assert!(inspect_volume(&vol.info("USBSTICK")).is_none());
    }

    #[test]
    fn ignores_bootloader_drive_and_empty_logs_folder() {
        let boot = TempVol::new("bootloader");
        fs::write(boot.dir.join("FIRMWARE.BIN"), b"bin").unwrap();
        fs::write(boot.dir.join("EEPROM.BIN"), b"bin").unwrap();
        assert!(inspect_volume(&boot.info("TARANIS")).is_none());

        let empty = TempVol::new("empty-logs");
        fs::write(empty.dir.join("edgetx.sdcard.version"), "2.10").unwrap();
        fs::create_dir_all(empty.dir.join("LOGS")).unwrap();
        assert!(inspect_volume(&empty.info("EDGETX")).is_none());
    }

    #[test]
    fn candidate_volume_excludes_system_mounts_and_accepts_media_mounts() {
        let root = VolumeInfo {
            id: "/".into(),
            label: "".into(),
            mount_point: PathBuf::from("/"),
            is_removable: false,
        };
        assert!(!is_candidate_volume(&root));

        let c_drive = VolumeInfo {
            id: "C:\\".into(),
            label: "Windows".into(),
            mount_point: PathBuf::from("C:\\"),
            is_removable: true,
        };
        assert!(!is_candidate_volume(&c_drive));

        let media = VolumeInfo {
            id: "/run/media/pilot/EDGETX".into(),
            label: "EDGETX".into(),
            mount_point: PathBuf::from("/run/media/pilot/EDGETX"),
            is_removable: false,
        };
        assert!(is_candidate_volume(&media));
    }
}
