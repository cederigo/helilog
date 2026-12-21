//! Removable storage & EdgeTX radio detection.
//!
//! Monitors mounted removable volumes in a background thread and fingerprints
//! EdgeTX / OpenTX SD cards (`edgetx.sdcard.version` or `RADIO/` + `MODELS/`,
//! plus `LOGS/*.csv` matching [`crate::import::edgetx::parse_model_name`]).
//!
//! Keeping detection at the mounted-volume layer covers both direct USB-C
//! radio Mass Storage connections and microSD cards inserted into a card
//! reader, stays 100% safe Rust (`#![forbid(unsafe_code)]`), and yields the
//! exact filesystem paths needed to import logs.

pub mod edgetx;
pub mod watcher;

use std::path::PathBuf;

/// Metadata for one currently mounted filesystem volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    /// Stable identifier for this mount session (mount point path string).
    pub id: String,
    /// OS volume label when available (may be empty or generic like `"NO NAME"`).
    pub label: String,
    /// Root mount path where the volume is accessible on disk.
    pub mount_point: PathBuf,
    /// Whether the OS marks this volume as removable media.
    pub is_removable: bool,
}

/// An EdgeTX / OpenTX storage volume that contains importable telemetry logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedEdgeTxDevice {
    /// Matches [`VolumeInfo::id`]; used for dismissal tracking and Rune keys.
    pub id: String,
    /// Human-readable display label (e.g. `"TX16S"`, `"EDGETX"`, or `"EdgeTX SD"`).
    pub label: String,
    /// Root directory of the mounted SD card.
    pub mount_point: PathBuf,
    /// Resolved `LOGS/` directory on the SD card (preserving actual on-disk casing).
    pub logs_dir: PathBuf,
    /// Optional version string read from `edgetx.sdcard.version` / `opentx.sdcard.version`.
    pub sdcard_version: Option<String>,
    /// Valid EdgeTX `.csv` log files found under `logs_dir`, sorted by filename.
    pub log_files: Vec<PathBuf>,
}

/// Events pushed by the background device watcher onto [`crate::state::State`]'s
/// `device_event_queue`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    /// A newly mounted volume passed EdgeTX fingerprinting and has logs to import.
    Connected(DetectedEdgeTxDevice),
    /// A previously reported EdgeTX volume was unmounted / disconnected.
    Disconnected { device_id: String },
}

/// Abstraction over OS volume enumeration so the watcher can be tested
/// deterministically with temporary directories and without real hardware.
pub trait VolumeProvider: Send {
    fn list_volumes(&mut self) -> Vec<VolumeInfo>;
}
