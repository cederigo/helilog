//! Top-of-app notification model, store, and banner projection.
//!
//! HeliLog separates notification **sources** from their **presentation**:
//!
//! - **Live / derived banners** are projected directly from domain state on
//!   every render (active running imports, mounted undismissed EdgeTX storage
//!   devices), so they can never drift out of sync when a job cancels or a
//!   radio is unplugged.
//! - **Discrete notifications** live in [`NotificationStore`] (e.g. an import
//!   completing or failing while the user is on another screen) and stay
//!   visible until dismissed or superseded.
//!
//! Both sources project into a prioritized `Vec<NotificationBanner>` consumed
//! by [`crate::ui::notifications::notification_rail`]. All interactions flow
//! back through the data-driven [`NotificationAction`] enum (no closures stored
//! in `State`).

use std::collections::BTreeMap;

use crate::device::DetectedEdgeTxDevice;
use crate::import::service;

/// Maximum number of stacked banners rendered simultaneously beneath the top nav.
pub const MAX_VISIBLE_BANNERS: usize = 3;

/// Visual tone of a top-of-app notification banner.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BannerTone {
    /// Active background work (running import).
    Progress,
    /// Actionable hardware/workflow prompt (EdgeTX storage connected).
    Action,
    /// Positive completion summary.
    Success,
    /// Non-fatal warning.
    Warning,
    /// Error / failed operation.
    Error,
}

/// Visual emphasis of a banner action button.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BannerActionStyle {
    Primary,
    Secondary,
    Danger,
}

/// Data-driven actions dispatched from banner controls back into `State`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationAction {
    OpenImports,
    StopImport(i64),
    ImportFromDevice { device_id: String },
    ReviewDeviceFiles { device_id: String },
    DismissDevice { device_id: String },
    DismissNotification(u64),
}

/// One clickable action inside a [`NotificationBanner`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BannerAction {
    pub label: String,
    pub style: BannerActionStyle,
    pub action: NotificationAction,
    pub disabled: bool,
}

impl BannerAction {
    pub fn new(
        label: impl Into<String>,
        style: BannerActionStyle,
        action: NotificationAction,
    ) -> Self {
        Self {
            label: label.into(),
            style,
            action,
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Pure view model rendered by [`crate::ui::notifications::notification_rail`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationBanner {
    /// Stable Rune `.key(...)` so adding/removing banners preserves sibling identity.
    pub key: String,
    pub tone: BannerTone,
    pub badge: &'static str,
    pub title: String,
    pub detail: Option<String>,
    /// Optional `(processed, total)` progress pair (`total > 0`).
    pub progress: Option<(i64, i64)>,
    pub actions: Vec<BannerAction>,
    pub dismiss_action: Option<NotificationAction>,
}

/// Live summary of an import pipeline currently in flight.
///
/// Tracked independently of `State::import_history` so the top banner works
/// immediately from any screen — even before the user ever opens the Import
/// screen (e.g. when starting an import straight from a USB prompt on Dashboard).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveImport {
    pub import_id: i64,
    pub format: String,
    pub message: Option<String>,
    pub processed: Option<i64>,
    pub total: Option<i64>,
}

impl ActiveImport {
    pub fn new(import_id: i64, format: impl Into<String>) -> Self {
        Self {
            import_id,
            format: format.into(),
            message: Some("Starting…".to_owned()),
            processed: Some(0),
            total: None,
        }
    }

    pub fn format_label(&self) -> &'static str {
        format_display_label(&self.format)
    }
}

/// Human-friendly source name for an import format key.
pub fn format_display_label(format: &str) -> &'static str {
    match format {
        service::FORMAT_EDGETX => "EdgeTX",
        f if service::is_vbar_format(f) => "VBar Cloud",
        _ => "Import",
    }
}

/// A discrete, stateful notification stored in [`NotificationStore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscreteNotification {
    pub id: u64,
    pub dedup_key: Option<String>,
    pub tone: BannerTone,
    pub badge: &'static str,
    pub title: String,
    pub detail: Option<String>,
    pub actions: Vec<BannerAction>,
}

/// Queue of discrete notifications (completions, failures, general alerts).
#[derive(Default, Debug)]
pub struct NotificationStore {
    next_id: u64,
    items: Vec<DiscreteNotification>,
}

impl NotificationStore {
    pub fn push(
        &mut self,
        dedup_key: Option<String>,
        tone: BannerTone,
        badge: &'static str,
        title: impl Into<String>,
        detail: Option<String>,
        actions: Vec<BannerAction>,
    ) -> u64 {
        if let Some(key) = dedup_key.as_deref() {
            self.items
                .retain(|existing| existing.dedup_key.as_deref() != Some(key));
        }
        self.next_id += 1;
        let id = self.next_id;
        // Newest first so the latest alert surfaces at the top of its priority tier.
        self.items.insert(
            0,
            DiscreteNotification {
                id,
                dedup_key,
                tone,
                badge,
                title: title.into(),
                detail,
                actions,
            },
        );
        id
    }

    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    /// Remove every discrete notification whose `dedup_key` starts with `prefix`
    /// (e.g. clearing import completion alerts once the user opens the Import screen).
    pub fn clear_by_prefix(&mut self, prefix: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|item| {
            !item
                .dedup_key
                .as_deref()
                .is_some_and(|key| key.starts_with(prefix))
        });
        self.items.len() != before
    }

    pub fn items(&self) -> &[DiscreteNotification] {
        &self.items
    }
}

/// Inputs for [`project_banners`], decoupled from `State` for straightforward unit testing.
pub struct ProjectionInput<'a> {
    pub active_imports: &'a BTreeMap<i64, ActiveImport>,
    pub edgetx_copying: bool,
    pub detected_devices: &'a [&'a DetectedEdgeTxDevice],
    pub store: &'a NotificationStore,
    /// True when the user is currently viewing the Import history table, which
    /// already renders live progress rows.
    pub on_import_chooser: bool,
    /// True when a fast import form action (phase-1 copy/start) is busy.
    pub import_start_busy: bool,
}

/// Project all live and discrete notification sources into a prioritized,
/// bounded list of banners ready to render beneath the top nav.
///
/// Priority order:
/// 1. Discrete `Error` notifications
/// 2. Mounted & undismissed EdgeTX storage prompts (`Action`)
/// 3. Active running imports (`Progress`, hidden on the Import chooser)
/// 4. Remaining discrete notifications (`Warning`, `Success`, `Action`, `Progress`)
pub fn project_banners(input: ProjectionInput<'_>) -> Vec<NotificationBanner> {
    let mut banners = Vec::new();

    // 1. Discrete errors first.
    for item in input
        .store
        .items()
        .iter()
        .filter(|item| item.tone == BannerTone::Error)
    {
        banners.push(discrete_to_banner(item));
    }

    // 2. Actionable EdgeTX USB device prompts.
    for device in input.detected_devices {
        banners.push(device_to_banner(device, input.import_start_busy));
    }

    // 3. Running imports (suppressed on Import chooser where the history table is the progress UI).
    if !input.on_import_chooser {
        if let Some(banner) = running_imports_banner(input.active_imports, input.edgetx_copying) {
            banners.push(banner);
        }
    }

    // 4. Other discrete notifications (completions, warnings, info).
    for item in input
        .store
        .items()
        .iter()
        .filter(|item| item.tone != BannerTone::Error)
    {
        banners.push(discrete_to_banner(item));
    }

    banners.truncate(MAX_VISIBLE_BANNERS);
    banners
}

fn discrete_to_banner(item: &DiscreteNotification) -> NotificationBanner {
    NotificationBanner {
        key: format!("banner-notif-{}", item.id),
        tone: item.tone,
        badge: item.badge,
        title: item.title.clone(),
        detail: item.detail.clone(),
        progress: None,
        actions: item.actions.clone(),
        dismiss_action: Some(NotificationAction::DismissNotification(item.id)),
    }
}

fn device_to_banner(device: &DetectedEdgeTxDevice, import_start_busy: bool) -> NotificationBanner {
    let count = device.log_files.len();
    let logs_folder = device
        .logs_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "LOGS".to_owned());

    let title = if device.label.eq_ignore_ascii_case("EdgeTX SD") {
        "EdgeTX storage connected".to_owned()
    } else {
        format!("EdgeTX storage connected ({})", device.label)
    };
    let detail = format!(
        "{count} log file{} found in /{logs_folder} — import flights now?",
        if count == 1 { "" } else { "s" }
    );

    NotificationBanner {
        key: format!("banner-device-{}", device.id),
        tone: BannerTone::Action,
        badge: "EDGETX",
        title,
        detail: Some(detail),
        progress: None,
        actions: vec![
            BannerAction::new(
                if import_start_busy { "Importing…" } else { "Import" },
                BannerActionStyle::Primary,
                NotificationAction::ImportFromDevice {
                    device_id: device.id.clone(),
                },
            )
            .disabled(import_start_busy),
            BannerAction::new(
                "Review files",
                BannerActionStyle::Secondary,
                NotificationAction::ReviewDeviceFiles {
                    device_id: device.id.clone(),
                },
            ),
        ],
        dismiss_action: Some(NotificationAction::DismissDevice {
            device_id: device.id.clone(),
        }),
    }
}

fn running_imports_banner(
    active_imports: &BTreeMap<i64, ActiveImport>,
    edgetx_copying: bool,
) -> Option<NotificationBanner> {
    if active_imports.is_empty() {
        if edgetx_copying {
            return Some(NotificationBanner {
                key: "banner-import-copying".to_owned(),
                tone: BannerTone::Progress,
                badge: "IMPORTING",
                title: "EdgeTX import starting".to_owned(),
                detail: Some("Copying log files…".to_owned()),
                progress: None,
                actions: vec![BannerAction::new(
                    "View",
                    BannerActionStyle::Secondary,
                    NotificationAction::OpenImports,
                )],
                dismiss_action: None,
            });
        }
        return None;
    }

    if active_imports.len() == 1 {
        let imp = active_imports.values().next()?;
        let progress = match (imp.processed, imp.total) {
            (processed, Some(total)) if total > 0 => Some((processed.unwrap_or(0), total)),
            _ => None,
        };
        let detail = imp
            .message
            .clone()
            .or_else(|| Some("Working…".to_owned()));
        return Some(NotificationBanner {
            key: format!("banner-import-{}", imp.import_id),
            tone: BannerTone::Progress,
            badge: "IMPORTING",
            title: format!("{} import in progress", imp.format_label()),
            detail,
            progress,
            actions: vec![
                BannerAction::new(
                    "View",
                    BannerActionStyle::Secondary,
                    NotificationAction::OpenImports,
                ),
                BannerAction::new(
                    "Stop",
                    BannerActionStyle::Danger,
                    NotificationAction::StopImport(imp.import_id),
                ),
            ],
            dismiss_action: None,
        });
    }

    // Multiple concurrent imports: aggregate into one compact bar so the rail
    // never crowds the viewport.
    let count = active_imports.len();
    let latest = active_imports.values().next_back()?;
    let latest_msg = latest.message.as_deref().unwrap_or("Working…");
    let detail = Some(format!("Latest: {} · {latest_msg}", latest.format_label()));
    Some(NotificationBanner {
        key: "banner-imports-multi".to_owned(),
        tone: BannerTone::Progress,
        badge: "IMPORTING",
        title: format!("{count} imports in progress"),
        detail,
        progress: None,
        actions: vec![BannerAction::new(
            "View imports",
            BannerActionStyle::Secondary,
            NotificationAction::OpenImports,
        )],
        dismiss_action: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fake_device(id: &str, label: &str, count: usize) -> DetectedEdgeTxDevice {
        let log_files = (0..count)
            .map(|i| PathBuf::from(format!("/media/EDGETX/LOGS/Heli-2026-08-29-1200{i:02}.csv")))
            .collect();
        DetectedEdgeTxDevice {
            id: id.to_owned(),
            label: label.to_owned(),
            mount_point: PathBuf::from("/media/EDGETX"),
            logs_dir: PathBuf::from("/media/EDGETX/LOGS"),
            sdcard_version: Some("2.10".to_owned()),
            log_files,
        }
    }

    #[test]
    fn projects_single_running_import_and_hides_on_import_chooser() {
        let mut active = BTreeMap::new();
        active.insert(
            7,
            ActiveImport {
                import_id: 7,
                format: service::FORMAT_EDGETX.to_owned(),
                message: Some("Reading Logo 700…".to_owned()),
                processed: Some(3),
                total: Some(10),
            },
        );
        let store = NotificationStore::default();

        let on_dashboard = project_banners(ProjectionInput {
            active_imports: &active,
            edgetx_copying: false,
            detected_devices: &[],
            store: &store,
            on_import_chooser: false,
            import_start_busy: false,
        });
        assert_eq!(on_dashboard.len(), 1);
        assert_eq!(on_dashboard[0].key, "banner-import-7");
        assert_eq!(on_dashboard[0].progress, Some((3, 10)));
        assert_eq!(on_dashboard[0].actions.len(), 2);
        assert_eq!(on_dashboard[0].actions[1].action, NotificationAction::StopImport(7));

        let on_chooser = project_banners(ProjectionInput {
            active_imports: &active,
            edgetx_copying: false,
            detected_devices: &[],
            store: &store,
            on_import_chooser: true,
            import_start_busy: false,
        });
        assert!(on_chooser.is_empty());
    }

    #[test]
    fn aggregates_multiple_concurrent_imports() {
        let mut active = BTreeMap::new();
        active.insert(1, ActiveImport::new(1, service::FORMAT_EDGETX));
        active.insert(
            2,
            ActiveImport {
                import_id: 2,
                format: service::FORMAT_VBAR.to_owned(),
                message: Some("Downloading flight 5 of 20…".to_owned()),
                processed: Some(5),
                total: Some(20),
            },
        );
        let store = NotificationStore::default();
        let banners = project_banners(ProjectionInput {
            active_imports: &active,
            edgetx_copying: false,
            detected_devices: &[],
            store: &store,
            on_import_chooser: false,
            import_start_busy: false,
        });
        assert_eq!(banners.len(), 1);
        assert_eq!(banners[0].key, "banner-imports-multi");
        assert_eq!(banners[0].title, "2 imports in progress");
        assert!(banners[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("VBar Cloud"));
    }

    #[test]
    fn prioritizes_errors_then_devices_then_running_then_success_and_caps() {
        let mut store = NotificationStore::default();
        store.push(
            Some("import-done-1".into()),
            BannerTone::Success,
            "COMPLETE",
            "Import complete",
            None,
            vec![],
        );
        store.push(
            Some("import-err-2".into()),
            BannerTone::Error,
            "ERROR",
            "Import failed",
            Some("disk full".into()),
            vec![],
        );

        let dev = fake_device("dev-1", "TX16S", 4);
        let mut active = BTreeMap::new();
        active.insert(3, ActiveImport::new(3, service::FORMAT_EDGETX));

        let banners = project_banners(ProjectionInput {
            active_imports: &active,
            edgetx_copying: false,
            detected_devices: &[&dev],
            store: &store,
            on_import_chooser: false,
            import_start_busy: false,
        });

        assert_eq!(banners.len(), MAX_VISIBLE_BANNERS);
        assert_eq!(banners[0].tone, BannerTone::Error);
        assert_eq!(banners[1].tone, BannerTone::Action);
        assert_eq!(banners[2].tone, BannerTone::Progress);
    }

    #[test]
    fn store_deduplicates_dismisses_and_clears_by_prefix() {
        let mut store = NotificationStore::default();
        let id1 = store.push(
            Some("import-done-5".into()),
            BannerTone::Success,
            "COMPLETE",
            "First",
            None,
            vec![],
        );
        let id2 = store.push(
            Some("import-done-5".into()),
            BannerTone::Success,
            "COMPLETE",
            "Second",
            None,
            vec![],
        );
        assert_ne!(id1, id2);
        assert_eq!(store.items().len(), 1);
        assert_eq!(store.items()[0].title, "Second");

        store.push(
            Some("other-1".into()),
            BannerTone::Warning,
            "WARNING",
            "Keep me",
            None,
            vec![],
        );
        assert!(store.clear_by_prefix("import-done-"));
        assert_eq!(store.items().len(), 1);
        assert_eq!(store.items()[0].title, "Keep me");

        let keep_id = store.items()[0].id;
        assert!(store.dismiss(keep_id));
        assert!(store.items().is_empty());
    }
}
