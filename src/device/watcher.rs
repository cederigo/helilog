//! Background removable-volume watcher for EdgeTX storage detection.
//!
//! Periodically diffs mounted volumes via [`sysinfo::Disks`] (safe Rust,
//! cross-platform) and inspects newly appeared candidate mounts exactly once
//! per mount session so SD cards experience zero repeated I/O while connected.
//!
//! ## Isolation & testing hooks
//!
//! - **`HELILOG_DISABLE_DEVICE_WATCH=1`**: disables the watcher completely.
//! - **`HELILOG_FAKE_EDGETX_DIR=/path/to/mock_sd`**: registers an extra
//!   removable volume pointing to a local directory — ideal for verifying the
//!   UI banner in the headless Rune visual loop without physical hardware.
//! - When **`HELILOG_DATA_DIR`** is set (isolated dev/test runs), real OS
//!   removable volumes are skipped by default so automated tests and visual
//!   captures are deterministic unless **`HELILOG_ENABLE_DEVICE_WATCH=1`** is
//!   also set; `HELILOG_FAKE_EDGETX_DIR` still works in isolated mode.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::Waker;
use sysinfo::Disks;

use crate::config::DATA_DIR_ENV;

use super::edgetx::{inspect_volume, is_candidate_volume};
use super::{DetectedEdgeTxDevice, DeviceEvent, VolumeInfo, VolumeProvider};

/// Env var that disables background USB/volume watching completely.
pub const DISABLE_WATCH_ENV: &str = "HELILOG_DISABLE_DEVICE_WATCH";

/// Env var that forces real OS volume watching even when `HELILOG_DATA_DIR` is set.
pub const ENABLE_WATCH_ENV: &str = "HELILOG_ENABLE_DEVICE_WATCH";

/// Env var pointing to a local directory to treat as a mounted removable EdgeTX SD card.
pub const FAKE_EDGETX_DIR_ENV: &str = "HELILOG_FAKE_EDGETX_DIR";

/// How often the watcher checks for mount/unmount changes.
const POLL_INTERVAL: Duration = Duration::from_millis(1500);

/// Sleep slice inside the poll loop so [`DeviceWatcherHandle::drop`] stops quickly.
const STOP_CHECK_SLICE: Duration = Duration::from_millis(150);

/// RAII handle that stops the background device watcher thread when dropped.
pub struct DeviceWatcherHandle {
    stop: Arc<AtomicBool>,
}

impl Drop for DeviceWatcherHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Cross-platform volume enumerator backed by `sysinfo::Disks`, with optional
/// fake volume injection for headless visual testing.
pub struct SysinfoVolumeProvider {
    disks: Option<Disks>,
    extra_dirs: Vec<PathBuf>,
}

impl SysinfoVolumeProvider {
    pub fn new(watch_os_disks: bool, extra_dirs: Vec<PathBuf>) -> Self {
        let disks = if watch_os_disks {
            match Disks::new() {
                Ok(disks) => Some(disks),
                Err(err) => {
                    eprintln!("HeliLog: cannot initialize removable-disk watcher: {err}");
                    None
                }
            }
        } else {
            None
        };
        Self { disks, extra_dirs }
    }
}

impl VolumeProvider for SysinfoVolumeProvider {
    fn list_volumes(&mut self) -> Vec<VolumeInfo> {
        let mut volumes = Vec::new();
        if let Some(disks) = &mut self.disks {
            // `remove_not_listed_disks = true` drops unmounted volumes cleanly.
            disks.refresh_specifics(true, sysinfo::DiskRefreshKind::nothing());
            for disk in disks.iter() {
                let mount_point = disk.mount_point().to_path_buf();
                let id = mount_point.to_string_lossy().into_owned();
                let label = disk.name().to_string_lossy().into_owned();
                volumes.push(VolumeInfo {
                    id,
                    label,
                    mount_point,
                    is_removable: disk.is_removable(),
                });
            }
        }

        for dir in &self.extra_dirs {
            if dir.is_dir() {
                let id = dir.to_string_lossy().into_owned();
                let label = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "EdgeTX SD".to_owned());
                volumes.push(VolumeInfo {
                    id,
                    label,
                    mount_point: dir.clone(),
                    is_removable: true,
                });
            }
        }

        volumes
    }
}

/// Stateful diff engine shared by the background thread and deterministic unit tests.
///
/// Tracks every candidate volume ID currently mounted along with whether it
/// passed EdgeTX fingerprinting (`Some(device)` vs `None`), so:
/// - Each newly mounted volume is inspected **once**.
/// - Disconnecting a detected EdgeTX volume emits [`DeviceEvent::Disconnected`].
/// - Reconnecting it later re-inspects and emits [`DeviceEvent::Connected`].
#[derive(Default)]
pub struct WatcherDiff {
    seen: HashMap<String, Option<DetectedEdgeTxDevice>>,
}

impl WatcherDiff {
    pub fn step(&mut self, provider: &mut dyn VolumeProvider) -> Vec<DeviceEvent> {
        let volumes = provider.list_volumes();
        let mut current_ids: HashSet<String> = HashSet::new();
        let mut events = Vec::new();

        for volume in volumes {
            if !is_candidate_volume(&volume) {
                continue;
            }
            current_ids.insert(volume.id.clone());
            if self.seen.contains_key(&volume.id) {
                continue;
            }
            let detected = inspect_volume(&volume);
            if let Some(device) = &detected {
                events.push(DeviceEvent::Connected(device.clone()));
            }
            self.seen.insert(volume.id, detected);
        }

        let removed: Vec<String> = self
            .seen
            .keys()
            .filter(|id| !current_ids.contains(*id))
            .cloned()
            .collect();

        for id in removed {
            if let Some(Some(device)) = self.seen.remove(&id) {
                events.push(DeviceEvent::Disconnected {
                    device_id: device.id,
                });
            }
        }

        events
    }
}

/// Start the background device watcher thread, pushing [`DeviceEvent`]s into
/// `event_queue` and waking the Rune UI via `waker`.
///
/// Returns `None` when watching is disabled (e.g. `HELILOG_DISABLE_DEVICE_WATCH=1`,
/// or `HELILOG_DATA_DIR` isolation with neither `HELILOG_ENABLE_DEVICE_WATCH=1` nor
/// `HELILOG_FAKE_EDGETX_DIR`).
pub fn start_watcher(
    event_queue: Arc<Mutex<Vec<DeviceEvent>>>,
    waker: Option<Waker>,
) -> Option<DeviceWatcherHandle> {
    if env_truthy(DISABLE_WATCH_ENV) {
        return None;
    }

    let isolated = std::env::var_os(DATA_DIR_ENV).is_some_and(|v| !v.is_empty());
    let watch_os_disks = !isolated || env_truthy(ENABLE_WATCH_ENV);

    let mut extra_dirs = Vec::new();
    if let Some(fake_dir) = std::env::var_os(FAKE_EDGETX_DIR_ENV)
        && !fake_dir.is_empty()
    {
        extra_dirs.push(PathBuf::from(fake_dir));
    }

    if !watch_os_disks && extra_dirs.is_empty() {
        return None;
    }

    let provider = SysinfoVolumeProvider::new(watch_os_disks, extra_dirs);
    Some(spawn_watcher_with_provider(provider, event_queue, waker))
}

/// Spawn the background thread with a custom [`VolumeProvider`].
pub fn spawn_watcher_with_provider<P: VolumeProvider + 'static>(
    mut provider: P,
    event_queue: Arc<Mutex<Vec<DeviceEvent>>>,
    waker: Option<Waker>,
) -> DeviceWatcherHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();

    std::thread::Builder::new()
        .name("helilog-device-watcher".to_owned())
        .spawn(move || {
            let mut diff = WatcherDiff::default();
            while !stop_thread.load(Ordering::Relaxed) {
                let events = diff.step(&mut provider);
                if !events.is_empty() {
                    if let Ok(mut queue) = event_queue.lock() {
                        queue.extend(events);
                    }
                    if let Some(waker) = &waker {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker()));
                    }
                }
                sleep_interruptible(&stop_thread, POLL_INTERVAL);
            }
        })
        .expect("spawn device watcher thread");

    DeviceWatcherHandle { stop }
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    let mut elapsed = Duration::ZERO;
    while elapsed < total && !stop.load(Ordering::Relaxed) {
        let step = STOP_CHECK_SLICE.min(total - elapsed);
        std::thread::sleep(step);
        elapsed += step;
    }
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicU32;

    static TEST_SEQ: AtomicU32 = AtomicU32::new(0);

    struct MockProvider {
        volumes: Vec<VolumeInfo>,
    }

    impl VolumeProvider for MockProvider {
        fn list_volumes(&mut self) -> Vec<VolumeInfo> {
            self.volumes.clone()
        }
    }

    fn make_fake_edgetx_dir(name: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "helilog-watcher-test-{name}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("LOGS")).unwrap();
        fs::write(dir.join("edgetx.sdcard.version"), "2.10V0063\n").unwrap();
        fs::write(
            dir.join("LOGS/Logo700-2026-08-29-152349.csv"),
            "Date,Time\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn watcher_diff_emits_connect_once_then_disconnect_and_reconnect() {
        let dir = make_fake_edgetx_dir("lifecycle");
        let vol = VolumeInfo {
            id: dir.to_string_lossy().into_owned(),
            label: "TX16S".to_owned(),
            mount_point: dir.clone(),
            is_removable: true,
        };

        let mut diff = WatcherDiff::default();
        let mut provider = MockProvider { volumes: vec![] };

        // Initially nothing connected.
        assert!(diff.step(&mut provider).is_empty());

        // Plug in EdgeTX SD card → emits Connected once.
        provider.volumes = vec![vol.clone()];
        let events = diff.step(&mut provider);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], DeviceEvent::Connected(dev) if dev.label == "TX16S"));

        // Still plugged in → no duplicate event.
        assert!(diff.step(&mut provider).is_empty());

        // Unplug → emits Disconnected.
        provider.volumes.clear();
        let events = diff.step(&mut provider);
        assert_eq!(
            events,
            vec![DeviceEvent::Disconnected {
                device_id: vol.id.clone()
            }]
        );

        // Plug back in → emits Connected again.
        provider.volumes = vec![vol];
        let events = diff.step(&mut provider);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], DeviceEvent::Connected(_)));

        let _ = fs::remove_dir_all(dir);
    }
}
