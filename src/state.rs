//! App state, navigation, and latest-wins background request plumbing.
//!
//! Async pattern: views call [`State::request_*`] helpers, which hand a blocking closure
//! to [`rune::Latest`]; it runs on the shared worker pool. [`poll`] drains finished
//! answers each frame and applies the newest one only.
//!
//! Each independent data source gets its own typed `Latest<T>` slot: latest-wins
//! is per slot, so unrelated answers never drop each other.
//!
//! Data sources: the dashboard and import screens read and write the app's own
//! SQLite db (see [`crate::db`]) — one fresh connection per request, WAL mode so
//! readers never block a writer.
//!
//! The import screens support multiple concurrent runs: each started pipeline
//! or re-import runs on its own background thread, pushes throttled live
//! snapshots onto [`State::progress_queue`], and pushes its final outcome onto
//! [`State::pipeline_done_queue`] (waking the app via `Waker`). Slow downloads
//! and CSV parsing run in parallel, while DB persist/delete mutations are
//! serialized in [`crate::import::service`].
//!
//! The history table *is* the import progress UI — there is no separate progress
//! or result screen. Each running row offers **Stop** (cooperative cancellation
//! via its per-run token in [`State::running_cancels`]; the pipeline unwinds at
//! its next checkpoint and stops pushing), a stopped or errored row **Start
//! again**, and live events show each row's message / processed / total until it
//! flips to counts or an error.
//!
//! Slot / queue layout:
//!
//! - [`State::import_action`] — the fast form actions (manual save, EdgeTX/VBar
//!   phase 1); the three saving flags are cross-checked, so two can never
//!   overlap on the slot.
//! - [`State::pipeline_done_queue`] — completion queue for all concurrent
//!   phase-2 pipelines and re-imports ("Resume"/"Re-import"), keyed by
//!   monotonic `run_id` so a late completion from a stopped run can never clear
//!   a newer run's cancel token on the same row.
//! - [`State::stop_done_queue`] — completion queue for Stop confirmation writes,
//!   so stopping multiple running imports back-to-back never drops a write.
//! - [`State::import_delete`] — deletes, serialized through
//!   [`State::delete_busy`]; own slot so a delete never supersedes other
//!   landings (and a double confirm can't supersede itself).
//! - [`State::import_history_latest`] — the history list.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{Datelike, Local, NaiveDate};
use rune::{Image, ImageCache, Latest, TextEdit, Tx, Waker};

use crate::config::{Config, ModeThemeConfig, SerializedSeeds};
use crate::db::{self, flights, import_rules, models, stats};
use crate::db::imports::{ImportRecord, ImportStatus};
use crate::device::watcher::{self, DeviceWatcherHandle};
use crate::device::{DetectedEdgeTxDevice, DeviceEvent};
use crate::import::edgetx::{EdgeTxScanPlan, classify_edgetx_paths};
use crate::import::progress::{ImportProgressEvent, ProgressSink};
use crate::import::service;
use crate::import::vbar::VbarCredentials;
use crate::notifications::{
    ActiveImport, BannerAction, BannerActionStyle, BannerTone, DetectedDevicePrompt,
    NotificationAction, NotificationBanner, NotificationStore, ProjectionInput, project_banners,
};
use crate::ui::theme::{self, AppearanceMode, FontFamily, FontSize, Palette, Rgb, SeedSlot, ThemeMode};

/// Top-level screens of the app.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Route {
    #[default]
    Dashboard,
    Flights,
    FlightDetail(i64),
    Models,
    ModelDetail(i64),
    Batteries,
    Import,
    Settings,
}

impl Route {
    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Activity",
            Self::Flights => "Flights",
            Self::FlightDetail(_) => "Flight",
            Self::Models => "Models",
            Self::ModelDetail(_) => "Model",
            Self::Batteries => "Batteries",
            Self::Import => "Import",
            Self::Settings => "Settings",
        }
    }
}

/// Everything the Flights list screen renders: the current page of flights plus
/// the alphabetical list of models for the filter picker.
pub struct FlightsListData {
    pub page: flights::FlightPage,
    pub models: Vec<models::ModelRef>,
}

/// Load state of the Flights list screen.
#[derive(Default)]
pub enum FlightsListLoad {
    #[default]
    Idle,
    Loading,
    Ready(FlightsListData),
    Error(String),
}

/// One uploaded model photo ready for UI rendering (DB metadata + decoded Rune image handle).
#[derive(Clone)]
pub struct ModelPhotoItem {
    pub photo: models::ModelPhoto,
    pub path: PathBuf,
    pub image: Option<Image>,
}

/// How the user chooses to handle a model's flights inside the Delete Model panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ModelDeleteMode {
    #[default]
    Transfer,
    DeleteFlights,
}

/// Raw background snapshot for the Model Detail screen (before attaching `ImageCache` handles).
pub struct ModelDetailSnapshot {
    pub model: models::Model,
    pub flights: Vec<flights::Flight>,
    pub photos: Vec<models::ModelPhoto>,
    pub other_models: Vec<models::ModelRef>,
    pub aliases: Vec<import_rules::ModelImportRule>,
}

/// Everything the Model Detail screen renders: the model record, its flights, its
/// uploaded photos (cover first), decoded high-res cover banner image, other models
/// available as flight-transfer targets, and its import aliases.
pub struct ModelDetailData {
    pub model: models::Model,
    pub flights: Vec<flights::Flight>,
    pub photos: Vec<ModelPhotoItem>,
    pub cover_image: Option<Image>,
    pub other_models: Vec<models::ModelRef>,
    pub aliases: Vec<import_rules::ModelImportRule>,
}

/// Load state of the Model Detail screen.
#[derive(Default)]
pub enum ModelDetailLoad {
    #[default]
    Idle,
    Loading(i64),
    Ready(ModelDetailData),
    Error(String),
}

/// Raw background snapshot for the flight detail screen (before attaching `ImageCache` handle).
pub struct FlightDetailSnapshot {
    pub flight: flights::FlightDetail,
    pub flight_number: i64,
    pub telemetry: Arc<Vec<flights::TelemetryPoint>>,
    pub merge_into_id: Option<i64>,
    pub models: Vec<models::ModelRef>,
    pub cover_photo: Option<models::ModelPhoto>,
}

/// Everything the flight detail screen renders, bundled into one background
/// request so the flight record, chronological model flight number, cover photo,
/// telemetry points, merge suggestion, and available models stay consistent.
pub struct FlightDetailData {
    pub flight: flights::FlightDetail,
    pub flight_number: i64,
    pub telemetry: Arc<Vec<flights::TelemetryPoint>>,
    pub merge_into_id: Option<i64>,
    pub models: Vec<models::ModelRef>,
    pub cover_image: Option<Image>,
}

/// Load state of the flight detail screen.
#[derive(Default)]
pub enum FlightDetailLoad {
    #[default]
    Idle,
    Loading(i64),
    Ready(FlightDetailData),
    Error(String),
}

/// Active pointer drag mode on the telemetry chart or its range slider.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum ChartDragMode {
    #[default]
    None,
    /// Panning the main plot when zoomed in.
    PlotPan { start_zoom: (f32, f32) },
    /// Dragging the range slider's left handle.
    SliderLeft,
    /// Dragging the range slider's right handle.
    SliderRight,
    /// Dragging the range slider's selected window to pan.
    SliderBody { start_zoom: (f32, f32) },
}

/// Minimum visible zoom span (2% of the flight duration).
pub const CHART_MIN_ZOOM_SPAN: f32 = 0.02;

/// Interactive state for the flight telemetry chart (visible series, zoom window,
/// hover crosshair, and active drag).
#[derive(Clone, Copy, Debug)]
pub struct TelemetryChartState {
    pub visible: [bool; 6],
    pub zoom_start: f32,
    pub zoom_end: f32,
    /// Hover position normalized to `0.0..=1.0` across the visible plot width.
    pub hover_t: Option<f32>,
    pub drag_mode: ChartDragMode,
    /// Last laid-out width of the main plot canvas in points (updated via `on_layout`).
    pub plot_width: f32,
}

impl Default for TelemetryChartState {
    fn default() -> Self {
        Self {
            visible: [true; 6],
            zoom_start: 0.0,
            zoom_end: 1.0,
            hover_t: None,
            drag_mode: ChartDragMode::None,
            plot_width: 928.0,
        }
    }
}

impl TelemetryChartState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_zoomed(&self) -> bool {
        self.zoom_start > 1e-4 || self.zoom_end < 1.0 - 1e-4
    }

    pub fn toggle_series(&mut self, index: usize) {
        if let Some(slot) = self.visible.get_mut(index) {
            *slot = !*slot;
        }
    }

    pub fn reset_zoom(&mut self) {
        self.zoom_start = 0.0;
        self.zoom_end = 1.0;
    }

    /// Zoom around normalized plot anchor `anchor_t` (`0.0..=1.0`).
    /// `scale_factor > 1.0` zooms in (smaller span); `< 1.0` zooms out.
    pub fn zoom_at(&mut self, scale_factor: f32, anchor_t: f32) {
        let anchor_t = anchor_t.clamp(0.0, 1.0);
        let old_span = (self.zoom_end - self.zoom_start).max(CHART_MIN_ZOOM_SPAN);
        let new_span = (old_span / scale_factor.max(0.05)).clamp(CHART_MIN_ZOOM_SPAN, 1.0);
        let focus = self.zoom_start + anchor_t * old_span;
        let mut start = focus - anchor_t * new_span;
        let mut end = start + new_span;
        if start < 0.0 {
            end -= start;
            start = 0.0;
        }
        if end > 1.0 {
            start -= end - 1.0;
            end = 1.0;
        }
        self.zoom_start = start.clamp(0.0, 1.0 - CHART_MIN_ZOOM_SPAN);
        self.zoom_end = end.clamp(self.zoom_start + CHART_MIN_ZOOM_SPAN, 1.0);
    }

    /// Shift the zoom window by `delta_data` in normalized full-series `[0, 1]` units,
    /// keeping the current span width constant.
    pub fn pan_window_from(&mut self, start_zoom: (f32, f32), delta_data: f32) {
        let span = (start_zoom.1 - start_zoom.0).clamp(CHART_MIN_ZOOM_SPAN, 1.0);
        let start = (start_zoom.0 + delta_data).clamp(0.0, 1.0 - span);
        self.zoom_start = start;
        self.zoom_end = (start + span).min(1.0);
    }
}

/// Maximum number of year selector pills shown at once in the Flight Activity header.
pub const MAX_VISIBLE_ACTIVITY_YEARS: usize = 5;

/// Interactive state for the dashboard's GitHub-style flight activity heatmap.
#[derive(Clone, Copy, Debug)]
pub struct DashboardActivityState {
    /// Currently displayed calendar year (`None` until the first dashboard snapshot lands).
    pub selected_year: Option<i32>,
    /// Paging offset into `ActivitySummary::available_years` when more than
    /// [`MAX_VISIBLE_ACTIVITY_YEARS`] years exist.
    pub year_page_offset: usize,
    /// Calendar date currently hovered inside the heatmap canvas.
    pub hover_date: Option<NaiveDate>,
    /// Calendar date whose flights are shown below the heatmap (defaults to the latest active day).
    pub selected_date: Option<NaiveDate>,
    /// Last laid-out width of the heatmap canvas in points (updated via `on_layout`).
    pub grid_width: f32,
}

impl Default for DashboardActivityState {
    fn default() -> Self {
        Self {
            selected_year: None,
            year_page_offset: 0,
            hover_date: None,
            selected_date: None,
            grid_width: 820.0,
        }
    }
}

/// Load state for the flights belonging to the currently selected heatmap day.
#[derive(Default)]
pub enum DayFlightsLoad {
    #[default]
    Idle,
    Loading(NaiveDate),
    Ready(NaiveDate, Vec<flights::Flight>),
    Error(String),
}

/// Everything the dashboard screen renders, bundled into one background request so a
/// single `Latest` slot stays consistent.
pub struct DashboardData {
    pub stats: stats::DashboardStats,
    pub activity: stats::ActivitySummary,
    /// Flights for the initially selected (or preserved) local calendar day,
    /// preloaded alongside the summary so the table renders immediately on first paint.
    pub initial_day_flights: Option<(NaiveDate, Vec<flights::Flight>)>,
}

/// Load state of the dashboard screen.
#[derive(Default)]
pub enum DashboardLoad {
    #[default]
    Idle,
    Loading,
    Ready(DashboardData),
    Error(String),
}

/// The step of the import screen, mirroring the web's `/import/*` routes
/// (`ImportFlight.tsx`'s nested routes). The web's progress/result screens have
/// no counterpart here — the history table *is* the progress UI.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ImportStep {
    /// Source picker + import history (the web's `/import` index).
    #[default]
    Chooser,
    /// Manual entry form (the web's `/import/manual`).
    Manual,
    /// EdgeTX drop form (the web's `/import/edgetx`).
    EdgeTx,
    /// VBar Cloud credentials form (the web's `/import/vbar` — also reused for
    /// re-importing a VBar history row, which re-prompts for credentials).
    Vbar,
}

/// Which fast form action landed on [`State::import_action`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FormActionKind {
    /// Save the manual entry form as a flight (no import row).
    Manual,
    /// Start an EdgeTX import: create the row + save the raw files.
    EdgeTxStart,
    /// Start a VBar Cloud import: create the row + record its directory (the
    /// flights are downloaded on [`State::import_pipeline`]).
    VbarStart,
}

/// Which long-running import job landed on [`State::import_pipeline`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PipelineActionKind {
    /// Run parse → persist for the given (already started) EdgeTX import.
    EdgeTxPipeline(i64),
    /// Run login → download → parse → persist for the given VBar import.
    VbarPipeline(i64),
    /// Re-import the given VBar row with fresh credentials.
    VbarReimport(i64),
    /// Re-import the given non-VBar row from saved raw files.
    Reimport(i64),
}

impl PipelineActionKind {
    fn import_id(self) -> i64 {
        match self {
            Self::EdgeTxPipeline(id)
            | Self::VbarPipeline(id)
            | Self::VbarReimport(id)
            | Self::Reimport(id) => id,
        }
    }
}

pub struct State {
    pub route: Route,
    /// Most recent route to return to when pressing "← Back" on a detail screen.
    pub route_return: Route,
    /// Multi-step back-navigation stack (mirrors React Router's `navigate(-1)`).
    nav_history: Vec<Route>,
    pub config: Config,
    /// Non-fatal error from persisting appearance settings to `config.toml`.
    pub appearance_save_error: Option<String>,
    /// Open state of the Appearance Preset dropdown in Settings.
    pub settings_preset_menu_open: bool,
    /// Open state of the Appearance Font dropdown in Settings.
    pub settings_font_menu_open: bool,
    /// Currently open anchored color picker popover in Settings (`(polarity, seed slot)`).
    pub settings_color_picker: Option<(ThemeMode, SeedSlot)>,
    /// Preserved HSV hue (`0..360`) while dragging in the color picker so dark/gray
    /// picks don't snap the hue bar back to 0°.
    pub settings_picker_hue: f64,
    /// Per-polarity `#rrggbb` text inputs for Background / Card / Border / Foreground / Primary / Secondary.
    pub settings_hex_dark: [TextEdit; 6],
    pub settings_hex_light: [TextEdit; 6],
    settings_hex_dark_last: [String; 6],
    settings_hex_light_last: [String; 6],
    pub dashboard: DashboardLoad,
    pub dashboard_activity: DashboardActivityState,
    pub dashboard_day_flights: DayFlightsLoad,
    /// Dedicated slot for the dashboard fetch (latest-wins is per slot).
    pub dashboard_latest: Latest<Result<DashboardData, String>>,
    /// Dedicated slot for loading the flights of a clicked heatmap day.
    pub dashboard_day_flights_latest: Latest<(NaiveDate, Result<Vec<flights::Flight>, String>)>,

    // -- Flights list screen -------------------------------------------------
    pub flights_list: FlightsListLoad,
    pub flights_search: TextEdit,
    flights_applied_search: String,
    pub flights_model_filter: Option<i64>,
    pub flights_model_menu_open: bool,
    pub flights_sort_by: flights::FlightSortColumn,
    pub flights_sort_order: flights::FlightSortOrder,
    pub flights_page: i64,
    /// Dedicated slot for loading the paginated Flights list + model filter options.
    pub flights_list_latest: Latest<Result<FlightsListData, String>>,

    // -- Model detail screen -------------------------------------------------
    pub model_detail: ModelDetailLoad,
    /// Slide-over "Model Settings" drawer visibility.
    pub model_settings_open: bool,
    pub model_rename_editing: bool,
    pub model_rename_input: TextEdit,
    pub model_rename_busy: bool,
    pub model_rename_error: Option<String>,
    /// In-drawer Delete Model confirmation view on the Model Detail screen.
    pub model_delete_open: bool,
    pub model_delete_mode: ModelDeleteMode,
    pub model_delete_target_id: Option<i64>,
    pub model_delete_target_menu_open: bool,
    pub model_delete_transfer_aliases: bool,
    pub model_delete_ignore_aliases: bool,
    pub model_delete_busy: bool,
    pub model_delete_error: Option<String>,
    /// Inline "+ Add alias" editor inside Model Settings.
    pub model_alias_adding: bool,
    pub model_alias_input: TextEdit,
    pub model_alias_busy: bool,
    pub model_alias_error: Option<String>,
    /// Model photos upload / cover / delete / lightbox state.
    pub model_photo_busy: bool,
    pub model_photo_error: Option<String>,
    pub model_photo_hover: bool,
    pub model_photo_pending_delete: Option<i64>,
    pub model_photo_lightbox_id: Option<i64>,
    pub model_photo_lightbox_image: Option<Image>,
    /// Dedicated slot for loading a model's details, flights, photos, aliases, and other models.
    pub model_detail_latest: Latest<(i64, Result<ModelDetailSnapshot, String>)>,
    /// Dedicated slot for renaming a model.
    pub model_rename_latest: Latest<(i64, Result<models::Model, String>)>,
    /// Dedicated slot for deleting a model (with flight transfer or cascade delete).
    pub model_delete_latest: Latest<(i64, models::DeleteModelFlightsAction, Result<(), String>)>,
    /// Dedicated slot for adding an import alias to a model.
    pub model_alias_add_latest: Latest<(i64, Result<import_rules::ModelImportRule, String>)>,
    /// Dedicated slot for removing an import alias from a model.
    pub model_alias_remove_latest: Latest<(i64, i64, Result<(), String>)>,
    /// Dedicated slot for uploading photos to a model.
    pub model_photo_upload_latest: Latest<(i64, Result<Vec<models::ModelPhoto>, String>)>,
    /// Dedicated slot for marking a photo as the model's explicit cover photo.
    pub model_photo_cover_latest: Latest<(i64, i64, Result<(), String>)>,
    /// Dedicated slot for deleting a single model photo.
    pub model_photo_delete_latest: Latest<(i64, i64, Result<(), String>)>,

    // -- Flight detail screen ------------------------------------------------
    pub flight_detail: FlightDetailLoad,
    pub flight_chart: TelemetryChartState,
    /// Slide-over "Flight Settings" drawer visibility.
    pub flight_settings_open: bool,
    /// Inline two-step confirmation for "Merge with previous" inside Flight Settings.
    pub confirm_merge: bool,
    /// True while a flight merge is running on [`State::flight_merge_latest`].
    pub merge_busy: bool,
    /// Error from the last merge attempt, cleared on navigation.
    pub merge_error: Option<String>,
    /// Open state of the "Assigned Model" select dropdown inside Flight Settings.
    pub flight_model_menu_open: bool,
    /// Draft target model id selected inside Flight Settings before pressing Save.
    pub flight_reassign_target_id: Option<i64>,
    /// True while reassigning a flight to another model.
    pub flight_reassign_busy: bool,
    /// Error from the last flight model reassignment attempt.
    pub flight_reassign_error: Option<String>,
    /// Dedicated slot for loading a flight's detail + telemetry + merge suggestion + cover photo.
    pub flight_detail_latest: Latest<(i64, Result<FlightDetailSnapshot, String>)>,
    /// Dedicated slot for merging a flight with its preceding continuation flight.
    pub flight_merge_latest: Latest<Result<i64, String>>,
    /// Dedicated slot for reassigning a flight to another model.
    pub flight_reassign_latest: Latest<(i64, Result<(), String>)>,
    /// Rune async image decoder cache for local model photos.
    image_cache: ImageCache,

    // -- Import screens ------------------------------------------------------
    /// Which step of the import screen is shown.
    pub import_step: ImportStep,
    /// History rows for the chooser screen (newest first) — the only progress
    /// UI: a running row's message/counts stream in through this list.
    pub import_history: Vec<ImportRecord>,
    /// True while the *first* history fetch is in flight (the card stays hidden,
    /// like the web's `isPending` early return; refetches keep showing the old rows).
    pub import_history_loading: bool,
    /// Error from the last import action or form (manual flight, create, reimport,
    /// delete, history list); cleared whenever the step changes.
    pub import_error: Option<String>,
    /// The row whose delete confirmation is armed (two-step confirm — the web
    /// uses `window.confirm`, which has no native counterpart here).
    pub pending_delete: Option<i64>,
    /// The row whose warnings list is expanded inline beneath it.
    pub expanded_warnings: Option<i64>,
    /// True while a manual flight save is in flight (disables the manual form).
    pub manual_saving: bool,
    /// True while an EdgeTX phase 1 (row creation + raw-file save) is in flight
    /// (disables the drop form's submit).
    pub edgetx_saving: bool,
    /// Manual entry form fields.
    pub manual_model: TextEdit,
    pub manual_date: TextEdit,
    pub manual_minutes: TextEdit,
    pub manual_seconds: TextEdit,
    /// EdgeTX drop form: chosen CSV paths (csv-filtered, deduped by name, like
    /// the web's `EdgetxDropForm`).
    pub edgetx_files: Vec<PathBuf>,
    /// Pre-flight metadata classification of [`State::edgetx_files`] (new vs.
    /// already imported vs. ignored vs. invalid).
    pub edgetx_scan: EdgeTxScanPlan,
    /// True while the background metadata scan of `edgetx_files` is in flight.
    pub edgetx_scanning: bool,
    /// When true, the EdgeTX form also includes already-imported files in the run.
    pub edgetx_include_already_imported: bool,
    /// Monotonic generation counter guarding [`State::edgetx_scan_latest`].
    edgetx_scan_gen: u64,
    /// Dedicated slot for classifying `edgetx_files` against SQLite + `stat` metadata.
    pub edgetx_scan_latest: Latest<(u64, Result<EdgeTxScanPlan, String>)>,
    /// Source paths and `include_already_imported` flag stashed between instant
    /// Phase 1 (`start_edge_tx_import`) and Phase 2 (`run_edge_tx_pipeline`).
    edgetx_run_request: Option<(Vec<PathBuf>, bool)>,
    /// Whether the drop zone is hovered during a drag (highlight the border).
    pub edgetx_hover: bool,
    /// VBar credentials form fields (the web's `VbarCredentialsForm`). The
    /// password is masked with a secure input; none of it is ever persisted.
    pub vbar_username: TextEdit,
    pub vbar_password: TextEdit,
    pub vbar_description: TextEdit,
    /// The history row a VBar re-import targets (`Some` → the credentials form
    /// runs in "Re-import" mode: no description field, re-import on submit).
    pub vbar_reimport_id: Option<i64>,
    /// The credentials of the VBar import whose phase 1 just landed, carried
    /// into its phase-2 pipeline request. Memory only, cleared the moment it
    /// is consumed or phase 1 fails — never written anywhere.
    vbar_run_creds: Option<VbarCredentials>,
    /// True while a VBar phase-1 start background request runs (disables the
    /// credentials form's submit button, like the web's `isPending`).
    pub vbar_saving: bool,
    /// True while a delete request runs on [`State::import_delete`].
    pub delete_busy: bool,
    /// Monotonic run id assigned to every spawned import pipeline so a late
    /// completion/stop from an earlier run on the same row can never touch a
    /// newer run's cancel token.
    next_run_id: u64,
    /// Active runs keyed by import id: `(run_id, cancel_token)`. Presence means
    /// that row currently has a pipeline in flight and can be stopped.
    running_cancels: HashMap<i64, (u64, Arc<AtomicBool>)>,
    /// Live progress snapshots pushed by running pipelines (see
    /// [`ProgressSink`](crate::import::progress::ProgressSink)); [`poll`] drains
    /// the queue and applies each snapshot to its row, so a running row re-renders
    /// the moment a checkpoint lands — no poll tick in between.
    progress_queue: Arc<Mutex<Vec<ImportProgressEvent>>>,
    /// Completion events pushed by finished background import pipeline threads:
    /// `(run_id, kind, outcome)`.
    pipeline_done_queue: Arc<Mutex<Vec<(u64, PipelineActionKind, Result<i64, String>)>>>,
    /// Completion events pushed by background Stop confirmation writes:
    /// `(import_id, run_id, outcome)`.
    stop_done_queue: Arc<Mutex<Vec<(i64, Option<u64>, Result<(), String>)>>>,
    /// The app's waker (set in `AppSpec::setup`), handed to every pipeline's sink
    /// and completion thread so pushed events wake [`poll`] immediately.
    waker: Option<Waker>,

    /// Dedicated slot for the fast form actions (manual save, phase 1 starts);
    /// the saving flags are cross-checked so no landing is superseded.
    pub import_action: Latest<(FormActionKind, Result<i64, String>)>,
    /// Dedicated slot for deletes, serialized through [`State::delete_busy`].
    pub import_delete: Latest<(i64, Result<(), String>)>,
    /// Dedicated slot for the history list.
    pub import_history_latest: Latest<Result<Vec<ImportRecord>, String>>,
    /// All active model import rules (aliases + ignored models) shown on the Import chooser.
    pub import_rules: Vec<import_rules::ModelImportRule>,
    /// True while removing/un-ignoring a rule on the Import screen.
    pub import_rule_busy: bool,
    /// Dedicated slot for loading all model import rules.
    pub import_rules_latest: Latest<Result<Vec<import_rules::ModelImportRule>, String>>,
    /// Dedicated slot for removing a rule from the Import Rules card.
    pub import_rule_remove_latest: Latest<(i64, Result<(), String>)>,

    // -- Top-of-app notifications & USB device detection ---------------------
    /// Live summary of running import pipelines keyed by import id, tracked
    /// independently of `import_history` so the top banner works from any screen.
    active_imports: BTreeMap<i64, ActiveImport>,
    /// Currently mounted EdgeTX storage devices containing importable logs.
    detected_devices: BTreeMap<String, DetectedEdgeTxDevice>,
    /// Metadata scan plans for mounted devices keyed by `device.id`.
    detected_device_scans: HashMap<String, EdgeTxScanPlan>,
    /// Monotonic generation counter guarding [`State::device_scans_latest`].
    device_scans_gen: u64,
    /// Dedicated slot for classifying mounted devices' log lists against SQLite.
    pub device_scans_latest: Latest<(u64, Vec<(String, EdgeTxScanPlan)>)>,
    /// Device IDs dismissed by the user for the current mount session (cleared
    /// when the device disconnects so reconnecting prompts again).
    dismissed_devices: HashSet<String>,
    /// Discrete notification store (completions, failures, alerts).
    notifications: NotificationStore,
    /// Connect/disconnect events pushed by the background device watcher thread.
    device_event_queue: Arc<Mutex<Vec<DeviceEvent>>>,
    /// RAII handle keeping the background device watcher alive for the app's life.
    device_watcher: Option<DeviceWatcherHandle>,
}

impl State {
    pub fn new(config: Config) -> Self {
        let (settings_hex_dark, settings_hex_dark_last) =
            hex_edits_for_seeds(config.appearance.resolved_seeds(ThemeMode::Dark));
        let (settings_hex_light, settings_hex_light_last) =
            hex_edits_for_seeds(config.appearance.resolved_seeds(ThemeMode::Light));
        Self {
            route: Route::default(),
            route_return: Route::Dashboard,
            nav_history: Vec::new(),
            config,
            appearance_save_error: None,
            settings_preset_menu_open: false,
            settings_font_menu_open: false,
            settings_color_picker: None,
            settings_picker_hue: 0.0,
            settings_hex_dark,
            settings_hex_light,
            settings_hex_dark_last,
            settings_hex_light_last,
            dashboard: DashboardLoad::default(),
            dashboard_activity: DashboardActivityState::default(),
            dashboard_day_flights: DayFlightsLoad::default(),
            dashboard_latest: Latest::default(),
            dashboard_day_flights_latest: Latest::default(),
            flights_list: FlightsListLoad::default(),
            flights_search: TextEdit::default(),
            flights_applied_search: String::new(),
            flights_model_filter: None,
            flights_model_menu_open: false,
            flights_sort_by: flights::FlightSortColumn::Date,
            flights_sort_order: flights::FlightSortOrder::Desc,
            flights_page: 1,
            flights_list_latest: Latest::default(),
            model_detail: ModelDetailLoad::default(),
            model_settings_open: false,
            model_rename_editing: false,
            model_rename_input: TextEdit::default(),
            model_rename_busy: false,
            model_rename_error: None,
            model_delete_open: false,
            model_delete_mode: ModelDeleteMode::default(),
            model_delete_target_id: None,
            model_delete_target_menu_open: false,
            model_delete_transfer_aliases: true,
            model_delete_ignore_aliases: true,
            model_delete_busy: false,
            model_delete_error: None,
            model_alias_adding: false,
            model_alias_input: TextEdit::default(),
            model_alias_busy: false,
            model_alias_error: None,
            model_photo_busy: false,
            model_photo_error: None,
            model_photo_hover: false,
            model_photo_pending_delete: None,
            model_photo_lightbox_id: None,
            model_photo_lightbox_image: None,
            model_detail_latest: Latest::default(),
            model_rename_latest: Latest::default(),
            model_delete_latest: Latest::default(),
            model_alias_add_latest: Latest::default(),
            model_alias_remove_latest: Latest::default(),
            model_photo_upload_latest: Latest::default(),
            model_photo_cover_latest: Latest::default(),
            model_photo_delete_latest: Latest::default(),
            flight_detail: FlightDetailLoad::default(),
            flight_chart: TelemetryChartState::default(),
            flight_settings_open: false,
            confirm_merge: false,
            merge_busy: false,
            merge_error: None,
            flight_model_menu_open: false,
            flight_reassign_target_id: None,
            flight_reassign_busy: false,
            flight_reassign_error: None,
            flight_detail_latest: Latest::default(),
            flight_merge_latest: Latest::default(),
            flight_reassign_latest: Latest::default(),
            image_cache: ImageCache::new(Arc::new(|| {})),
            import_step: ImportStep::default(),
            import_history: Vec::new(),
            import_history_loading: false,
            import_error: None,
            pending_delete: None,
            expanded_warnings: None,
            manual_saving: false,
            edgetx_saving: false,
            manual_model: TextEdit::default(),
            manual_date: TextEdit::default(),
            manual_minutes: TextEdit::default(),
            manual_seconds: TextEdit::default(),
            edgetx_files: Vec::new(),
            edgetx_scan: EdgeTxScanPlan::default(),
            edgetx_scanning: false,
            edgetx_include_already_imported: false,
            edgetx_scan_gen: 0,
            edgetx_scan_latest: Latest::default(),
            edgetx_run_request: None,
            edgetx_hover: false,
            vbar_username: TextEdit::default(),
            vbar_password: TextEdit::default(),
            vbar_description: TextEdit::default(),
            vbar_reimport_id: None,
            vbar_run_creds: None,
            vbar_saving: false,
            delete_busy: false,
            next_run_id: 0,
            running_cancels: HashMap::new(),
            progress_queue: Arc::new(Mutex::new(Vec::new())),
            pipeline_done_queue: Arc::new(Mutex::new(Vec::new())),
            stop_done_queue: Arc::new(Mutex::new(Vec::new())),
            waker: None,
            import_action: Latest::default(),
            import_delete: Latest::default(),
            import_history_latest: Latest::default(),
            import_rules: Vec::new(),
            import_rule_busy: false,
            import_rules_latest: Latest::default(),
            import_rule_remove_latest: Latest::default(),
            active_imports: BTreeMap::new(),
            detected_devices: BTreeMap::new(),
            detected_device_scans: HashMap::new(),
            device_scans_gen: 0,
            device_scans_latest: Latest::default(),
            dismissed_devices: HashSet::new(),
            notifications: NotificationStore::default(),
            device_event_queue: Arc::new(Mutex::new(Vec::new())),
            device_watcher: None,
        }
    }

    /// Resolved surface polarity (`Dark` or `Light`) for the current frame.
    pub fn resolved_mode(&self, system_dark: bool) -> ThemeMode {
        self.config.appearance.mode.resolve(system_dark)
    }

    /// Resolve the active [`Palette`] for rendering the current frame.
    pub fn active_palette(&self, system_dark: bool) -> Palette {
        self.config.appearance.palette(system_dark)
    }

    /// Borrow the hex [`TextEdit`] for `(mode, slot)`.
    pub fn settings_hex_edit(&self, mode: ThemeMode, slot: SeedSlot) -> &TextEdit {
        match mode {
            ThemeMode::Dark => &self.settings_hex_dark[slot.index()],
            ThemeMode::Light => &self.settings_hex_light[slot.index()],
        }
    }

    /// Mutably borrow the hex [`TextEdit`] for `(mode, slot)`.
    pub fn settings_hex_edit_mut(&mut self, mode: ThemeMode, slot: SeedSlot) -> &mut TextEdit {
        match mode {
            ThemeMode::Dark => &mut self.settings_hex_dark[slot.index()],
            ThemeMode::Light => &mut self.settings_hex_light[slot.index()],
        }
    }

    /// Switch the appearance mode (`System` / `Light` / `Dark`), update native window
    /// chrome live, and persist to `config.toml`.
    pub fn set_appearance_mode(&mut self, mode: AppearanceMode, tx: &mut Tx) {
        self.config.appearance.mode = mode;
        self.settings_preset_menu_open = false;
        self.settings_font_menu_open = false;
        self.settings_color_picker = None;
        tx.set_color_scheme(mode.to_color_scheme());
        self.persist_appearance();
    }

    /// Switch the active UI typeface family and persist to `config.toml`.
    pub fn set_appearance_font(&mut self, font: FontFamily) {
        self.settings_font_menu_open = false;
        if self.config.appearance.font == font {
            return;
        }
        self.config.appearance.font = font;
        self.persist_appearance();
    }

    /// Switch the active UI font size scale and persist to `config.toml`.
    pub fn set_appearance_font_size(&mut self, font_size: FontSize) {
        self.settings_font_menu_open = false;
        self.settings_preset_menu_open = false;
        self.settings_color_picker = None;
        if self.config.appearance.font_size == font_size {
            return;
        }
        self.config.appearance.font_size = font_size;
        self.persist_appearance();
    }

    /// Switch the active polarity's preset (`"logo-700"`, `"goosky"`, or `"custom"`).
    /// Choosing a paired built-in preset also keeps the opposite polarity in sync
    /// unless that opposite polarity has been customized.
    pub fn set_appearance_preset(&mut self, active_mode: ThemeMode, preset_id: &str) {
        self.settings_preset_menu_open = false;
        self.settings_font_menu_open = false;
        self.settings_color_picker = None;
        let canonical = theme::normalize_preset_id(preset_id);
        if canonical == theme::PRESET_CUSTOM {
            let current = self.config.appearance.resolved_seeds(active_mode);
            *self.config.appearance.for_mode_mut(active_mode) = ModeThemeConfig {
                preset: theme::PRESET_CUSTOM.to_owned(),
                seeds: Some(SerializedSeeds::from_theme_seeds(current)),
            };
            self.sync_hex_inputs_for_mode(active_mode);
        } else {
            *self.config.appearance.for_mode_mut(active_mode) =
                ModeThemeConfig::for_preset(canonical);
            self.sync_hex_inputs_for_mode(active_mode);

            let other = match active_mode {
                ThemeMode::Dark => ThemeMode::Light,
                ThemeMode::Light => ThemeMode::Dark,
            };
            if !self.config.appearance.for_mode(other).is_custom() {
                *self.config.appearance.for_mode_mut(other) =
                    ModeThemeConfig::for_preset(canonical);
                self.sync_hex_inputs_for_mode(other);
            }
        }
        self.persist_appearance();
    }

    /// Toggle the anchored color picker popover for `(mode, slot)`.
    pub fn toggle_settings_color_picker(&mut self, mode: ThemeMode, slot: SeedSlot) {
        self.settings_preset_menu_open = false;
        self.settings_font_menu_open = false;
        if self.settings_color_picker == Some((mode, slot)) {
            self.settings_color_picker = None;
        } else {
            let current = self.config.appearance.resolved_seeds(mode).get(slot);
            let (h, _, _) = current.to_hsv();
            self.settings_picker_hue = h;
            self.settings_color_picker = Some((mode, slot));
        }
    }

    /// Update one seed color for `mode` (switching that mode's preset to `"custom"`).
    /// Pass `persist = false` during continuous pointer drags and `true` on release.
    pub fn set_appearance_seed(
        &mut self,
        mode: ThemeMode,
        slot: SeedSlot,
        rgb: Rgb,
        persist: bool,
    ) {
        let updated = self.config.appearance.resolved_seeds(mode).with(slot, rgb);
        *self.config.appearance.for_mode_mut(mode) = ModeThemeConfig {
            preset: theme::PRESET_CUSTOM.to_owned(),
            seeds: Some(SerializedSeeds::from_theme_seeds(updated)),
        };
        self.sync_hex_input_slot(mode, slot, rgb);
        if updated.card.is_none() && matches!(slot, SeedSlot::Background | SeedSlot::Foreground) {
            self.sync_hex_input_slot(mode, SeedSlot::Card, updated.effective_card());
        }
        if updated.border.is_none()
            && matches!(
                slot,
                SeedSlot::Background | SeedSlot::Card | SeedSlot::Foreground
            )
        {
            self.sync_hex_input_slot(mode, SeedSlot::Border, updated.effective_border());
        }
        if persist {
            self.persist_appearance();
        }
    }

    /// Toggle whether `mode`'s card surface is derived automatically from `background`
    /// (`derive = true`) or controlled by an explicit custom color (`derive = false`).
    pub fn set_card_derive_from_background(&mut self, mode: ThemeMode, derive: bool) {
        let current = self.config.appearance.resolved_seeds(mode);
        let updated = if derive {
            if self.settings_color_picker == Some((mode, SeedSlot::Card)) {
                self.settings_color_picker = None;
            }
            current.with_card(None)
        } else {
            current.with_card(Some(current.effective_card()))
        };
        self.apply_optional_seed_update(mode, updated, derive);
        self.sync_hex_input_slot(mode, SeedSlot::Card, updated.effective_card());
        if updated.border.is_none() {
            self.sync_hex_input_slot(mode, SeedSlot::Border, updated.effective_border());
        }
        self.persist_appearance();
    }

    /// Toggle whether `mode`'s border/divider color is derived automatically from the
    /// active surface (`derive = true`) or controlled by an explicit custom color.
    pub fn set_border_derive(&mut self, mode: ThemeMode, derive: bool) {
        let current = self.config.appearance.resolved_seeds(mode);
        let updated = if derive {
            if self.settings_color_picker == Some((mode, SeedSlot::Border)) {
                self.settings_color_picker = None;
            }
            current.with_border(None)
        } else {
            current.with_border(Some(current.effective_border()))
        };
        self.apply_optional_seed_update(mode, updated, derive);
        self.sync_hex_input_slot(mode, SeedSlot::Border, updated.effective_border());
        self.persist_appearance();
    }

    fn apply_optional_seed_update(
        &mut self,
        mode: ThemeMode,
        updated: theme::ThemeSeeds,
        snap_to_preset_if_matching: bool,
    ) {
        if snap_to_preset_if_matching
            && let Some(matched) = theme::BUILTIN_PRESETS
                .iter()
                .find(|preset| preset.seeds_for(mode) == updated)
        {
            *self.config.appearance.for_mode_mut(mode) = ModeThemeConfig::for_preset(matched.id);
        } else {
            *self.config.appearance.for_mode_mut(mode) = ModeThemeConfig {
                preset: theme::PRESET_CUSTOM.to_owned(),
                seeds: Some(SerializedSeeds::from_theme_seeds(updated)),
            };
        }
    }

    /// Update one seed color from HSV controls inside the color picker popover while
    /// preserving the active hue across achromatic drags.
    pub fn set_appearance_seed_hsv(
        &mut self,
        mode: ThemeMode,
        slot: SeedSlot,
        h: f64,
        s: f64,
        v: f64,
        persist: bool,
    ) {
        self.settings_picker_hue = h.rem_euclid(360.0);
        let rgb = Rgb::from_hsv(self.settings_picker_hue, s, v);
        self.set_appearance_seed(mode, slot, rgb, persist);
    }

    /// Normalize a hex field on Enter: apply valid `#rgb`/`#rrggbb` canonically or
    /// restore the active seed's hex if invalid.
    pub fn commit_settings_hex_slot(&mut self, mode: ThemeMode, slot: SeedSlot) {
        let raw = self.settings_hex_edit(mode, slot).text.clone();
        if let Some(rgb) = Rgb::from_hex(&raw) {
            let (h, _, _) = rgb.to_hsv();
            if self.settings_color_picker == Some((mode, slot)) {
                self.settings_picker_hue = h;
            }
            self.set_appearance_seed(mode, slot, rgb, true);
        } else {
            let current = self.config.appearance.resolved_seeds(mode).get(slot);
            self.sync_hex_input_slot(mode, slot, current);
        }
    }

    /// Reset `mode` back to the default built-in preset (`Logo 700`) and clear custom seeds.
    pub fn reset_appearance_mode(&mut self, mode: ThemeMode) {
        self.settings_preset_menu_open = false;
        self.settings_color_picker = None;
        *self.config.appearance.for_mode_mut(mode) = ModeThemeConfig::default();
        self.sync_hex_inputs_for_mode(mode);
        self.persist_appearance();
    }

    /// React to live keystrokes in Settings hex inputs (called from [`poll`]).
    pub fn sync_settings_hex_edits(&mut self) -> bool {
        if self.route != Route::Settings {
            return false;
        }
        let mut changed = false;
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            for slot in SeedSlot::ALL {
                let idx = slot.index();
                let current_text = match mode {
                    ThemeMode::Dark => self.settings_hex_dark[idx].text.clone(),
                    ThemeMode::Light => self.settings_hex_light[idx].text.clone(),
                };
                let last_text = match mode {
                    ThemeMode::Dark => &mut self.settings_hex_dark_last[idx],
                    ThemeMode::Light => &mut self.settings_hex_light_last[idx],
                };
                if current_text == *last_text {
                    continue;
                }
                *last_text = current_text.clone();
                changed = true;
                if let Some(rgb) = Rgb::from_hex(&current_text) {
                    let current_seeds = self.config.appearance.resolved_seeds(mode);
                    let existing = current_seeds.get(slot);
                    let was_derived = (slot == SeedSlot::Card && current_seeds.card.is_none())
                        || (slot == SeedSlot::Border && current_seeds.border.is_none());
                    if rgb != existing
                        || was_derived
                        || !self.config.appearance.for_mode(mode).is_custom()
                    {
                        let updated = current_seeds.with(slot, rgb);
                        *self.config.appearance.for_mode_mut(mode) = ModeThemeConfig {
                            preset: theme::PRESET_CUSTOM.to_owned(),
                            seeds: Some(SerializedSeeds::from_theme_seeds(updated)),
                        };
                        if updated.card.is_none()
                            && matches!(slot, SeedSlot::Background | SeedSlot::Foreground)
                        {
                            self.sync_hex_input_slot(mode, SeedSlot::Card, updated.effective_card());
                        }
                        if updated.border.is_none()
                            && matches!(
                                slot,
                                SeedSlot::Background | SeedSlot::Card | SeedSlot::Foreground
                            )
                        {
                            self.sync_hex_input_slot(
                                mode,
                                SeedSlot::Border,
                                updated.effective_border(),
                            );
                        }
                        if self.settings_color_picker == Some((mode, slot)) {
                            let (h, _, _) = rgb.to_hsv();
                            self.settings_picker_hue = h;
                        }
                        self.persist_appearance();
                    }
                }
            }
        }
        changed
    }

    fn sync_hex_inputs_for_mode(&mut self, mode: ThemeMode) {
        let seeds = self.config.appearance.resolved_seeds(mode);
        let (edits, lasts) = hex_edits_for_seeds(seeds);
        match mode {
            ThemeMode::Dark => {
                self.settings_hex_dark = edits;
                self.settings_hex_dark_last = lasts;
            }
            ThemeMode::Light => {
                self.settings_hex_light = edits;
                self.settings_hex_light_last = lasts;
            }
        }
    }

    fn sync_hex_input_slot(&mut self, mode: ThemeMode, slot: SeedSlot, rgb: Rgb) {
        let hex = rgb.to_hex();
        let idx = slot.index();
        match mode {
            ThemeMode::Dark => {
                self.settings_hex_dark[idx] = TextEdit::new(&hex);
                self.settings_hex_dark_last[idx] = hex;
            }
            ThemeMode::Light => {
                self.settings_hex_light[idx] = TextEdit::new(&hex);
                self.settings_hex_light_last[idx] = hex;
            }
        }
    }

    fn persist_appearance(&mut self) {
        match self.config.save() {
            Ok(()) => self.appearance_save_error = None,
            Err(err) => self.appearance_save_error = Some(err.to_string()),
        }
    }

    /// Store the app's waker (set in `AppSpec::setup`): it rides into every
    /// pipeline's progress sink and the image cache, so pushed events and decoded
    /// images wake [`poll`] / render immediately.
    pub fn set_waker(&mut self, waker: Waker) {
        self.image_cache = ImageCache::new(waker.clone());
        self.waker = Some(waker);
    }

    /// Start the background EdgeTX removable-storage watcher once `waker` is set.
    pub fn start_device_watcher(&mut self) {
        if self.device_watcher.is_none() {
            self.device_watcher =
                watcher::start_watcher(self.device_event_queue.clone(), self.waker.clone());
        }
    }

    /// Project active top-of-app notification banners (errors, EdgeTX device
    /// prompts, running imports, and discrete alerts) for [`crate::ui::notifications`].
    pub fn active_banners(&self) -> Vec<NotificationBanner> {
        let visible_devices: Vec<DetectedDevicePrompt<'_>> = self
            .detected_devices
            .values()
            .filter(|dev| !self.dismissed_devices.contains(&dev.id))
            .filter_map(|dev| {
                let plan = self.detected_device_scans.get(&dev.id)?;
                Some(DetectedDevicePrompt {
                    device: dev,
                    new_count: plan.new_files.len(),
                    already_imported_count: plan.already_imported.len(),
                    ignored_count: plan.ignored_models.len(),
                })
            })
            .collect();
        project_banners(ProjectionInput {
            active_imports: &self.active_imports,
            edgetx_copying: self.edgetx_saving,
            detected_devices: &visible_devices,
            store: &self.notifications,
            on_import_chooser: self.is_on_import_chooser(),
            import_start_busy: self.import_action_busy(),
        })
    }

    /// Dispatch a button or dismiss action triggered from a top notification banner.
    pub fn handle_notification_action(&mut self, action: NotificationAction) {
        match action {
            NotificationAction::OpenImports => self.open_import(),
            NotificationAction::StopImport(id) => self.stop_import(id),
            NotificationAction::ImportFromDevice { device_id } => {
                if self.import_action_busy() {
                    return;
                }
                let Some(files) = self
                    .detected_devices
                    .get(&device_id)
                    .map(|dev| dev.log_files.clone())
                else {
                    return;
                };
                self.dismissed_devices.insert(device_id);
                // Pass all device log files with `include_already_imported = false`:
                // Phase 2 skips already-imported / ignored files via metadata (0 USB
                // bytes read) while recording accurate skipped warnings on the row.
                self.start_edgetx_from_paths(files, false);
            }
            NotificationAction::ReviewDeviceFiles { device_id } => {
                let Some(files) = self
                    .detected_devices
                    .get(&device_id)
                    .map(|dev| dev.log_files.clone())
                else {
                    return;
                };
                let cached_scan = self.detected_device_scans.get(&device_id).cloned();
                self.dismissed_devices.insert(device_id);
                self.route = Route::Import;
                self.go_step(ImportStep::EdgeTx);
                self.edgetx_files.clear();
                self.edgetx_include_already_imported = false;
                if let Some(plan) = cached_scan {
                    // Use the device's already-computed scan plan immediately so
                    // the form renders without flashing "Checking…".
                    self.edgetx_scan_gen += 1;
                    self.edgetx_files = files;
                    self.edgetx_scan = plan;
                    self.edgetx_scanning = false;
                } else {
                    self.add_edgetx_paths(&files);
                }
            }
            NotificationAction::DismissDevice { device_id } => {
                self.dismissed_devices.insert(device_id);
            }
            NotificationAction::DismissNotification(id) => {
                self.notifications.dismiss(id);
            }
        }
    }

    fn is_on_import_chooser(&self) -> bool {
        self.route == Route::Import && self.import_step == ImportStep::Chooser
    }

    /// Start the dashboard fetch unless it already ran or is running.
    pub fn ensure_dashboard_started(&mut self) {
        if self.route == Route::Dashboard && matches!(self.dashboard, DashboardLoad::Idle) {
            self.refresh_dashboard();
        }
    }

    /// (Re)fetch everything the dashboard screen shows from the local db.
    /// Keeps existing `Ready` data visible until the new snapshot lands so
    /// background refreshes never flash a loading placeholder.
    pub fn refresh_dashboard(&mut self) {
        let db_path = self.config.db_path.clone();
        let preferred_date = self.dashboard_activity.selected_date;
        if !matches!(self.dashboard, DashboardLoad::Ready(_)) {
            self.dashboard = DashboardLoad::Loading;
        }
        self.dashboard_latest.request((), move |_| {
            // Fresh connection per request (WAL: reads never block a writer);
            // migrations ran once at startup, so no migration work here.
            let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
            let stats = stats::dashboard_stats(&mut conn).map_err(|err| err.to_string())?;
            let activity = stats::flight_activity(&mut conn).map_err(|err| err.to_string())?;
            let target_date = preferred_date
                .filter(|date| activity.days.contains_key(date))
                .or(activity.latest_active_date);
            let initial_day_flights = match target_date {
                Some(date) => {
                    let day_flights = flights::find_by_local_date(&mut conn, date)
                        .map_err(|err| err.to_string())?;
                    Some((date, day_flights))
                }
                None => None,
            };
            Ok(DashboardData { stats, activity, initial_day_flights })
        });
    }

    /// Apply a finished dashboard fetch and synchronize the selected year/day defaults.
    fn apply_dashboard(&mut self, result: Result<DashboardData, String>) -> bool {
        match result {
            Ok(data) => {
                let years = &data.activity.available_years;
                let max_offset = years.len().saturating_sub(MAX_VISIBLE_ACTIVITY_YEARS);
                self.dashboard_activity.year_page_offset =
                    self.dashboard_activity.year_page_offset.min(max_offset);

                if let Some((date, day_flights)) = &data.initial_day_flights {
                    let keep_existing_year = self
                        .dashboard_activity
                        .selected_year
                        .is_some_and(|y| years.contains(&y) && y == date.year());
                    if !keep_existing_year {
                        self.dashboard_activity.selected_year = Some(date.year());
                        self.dashboard_activity.year_page_offset = 0;
                    }
                    self.dashboard_activity.selected_date = Some(*date);
                    self.dashboard_day_flights =
                        DayFlightsLoad::Ready(*date, day_flights.clone());
                } else {
                    let fallback_year = years
                        .first()
                        .copied()
                        .unwrap_or_else(|| Local::now().year());
                    self.dashboard_activity.selected_year = Some(fallback_year);
                    self.dashboard_activity.selected_date = None;
                    self.dashboard_day_flights = DayFlightsLoad::Idle;
                }

                self.dashboard = DashboardLoad::Ready(data);
            }
            Err(err) => {
                self.dashboard = DashboardLoad::Error(err);
            }
        }
        true
    }

    /// Select a local calendar date in the dashboard heatmap and load its flights.
    pub fn select_activity_day(&mut self, date: NaiveDate) {
        self.dashboard_activity.selected_date = Some(date);
        self.dashboard_activity.selected_year = Some(date.year());
        self.refresh_day_flights(date);
    }

    /// Switch the dashboard heatmap to `year` and auto-select the most recent active day in it.
    pub fn select_activity_year(&mut self, year: i32) {
        self.dashboard_activity.selected_year = Some(year);
        self.dashboard_activity.hover_date = None;
        let latest_in_year = match &self.dashboard {
            DashboardLoad::Ready(data) => data.activity.latest_active_date_in_year(year),
            _ => None,
        };
        if let Some(date) = latest_in_year {
            self.select_activity_day(date);
        } else {
            self.dashboard_activity.selected_date = None;
            self.dashboard_day_flights = DayFlightsLoad::Idle;
        }
    }

    /// Jump back to the globally most recent active day and its year.
    pub fn select_latest_activity_day(&mut self) {
        let latest = match &self.dashboard {
            DashboardLoad::Ready(data) => data.activity.latest_active_date,
            _ => None,
        };
        if let Some(date) = latest {
            self.dashboard_activity.year_page_offset = 0;
            self.dashboard_activity.hover_date = None;
            self.select_activity_day(date);
        }
    }

    /// Page the capped year-pill window older (`+1`) or newer (`-1`).
    pub fn page_activity_years(&mut self, delta: isize) {
        let year_count = match &self.dashboard {
            DashboardLoad::Ready(data) => data.activity.available_years.len(),
            _ => 0,
        };
        let max_offset = year_count.saturating_sub(MAX_VISIBLE_ACTIVITY_YEARS);
        let next = if delta < 0 {
            self.dashboard_activity
                .year_page_offset
                .saturating_sub(delta.unsigned_abs())
        } else {
            self.dashboard_activity
                .year_page_offset
                .saturating_add(delta as usize)
        };
        self.dashboard_activity.year_page_offset = next.min(max_offset);
    }

    /// Fetch the flights for a single local calendar day into [`State::dashboard_day_flights`].
    /// Keeps existing `Ready` rows visible until the new day lands so clicking cells or
    /// switching years never flashes a loading placeholder.
    pub fn refresh_day_flights(&mut self, date: NaiveDate) {
        let db_path = self.config.db_path.clone();
        if !matches!(self.dashboard_day_flights, DayFlightsLoad::Ready(_, _)) {
            self.dashboard_day_flights = DayFlightsLoad::Loading(date);
        }
        self.dashboard_day_flights_latest.request(date, move |day| {
            let outcome = (|| -> Result<Vec<flights::Flight>, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                flights::find_by_local_date(&mut conn, day).map_err(|err| err.to_string())
            })();
            (day, outcome)
        });
    }

    fn apply_day_flights(
        &mut self,
        (date, result): (NaiveDate, Result<Vec<flights::Flight>, String>),
    ) -> bool {
        if self.dashboard_activity.selected_date != Some(date) {
            return false;
        }
        self.dashboard_day_flights = match result {
            Ok(day_flights) => DayFlightsLoad::Ready(date, day_flights),
            Err(err) => DayFlightsLoad::Error(err),
        };
        true
    }

    // -- Navigation helpers --------------------------------------------------

    /// Navigate to a top-level route (from the sidebar), clearing back history.
    pub fn navigate_top_level(&mut self, target: Route) {
        self.nav_history.clear();
        self.route_return = Route::Dashboard;
        self.close_transient_overlays();
        self.route = target;
        match target {
            Route::Dashboard => self.ensure_dashboard_started(),
            Route::Flights => self.refresh_flights_list(),
            _ => {}
        }
    }

    fn close_transient_overlays(&mut self) {
        self.flights_model_menu_open = false;
        self.flight_model_menu_open = false;
        self.model_settings_open = false;
        self.flight_settings_open = false;
        self.model_delete_target_menu_open = false;
        self.model_photo_lightbox_id = None;
        self.model_photo_lightbox_image = None;
        self.settings_preset_menu_open = false;
        self.settings_font_menu_open = false;
        self.settings_color_picker = None;
    }

    fn push_history(&mut self, from: Route) {
        if self.nav_history.last().copied() != Some(from) {
            self.nav_history.push(from);
        }
        self.route_return = self.nav_history.last().copied().unwrap_or(Route::Dashboard);
    }

    fn pop_history(&mut self) -> Route {
        let target = self.nav_history.pop().unwrap_or(Route::Dashboard);
        self.route_return = self.nav_history.last().copied().unwrap_or(Route::Dashboard);
        target
    }

    /// Re-trigger a background refresh when returning to a screen whose data may
    /// have changed (e.g. a renamed model or merged flight).
    fn navigate_to_restored(&mut self, target: Route) {
        self.route = target;
        match target {
            Route::Dashboard => self.ensure_dashboard_started(),
            Route::Flights => self.refresh_flights_list(),
            Route::ModelDetail(id) => self.refresh_model_detail(id),
            Route::FlightDetail(id) => self.refresh_flight_detail(id),
            Route::Import => {
                self.refresh_history();
                self.refresh_import_rules();
            }
            _ => {}
        }
    }

    // -- Flights list screen -------------------------------------------------

    /// Open the "View All Flights" screen and fetch the current page + model options.
    pub fn open_flights(&mut self) {
        if self.route != Route::Flights {
            let prev = self.route;
            self.push_history(prev);
        }
        self.flights_model_menu_open = false;
        self.route = Route::Flights;
        self.refresh_flights_list();
    }

    /// True when any search text or model filter is active on the Flights list.
    pub fn flights_has_filters(&self) -> bool {
        !self.flights_search.text.trim().is_empty() || self.flights_model_filter.is_some()
    }

    /// Update the model filter on the Flights list (resets pagination to page 1).
    pub fn set_flights_model_filter(&mut self, model_id: Option<i64>) {
        self.flights_model_menu_open = false;
        if self.flights_model_filter == model_id {
            return;
        }
        self.flights_model_filter = model_id;
        self.flights_page = 1;
        self.refresh_flights_list();
    }

    /// Toggle or switch the sort column on the Flights list (resets pagination to page 1).
    pub fn toggle_flights_sort(&mut self, column: flights::FlightSortColumn) {
        if self.flights_sort_by == column {
            self.flights_sort_order = match self.flights_sort_order {
                flights::FlightSortOrder::Asc => flights::FlightSortOrder::Desc,
                flights::FlightSortOrder::Desc => flights::FlightSortOrder::Asc,
            };
        } else {
            self.flights_sort_by = column;
            self.flights_sort_order = flights::FlightSortOrder::Desc;
        }
        self.flights_page = 1;
        self.refresh_flights_list();
    }

    /// Jump to a specific 1-based page of the Flights list.
    pub fn set_flights_page(&mut self, page: i64) {
        let target = page.max(1);
        if self.flights_page == target {
            return;
        }
        self.flights_page = target;
        self.refresh_flights_list();
    }

    /// Reset all filters and return to page 1 on the Flights list.
    pub fn clear_flights_filters(&mut self) {
        self.flights_search.text.clear();
        self.flights_applied_search.clear();
        self.flights_model_filter = None;
        self.flights_model_menu_open = false;
        self.flights_page = 1;
        self.refresh_flights_list();
    }

    /// Ensure the Flights list is fetched when on `Route::Flights`, and react to
    /// live edits in the search input.
    pub fn ensure_flights_list_synced(&mut self) {
        if self.route != Route::Flights {
            return;
        }
        if self.flights_search.text != self.flights_applied_search {
            self.flights_applied_search = self.flights_search.text.clone();
            self.flights_page = 1;
            self.refresh_flights_list();
        } else if matches!(self.flights_list, FlightsListLoad::Idle) {
            self.refresh_flights_list();
        }
    }

    /// (Re)fetch the current page of flights and the alphabetical model filter options.
    /// Keeps existing `Ready` data visible while fetching (`keepPreviousData`).
    pub fn refresh_flights_list(&mut self) {
        let db_path = self.config.db_path.clone();
        if !matches!(self.flights_list, FlightsListLoad::Ready(_)) {
            self.flights_list = FlightsListLoad::Loading;
        }
        let query = flights::FlightListQuery {
            search: self.flights_search.text.clone(),
            model_id: self.flights_model_filter,
            sort_by: self.flights_sort_by,
            sort_order: self.flights_sort_order,
            page: self.flights_page,
            limit: flights::DEFAULT_PAGE_SIZE,
        };
        self.flights_list_latest.request(query, move |query| {
            let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
            let page = flights::find_page(&mut conn, &query).map_err(|err| err.to_string())?;
            let models = models::find_all(&mut conn).map_err(|err| err.to_string())?;
            Ok(FlightsListData { page, models })
        });
    }

    fn refresh_flights_list_if_loaded(&mut self) {
        if !matches!(self.flights_list, FlightsListLoad::Idle) {
            self.refresh_flights_list();
        }
    }

    fn apply_flights_list(&mut self, result: Result<FlightsListData, String>) -> bool {
        match result {
            Ok(data) => {
                self.flights_page = data.page.page;
                self.flights_list = FlightsListLoad::Ready(data);
            }
            Err(err) => {
                self.flights_list = FlightsListLoad::Error(err);
            }
        }
        true
    }

    // -- Model detail screen -------------------------------------------------

    /// Open a model's detail screen and fetch its record, flights, and photos.
    pub fn open_model_detail(&mut self, id: i64) {
        if !matches!(self.route, Route::ModelDetail(_)) {
            let prev = self.route;
            self.push_history(prev);
        }
        self.close_transient_overlays();
        self.route = Route::ModelDetail(id);
        self.reset_model_detail_ui();
        self.refresh_model_detail(id);
    }

    fn reset_model_detail_ui(&mut self) {
        self.model_settings_open = false;
        self.model_rename_editing = false;
        self.model_rename_error = None;
        self.model_delete_open = false;
        self.model_delete_mode = ModelDeleteMode::Transfer;
        self.model_delete_target_id = None;
        self.model_delete_target_menu_open = false;
        self.model_delete_transfer_aliases = true;
        self.model_delete_ignore_aliases = true;
        self.model_delete_error = None;
        self.model_alias_adding = false;
        self.model_alias_input.text.clear();
        self.model_alias_error = None;
        self.model_photo_error = None;
        self.model_photo_hover = false;
        self.model_photo_pending_delete = None;
        self.model_photo_lightbox_id = None;
        self.model_photo_lightbox_image = None;
    }

    /// Open the slide-over Model Settings drawer and sync the display-name draft.
    pub fn open_model_settings(&mut self) {
        if let ModelDetailLoad::Ready(data) = &self.model_detail {
            self.model_rename_input = TextEdit::new(&data.model.name);
        }
        self.model_settings_open = true;
        self.model_rename_error = None;
        self.model_delete_open = false;
        self.model_delete_target_menu_open = false;
        self.model_delete_error = None;
        self.model_alias_error = None;
        self.model_photo_pending_delete = None;
    }

    /// Close the slide-over Model Settings drawer and disarm sub-flows.
    pub fn close_model_settings(&mut self) {
        self.model_settings_open = false;
        self.model_delete_open = false;
        self.model_delete_target_menu_open = false;
        self.model_delete_error = None;
        self.model_photo_pending_delete = None;
        self.model_rename_error = None;
        self.model_alias_error = None;
    }

    /// Return from the model detail screen to the previous route.
    pub fn model_detail_back(&mut self) {
        self.reset_model_detail_ui();
        let target = self.pop_history();
        let target = if matches!(target, Route::ModelDetail(_)) {
            Route::Dashboard
        } else {
            target
        };
        self.navigate_to_restored(target);
    }

    /// (Re)fetch the model record, its flights, its photos, and other models from the local db.
    pub fn refresh_model_detail(&mut self, id: i64) {
        let db_path = self.config.db_path.clone();
        let keep_visible = matches!(
            &self.model_detail,
            ModelDetailLoad::Ready(data) if data.model.id == id
        );
        if !keep_visible {
            self.model_detail = ModelDetailLoad::Loading(id);
        }
        self.model_detail_latest.request(id, move |model_id| {
            let outcome = (|| -> Result<ModelDetailSnapshot, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                let Some(model) =
                    models::find_by_id(&mut conn, model_id).map_err(|err| err.to_string())?
                else {
                    return Err(format!("Model {model_id} not found"));
                };
                let flights =
                    flights::find_by_model(&mut conn, model_id).map_err(|err| err.to_string())?;
                let photos =
                    models::find_photos(&mut conn, model_id).map_err(|err| err.to_string())?;
                let other_models = models::find_all(&mut conn)
                    .map_err(|err| err.to_string())?
                    .into_iter()
                    .filter(|m| m.id != model_id)
                    .collect();
                let aliases = import_rules::list_for_model(&mut conn, model_id)
                    .map_err(|err| err.to_string())?;
                Ok(ModelDetailSnapshot { model, flights, photos, other_models, aliases })
            })();
            (model_id, outcome)
        });
    }

    /// Enter inline rename mode for the currently displayed model.
    pub fn start_model_rename(&mut self) {
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        self.model_delete_open = false;
        self.model_delete_target_menu_open = false;
        self.model_rename_input = TextEdit::new(&data.model.name);
        self.model_rename_editing = true;
        self.model_rename_error = None;
    }

    /// Exit inline rename mode without saving.
    pub fn cancel_model_rename(&mut self) {
        self.model_rename_editing = false;
        self.model_rename_error = None;
    }

    /// True when the rename input is non-empty, changed, and not currently saving.
    pub fn model_rename_can_submit(&self) -> bool {
        if self.model_rename_busy {
            return false;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return false;
        };
        let trimmed = self.model_rename_input.text.trim();
        !trimmed.is_empty() && trimmed != data.model.name
    }

    /// Persist the model's new name (background), checking normalized-name uniqueness.
    pub fn submit_model_rename(&mut self) {
        if self.model_rename_busy {
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let model_id = data.model.id;
        let new_name = self.model_rename_input.text.trim().to_owned();
        if new_name.is_empty() {
            self.model_rename_error = Some("Model name cannot be empty".to_owned());
            return;
        }
        if new_name == data.model.name {
            self.model_rename_editing = false;
            self.model_rename_error = None;
            return;
        }
        let db_path = self.config.db_path.clone();
        self.model_rename_busy = true;
        self.model_rename_error = None;
        self.model_rename_latest.request((model_id, new_name), move |(id, name)| {
            let outcome = (|| -> Result<models::Model, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                models::rename(&mut conn, id, &name).map_err(|err| err.to_string())
            })();
            (id, outcome)
        });
    }

    /// Toggle the inline Delete Model confirmation panel, selecting a safe default
    /// flight-handling option (transfer if another model exists, else delete flights).
    pub fn toggle_model_delete_panel(&mut self) {
        if self.model_delete_open {
            self.cancel_model_delete();
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        self.model_rename_editing = false;
        self.model_delete_open = true;
        self.model_delete_error = None;
        self.model_delete_target_menu_open = false;
        self.model_delete_transfer_aliases = true;
        self.model_delete_ignore_aliases = true;
        if let Some(first_other) = data.other_models.first() {
            self.model_delete_mode = ModelDeleteMode::Transfer;
            if self
                .model_delete_target_id
                .is_none_or(|id| !data.other_models.iter().any(|m| m.id == id))
            {
                self.model_delete_target_id = Some(first_other.id);
            }
        } else {
            self.model_delete_mode = ModelDeleteMode::DeleteFlights;
            self.model_delete_target_id = None;
        }
    }

    pub fn cancel_model_delete(&mut self) {
        self.model_delete_open = false;
        self.model_delete_target_menu_open = false;
        self.model_delete_error = None;
    }

    pub fn set_model_delete_mode(&mut self, mode: ModelDeleteMode) {
        self.model_delete_mode = mode;
        self.model_delete_target_menu_open = false;
        self.model_delete_error = None;
        if mode == ModelDeleteMode::Transfer
            && self.model_delete_target_id.is_none()
            && let ModelDetailLoad::Ready(data) = &self.model_detail
        {
            self.model_delete_target_id = data.other_models.first().map(|m| m.id);
        }
    }

    pub fn set_model_delete_target(&mut self, target_id: i64) {
        self.model_delete_target_id = Some(target_id);
        self.model_delete_mode = ModelDeleteMode::Transfer;
        self.model_delete_target_menu_open = false;
        self.model_delete_error = None;
    }

    /// True when the Delete Model confirmation button can be submitted.
    pub fn model_delete_can_submit(&self) -> bool {
        if self.model_delete_busy {
            return false;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return false;
        };
        if data.flights.is_empty() {
            return true;
        }
        match self.model_delete_mode {
            ModelDeleteMode::DeleteFlights => true,
            ModelDeleteMode::Transfer => self
                .model_delete_target_id
                .is_some_and(|tid| data.other_models.iter().any(|m| m.id == tid)),
        }
    }

    /// Delete the currently displayed model (either transferring its flights to another
    /// model or deleting them along with the model) and remove its photo files on disk.
    pub fn submit_model_delete(&mut self) {
        if !self.model_delete_can_submit() {
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let model_id = data.model.id;
        let action = if data.flights.is_empty() || self.model_delete_mode == ModelDeleteMode::DeleteFlights {
            models::DeleteModelFlightsAction::DeleteFlights {
                ignore_aliases: self.model_delete_ignore_aliases,
            }
        } else {
            let Some(target_id) = self.model_delete_target_id else {
                self.model_delete_error = Some("Select a model to transfer flights to".to_owned());
                return;
            };
            models::DeleteModelFlightsAction::TransferTo {
                target_model_id: target_id,
                transfer_aliases: self.model_delete_transfer_aliases,
            }
        };

        let db_path = self.config.db_path.clone();
        let photos_dir = self.config.model_photos_dir();
        self.model_delete_busy = true;
        self.model_delete_target_menu_open = false;
        self.model_delete_error = None;
        self.model_delete_latest.request((model_id, action), move |(id, act)| {
            let outcome = (|| -> Result<(), String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                let removed_photos = models::delete(&mut conn, id, act).map_err(|err| err.to_string())?;
                for filename in removed_photos {
                    models::remove_photo_file(&photos_dir, &filename);
                }
                Ok(())
            })();
            (id, act, outcome)
        });
    }

    /// Open the inline "+ Add alias" input on Model Detail.
    pub fn start_add_model_alias(&mut self) {
        self.model_alias_adding = true;
        self.model_alias_input = TextEdit::default();
        self.model_alias_error = None;
    }

    /// Close the inline "+ Add alias" input without saving.
    pub fn cancel_add_model_alias(&mut self) {
        self.model_alias_adding = false;
        self.model_alias_input.text.clear();
        self.model_alias_error = None;
    }

    /// True when the "+ Add alias" input is non-empty and not busy.
    pub fn model_alias_can_submit(&self) -> bool {
        !self.model_alias_busy && !self.model_alias_input.text.trim().is_empty()
    }

    /// Persist a new manual import alias for the currently displayed model.
    pub fn submit_add_model_alias(&mut self) {
        if self.model_alias_busy {
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let model_id = data.model.id;
        let source_name = self.model_alias_input.text.trim().to_owned();
        if source_name.is_empty() {
            self.model_alias_error = Some("Alias name cannot be empty".to_owned());
            return;
        }
        let db_path = self.config.db_path.clone();
        self.model_alias_busy = true;
        self.model_alias_error = None;
        self.model_alias_add_latest
            .request((model_id, source_name), move |(id, name)| {
                let outcome = (|| -> Result<import_rules::ModelImportRule, String> {
                    let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                    import_rules::add_alias(&mut conn, id, &name).map_err(|err| err.to_string())
                })();
                (id, outcome)
            });
    }

    /// Remove an import alias chip from the currently displayed model.
    pub fn remove_model_alias(&mut self, rule_id: i64) {
        if self.model_alias_busy {
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let model_id = data.model.id;
        let db_path = self.config.db_path.clone();
        self.model_alias_busy = true;
        self.model_alias_error = None;
        self.model_alias_remove_latest
            .request((model_id, rule_id), move |(mid, rid)| {
                let outcome = (|| -> Result<(), String> {
                    let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                    import_rules::remove_rule(&mut conn, rid).map_err(|err| err.to_string())
                })();
                (mid, rid, outcome)
            });
    }

    /// Upload one or more photo files for the currently displayed model.
    pub fn upload_model_photos(&mut self, paths: Vec<PathBuf>) {
        if self.model_photo_busy || paths.is_empty() {
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let model_id = data.model.id;
        let db_path = self.config.db_path.clone();
        let photos_dir = self.config.model_photos_dir();
        self.model_photo_busy = true;
        self.model_photo_error = None;
        self.model_photo_hover = false;
        self.model_photo_upload_latest.request((model_id, paths), move |(id, files)| {
            let outcome = (|| -> Result<Vec<models::ModelPhoto>, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                models::upload_photos(&mut conn, &photos_dir, id, &files)
                    .map_err(|err| err.to_string())
            })();
            (id, outcome)
        });
    }

    /// Arm or disarm two-step inline removal confirmation for one model photo.
    pub fn toggle_model_photo_delete_confirm(&mut self, photo_id: i64) {
        self.model_photo_pending_delete = if self.model_photo_pending_delete == Some(photo_id) {
            None
        } else {
            Some(photo_id)
        };
    }

    /// Mark `photo_id` as the explicit cover photo for the currently displayed model.
    pub fn set_model_cover_photo(&mut self, photo_id: i64) {
        if self.model_photo_busy {
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let model_id = data.model.id;
        let db_path = self.config.db_path.clone();
        self.model_photo_busy = true;
        self.model_photo_error = None;
        self.model_photo_pending_delete = None;
        self.model_photo_cover_latest
            .request((model_id, photo_id), move |(mid, pid)| {
                let outcome = (|| -> Result<(), String> {
                    let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                    models::set_cover_photo(&mut conn, mid, pid).map_err(|err| err.to_string())
                })();
                (mid, pid, outcome)
            });
    }

    /// Permanently delete a single uploaded photo from DB and disk.
    pub fn delete_model_photo(&mut self, photo_id: i64) {
        if self.model_photo_busy {
            return;
        }
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let model_id = data.model.id;
        let db_path = self.config.db_path.clone();
        let photos_dir = self.config.model_photos_dir();
        self.model_photo_busy = true;
        self.model_photo_error = None;
        self.model_photo_pending_delete = None;
        self.model_photo_delete_latest.request((model_id, photo_id), move |(mid, pid)| {
            let outcome = (|| -> Result<(), String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                models::delete_photo(&mut conn, &photos_dir, pid).map_err(|err| err.to_string())
            })();
            (mid, pid, outcome)
        });
    }

    /// Open a full-size photo preview overlay for `photo_id`.
    pub fn open_photo_lightbox(&mut self, photo_id: i64) {
        let ModelDetailLoad::Ready(data) = &self.model_detail else {
            return;
        };
        let Some(item) = data.photos.iter().find(|p| p.photo.id == photo_id) else {
            return;
        };
        let img = self.image_cache.file_scaled(&item.path, 960.0, 2.0);
        self.model_photo_lightbox_id = Some(photo_id);
        self.model_photo_lightbox_image = Some(img);
    }

    /// Close the photo lightbox overlay.
    pub fn close_photo_lightbox(&mut self) {
        self.model_photo_lightbox_id = None;
        self.model_photo_lightbox_image = None;
        self.model_photo_pending_delete = None;
    }

    /// Step to the previous (`-1`) or next (`+1`) photo in the lightbox.
    pub fn step_photo_lightbox(&mut self, delta: isize) {
        let Some(current_id) = self.model_photo_lightbox_id else {
            return;
        };
        let next_id = {
            let ModelDetailLoad::Ready(data) = &self.model_detail else {
                return;
            };
            if data.photos.len() < 2 {
                return;
            }
            let Some(idx) = data.photos.iter().position(|p| p.photo.id == current_id) else {
                return;
            };
            let len = data.photos.len() as isize;
            let next_idx = ((idx as isize + delta).rem_euclid(len)) as usize;
            data.photos[next_idx].photo.id
        };
        self.open_photo_lightbox(next_id);
    }

    fn apply_model_detail(
        &mut self,
        (id, result): (i64, Result<ModelDetailSnapshot, String>),
    ) -> bool {
        if self.route != Route::ModelDetail(id) {
            return false;
        }
        match result {
            Ok(snapshot) => {
                let photos_dir = self.config.model_photos_dir();
                let cover_image = snapshot.photos.first().and_then(|cover| {
                    let path = photos_dir.join(&cover.filename);
                    path.exists()
                        .then(|| self.image_cache.file_scaled(&path, 1024.0, 2.0))
                });
                let photos = snapshot
                    .photos
                    .into_iter()
                    .map(|photo| {
                        let path = photos_dir.join(&photo.filename);
                        let image = path
                            .exists()
                            .then(|| self.image_cache.file_scaled(&path, 360.0, 2.0));
                        ModelPhotoItem { photo, path, image }
                    })
                    .collect();
                if self
                    .model_delete_target_id
                    .is_some_and(|tid| !snapshot.other_models.iter().any(|m| m.id == tid))
                {
                    self.model_delete_target_id = snapshot.other_models.first().map(|m| m.id);
                }
                if !self.model_settings_open {
                    self.model_rename_input = TextEdit::new(&snapshot.model.name);
                }
                self.model_detail = ModelDetailLoad::Ready(ModelDetailData {
                    model: snapshot.model,
                    flights: snapshot.flights,
                    photos,
                    cover_image,
                    other_models: snapshot.other_models,
                    aliases: snapshot.aliases,
                });
            }
            Err(err) => {
                self.model_detail = ModelDetailLoad::Error(err);
            }
        }
        true
    }

    fn apply_model_rename(&mut self, (id, result): (i64, Result<models::Model, String>)) -> bool {
        self.model_rename_busy = false;
        match result {
            Ok(updated) => {
                self.model_rename_editing = false;
                self.model_rename_input = TextEdit::new(&updated.name);
                self.model_rename_error = None;
                if let ModelDetailLoad::Ready(data) = &mut self.model_detail
                    && data.model.id == id
                {
                    data.model = updated.clone();
                    for flight in &mut data.flights {
                        flight.model.name = updated.name.clone();
                    }
                }
                self.refresh_dashboard();
                self.refresh_flights_list_if_loaded();
            }
            Err(err) => {
                if self.route == Route::ModelDetail(id) {
                    self.model_rename_error = Some(err);
                }
            }
        }
        true
    }

    fn apply_model_delete(
        &mut self,
        (id, action, result): (i64, models::DeleteModelFlightsAction, Result<(), String>),
    ) -> bool {
        self.model_delete_busy = false;
        match result {
            Ok(()) => {
                self.reset_model_detail_ui();
                self.model_detail = ModelDetailLoad::Idle;
                if self.flights_model_filter == Some(id) {
                    self.flights_model_filter = None;
                }
                self.refresh_dashboard();
                self.refresh_flights_list_if_loaded();

                if self.route == Route::ModelDetail(id) {
                    let deleted_flights = matches!(
                        action,
                        models::DeleteModelFlightsAction::DeleteFlights { .. }
                    );
                    let mut target = Route::Dashboard;
                    while let Some(prev) = self.nav_history.pop() {
                        if prev == Route::ModelDetail(id) {
                            continue;
                        }
                        if deleted_flights && matches!(prev, Route::FlightDetail(_)) {
                            continue;
                        }
                        target = prev;
                        break;
                    }
                    self.route_return = self.nav_history.last().copied().unwrap_or(Route::Dashboard);
                    self.navigate_to_restored(target);
                }
            }
            Err(err) => {
                if self.route == Route::ModelDetail(id) {
                    self.model_delete_error = Some(err);
                }
            }
        }
        true
    }

    fn apply_model_alias_add(
        &mut self,
        (model_id, result): (i64, Result<import_rules::ModelImportRule, String>),
    ) -> bool {
        self.model_alias_busy = false;
        match result {
            Ok(_) => {
                self.model_alias_adding = false;
                self.model_alias_input.text.clear();
                self.model_alias_error = None;
                if self.route == Route::ModelDetail(model_id) {
                    self.refresh_model_detail(model_id);
                }
            }
            Err(err) => {
                if self.route == Route::ModelDetail(model_id) {
                    self.model_alias_error = Some(err);
                }
            }
        }
        true
    }

    fn apply_model_alias_remove(
        &mut self,
        (model_id, _rule_id, result): (i64, i64, Result<(), String>),
    ) -> bool {
        self.model_alias_busy = false;
        match result {
            Ok(()) => {
                self.model_alias_error = None;
                if self.route == Route::ModelDetail(model_id) {
                    self.refresh_model_detail(model_id);
                }
            }
            Err(err) => {
                if self.route == Route::ModelDetail(model_id) {
                    self.model_alias_error = Some(err);
                }
            }
        }
        true
    }

    fn apply_model_photo_upload(
        &mut self,
        (model_id, result): (i64, Result<Vec<models::ModelPhoto>, String>),
    ) -> bool {
        self.model_photo_busy = false;
        match result {
            Ok(_) => {
                self.model_photo_error = None;
                if self.route == Route::ModelDetail(model_id) {
                    self.refresh_model_detail(model_id);
                }
            }
            Err(err) => {
                if self.route == Route::ModelDetail(model_id) {
                    self.model_photo_error = Some(err);
                }
            }
        }
        true
    }

    fn apply_model_photo_cover(
        &mut self,
        (model_id, _photo_id, result): (i64, i64, Result<(), String>),
    ) -> bool {
        self.model_photo_busy = false;
        match result {
            Ok(()) => {
                self.model_photo_error = None;
                if self.route == Route::ModelDetail(model_id) {
                    self.refresh_model_detail(model_id);
                }
            }
            Err(err) => {
                if self.route == Route::ModelDetail(model_id) {
                    self.model_photo_error = Some(err);
                }
            }
        }
        true
    }

    fn apply_model_photo_delete(
        &mut self,
        (model_id, photo_id, result): (i64, i64, Result<(), String>),
    ) -> bool {
        self.model_photo_busy = false;
        if self.model_photo_pending_delete == Some(photo_id) {
            self.model_photo_pending_delete = None;
        }
        if self.model_photo_lightbox_id == Some(photo_id) {
            self.close_photo_lightbox();
        }
        match result {
            Ok(()) => {
                self.model_photo_error = None;
                if self.route == Route::ModelDetail(model_id) {
                    self.refresh_model_detail(model_id);
                }
            }
            Err(err) => {
                if self.route == Route::ModelDetail(model_id) {
                    self.model_photo_error = Some(err);
                }
            }
        }
        true
    }

    // -- Flight detail screen ------------------------------------------------

    /// Open a flight's detail screen and fetch its record, telemetry, merge
    /// suggestion, cover photo, and model options from the local db.
    pub fn open_flight_detail(&mut self, id: i64) {
        if !matches!(self.route, Route::FlightDetail(_)) {
            let prev = self.route;
            self.push_history(prev);
        }
        self.close_transient_overlays();
        self.route = Route::FlightDetail(id);
        self.flight_settings_open = false;
        self.confirm_merge = false;
        self.merge_error = None;
        self.flight_reassign_error = None;
        self.flight_chart.reset();
        self.refresh_flight_detail(id);
    }

    /// Open the slide-over Flight Settings drawer and initialize the model draft.
    pub fn open_flight_settings(&mut self) {
        if let FlightDetailLoad::Ready(data) = &self.flight_detail {
            self.flight_reassign_target_id = Some(data.flight.model_id);
        }
        self.flight_settings_open = true;
        self.flight_model_menu_open = false;
        self.confirm_merge = false;
        self.merge_error = None;
        self.flight_reassign_error = None;
    }

    /// Close the slide-over Flight Settings drawer.
    pub fn close_flight_settings(&mut self) {
        self.flight_settings_open = false;
        self.flight_model_menu_open = false;
        self.confirm_merge = false;
    }

    /// Select a draft target model inside the Flight Settings dropdown (saved on Save).
    pub fn set_flight_reassign_target(&mut self, target_model_id: i64) {
        self.flight_reassign_target_id = Some(target_model_id);
        self.flight_model_menu_open = false;
        self.flight_reassign_error = None;
    }

    /// True when a different target model is selected in Flight Settings and no save is in flight.
    pub fn flight_reassign_can_submit(&self) -> bool {
        if self.flight_reassign_busy {
            return false;
        }
        let FlightDetailLoad::Ready(data) = &self.flight_detail else {
            return false;
        };
        self.flight_reassign_target_id
            .is_some_and(|tid| tid != data.flight.model_id)
    }

    /// Persist the draft model selected inside Flight Settings.
    pub fn submit_flight_reassign(&mut self) {
        if let Some(target_id) = self.flight_reassign_target_id {
            self.reassign_flight_model(target_id);
        }
    }

    /// Return from the flight detail screen to the previous route.
    pub fn flight_detail_back(&mut self) {
        self.flight_settings_open = false;
        self.confirm_merge = false;
        self.merge_error = None;
        self.flight_model_menu_open = false;
        self.flight_reassign_error = None;
        let target = self.pop_history();
        let target = if matches!(target, Route::FlightDetail(_)) {
            Route::Dashboard
        } else {
            target
        };
        self.navigate_to_restored(target);
    }

    /// (Re)fetch the flight detail, chronological flight number, cover photo,
    /// telemetry points, continuation merge suggestion, and available models.
    pub fn refresh_flight_detail(&mut self, id: i64) {
        let db_path = self.config.db_path.clone();
        let keep_visible = matches!(
            &self.flight_detail,
            FlightDetailLoad::Ready(data) if data.flight.id == id
        );
        if !keep_visible {
            self.flight_detail = FlightDetailLoad::Loading(id);
        }
        self.flight_detail_latest.request(id, move |flight_id| {
            let outcome = (|| -> Result<FlightDetailSnapshot, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                let Some((flight, telemetry)) =
                    flights::find_detail(&mut conn, flight_id).map_err(|err| err.to_string())?
                else {
                    return Err(format!("Flight {flight_id} not found"));
                };
                let flight_number = flights::flight_number_for_model(
                    &mut conn,
                    flight.model_id,
                    flight.id,
                    flight.date,
                )
                .map_err(|err| err.to_string())?;
                let cover_photo = models::find_cover_photo(&mut conn, flight.model_id)
                    .map_err(|err| err.to_string())?;
                let merge_into_id = flights::merge_suggestion(&mut conn, flight_id)
                    .map_err(|err| err.to_string())?;
                let models = models::find_all(&mut conn).map_err(|err| err.to_string())?;
                Ok(FlightDetailSnapshot {
                    flight,
                    flight_number,
                    telemetry: Arc::new(telemetry),
                    merge_into_id,
                    models,
                    cover_photo,
                })
            })();
            (flight_id, outcome)
        });
    }

    /// Reassign the currently displayed flight to `target_model_id` (background).
    pub fn reassign_flight_model(&mut self, target_model_id: i64) {
        self.flight_model_menu_open = false;
        if self.flight_reassign_busy {
            return;
        }
        let FlightDetailLoad::Ready(data) = &self.flight_detail else {
            return;
        };
        if data.flight.model_id == target_model_id {
            return;
        }
        let flight_id = data.flight.id;
        let db_path = self.config.db_path.clone();
        self.flight_reassign_busy = true;
        self.flight_reassign_error = None;
        self.confirm_merge = false;
        self.flight_reassign_latest
            .request((flight_id, target_model_id), move |(fid, mid)| {
                let outcome = (|| -> Result<(), String> {
                    let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                    flights::reassign_model(&mut conn, fid, mid).map_err(|err| err.to_string())
                })();
                (fid, outcome)
            });
    }

    /// Merge the currently displayed flight into its suggested previous continuation
    /// flight (background). On success, navigates to the surviving flight and refreshes
    /// the dashboard.
    pub fn merge_with_previous(&mut self) {
        if self.merge_busy {
            return;
        }
        let FlightDetailLoad::Ready(data) = &self.flight_detail else {
            return;
        };
        let Some(prev_id) = data.merge_into_id else {
            return;
        };
        let current_id = data.flight.id;
        let db_path = self.config.db_path.clone();
        self.merge_busy = true;
        self.confirm_merge = false;
        self.merge_error = None;
        self.flight_merge_latest.request((prev_id, current_id), move |(prev_id, current_id)| {
            let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
            flights::merge_flights(&mut conn, &[prev_id, current_id]).map_err(|err| err.to_string())
        });
    }

    fn apply_flight_detail(
        &mut self,
        (id, result): (i64, Result<FlightDetailSnapshot, String>),
    ) -> bool {
        if self.route != Route::FlightDetail(id) {
            return false;
        }
        let photos_dir = self.config.model_photos_dir();
        self.flight_detail = match result {
            Ok(snapshot) => {
                let cover_image = snapshot.cover_photo.and_then(|cover| {
                    let path = photos_dir.join(&cover.filename);
                    path.exists()
                        .then(|| self.image_cache.file_scaled(&path, 1024.0, 2.0))
                });
                if !self.flight_settings_open || self.flight_reassign_target_id.is_none() {
                    self.flight_reassign_target_id = Some(snapshot.flight.model_id);
                }
                FlightDetailLoad::Ready(FlightDetailData {
                    flight: snapshot.flight,
                    flight_number: snapshot.flight_number,
                    telemetry: snapshot.telemetry,
                    merge_into_id: snapshot.merge_into_id,
                    models: snapshot.models,
                    cover_image,
                })
            }
            Err(err) => FlightDetailLoad::Error(err),
        };
        true
    }

    fn apply_flight_merge(&mut self, result: Result<i64, String>) -> bool {
        self.merge_busy = false;
        self.confirm_merge = false;
        match result {
            Ok(survivor_id) => {
                self.refresh_dashboard();
                self.refresh_flights_list_if_loaded();
                self.open_flight_detail(survivor_id);
            }
            Err(err) => {
                self.merge_error = Some(err);
            }
        }
        true
    }

    fn apply_flight_reassign(&mut self, (flight_id, result): (i64, Result<(), String>)) -> bool {
        self.flight_reassign_busy = false;
        match result {
            Ok(()) => {
                self.flight_reassign_error = None;
                self.refresh_dashboard();
                self.refresh_flights_list_if_loaded();
                if self.route == Route::FlightDetail(flight_id) {
                    self.refresh_flight_detail(flight_id);
                }
            }
            Err(err) => {
                if self.route == Route::FlightDetail(flight_id) {
                    self.flight_reassign_error = Some(err);
                }
            }
        }
        true
    }

    // -- Import screens ------------------------------------------------------

    /// Enter the import screen at the chooser step (the sidebar's "Log flight" CTA)
    /// and fetch the history and import rules.
    pub fn open_import(&mut self) {
        self.close_transient_overlays();
        self.route = Route::Import;
        self.go_step(ImportStep::Chooser);
        self.notifications.clear_by_prefix("import-");
        self.refresh_history();
        self.refresh_import_rules();
    }

    /// The import screen's "← Back": chooser → dashboard (the web's `navigate(-1)`
    /// has no history stack here), any other step → chooser (with a history
    /// refresh — the table may have moved while the form was open).
    pub fn import_back(&mut self) {
        let from_chooser = self.import_step == ImportStep::Chooser;
        self.go_step(ImportStep::Chooser);
        if from_chooser {
            self.route = Route::Dashboard;
        } else {
            self.refresh_history();
            self.refresh_import_rules();
        }
    }

    /// Switch the import step, clearing the per-screen error and the delete confirm.
    fn go_step(&mut self, step: ImportStep) {
        self.import_step = step;
        self.import_error = None;
        self.pending_delete = None;
        self.expanded_warnings = None;
    }

    /// Duration the manual form currently holds: `round(minutes * 60 + seconds)`
    /// (the web's `durationSeconds`), unparseable parts counting as 0.
    pub fn manual_duration_seconds(&self) -> i64 {
        let parse = |text: &str| text.trim().parse::<f64>().unwrap_or(0.0);
        let minutes = parse(&self.manual_minutes.text);
        let seconds = parse(&self.manual_seconds.text);
        (minutes * 60.0 + seconds).round() as i64
    }

    /// The web's `canSubmit`: model + date present and a positive duration.
    pub fn manual_can_submit(&self) -> bool {
        !self.manual_model.text.trim().is_empty()
            && !self.manual_date.text.trim().is_empty()
            && self.manual_duration_seconds() > 0
    }

    /// Save the manual entry form as a flight (background): resolve-or-create the
    /// model by normalized name and insert the flight, mirroring the web's
    /// `POST /api/flights`. On success the screen returns to the chooser and the
    /// dashboard refreshes (the web navigates to the new flight's detail page,
    /// which the desktop does not have yet).
    pub fn submit_manual(&mut self) {
        if self.import_action_busy() || !self.manual_can_submit() {
            return;
        }
        let Some(date) = service::parse_manual_date(&self.manual_date.text) else {
            self.import_error =
                Some("Enter a valid date: YYYY-MM-DD or YYYY-MM-DD HH:MM".to_owned());
            return;
        };
        let config = self.config.clone();
        let model = self.manual_model.text.trim().to_owned();
        let duration = self.manual_duration_seconds();
        self.manual_saving = true;
        self.import_error = None;
        self.import_action.request((), move |_| {
            let outcome = service::create_manual_flight(&config, &model, date, duration)
                .map_err(|err| err.to_string());
            (FormActionKind::Manual, outcome)
        });
    }

    /// Start the EdgeTX import with the chosen files (background): phase 1 creates
    /// the row + empty archive directory immediately (no slow USB copy); phase 2
    /// pre-filters and reads only new files sequentially with live progress + Stop.
    pub fn submit_edgetx(&mut self) {
        if self.edgetx_scanning {
            return;
        }
        let target_count = self.edgetx_selected_import_count();
        if target_count == 0 {
            return;
        }
        let files = self.edgetx_files.clone();
        let include_already = self.edgetx_include_already_imported;
        self.start_edgetx_from_paths(files, include_already);
    }

    /// Number of candidate EdgeTX files that will actually be read on submit.
    pub fn edgetx_selected_import_count(&self) -> usize {
        if self.edgetx_include_already_imported {
            self.edgetx_scan.new_files.len() + self.edgetx_scan.already_imported.len()
        } else {
            self.edgetx_scan.new_files.len()
        }
    }

    /// Toggle whether the EdgeTX drop form also re-checks already-imported files.
    pub fn toggle_edgetx_include_already_imported(&mut self) {
        self.edgetx_include_already_imported = !self.edgetx_include_already_imported;
    }

    /// Kick off an EdgeTX import from an explicit list of CSV paths (used by both
    /// the EdgeTX drop form and the USB storage detection banner).
    pub fn start_edgetx_from_paths(
        &mut self,
        files: Vec<PathBuf>,
        include_already_imported: bool,
    ) {
        if self.import_action_busy() || files.is_empty() {
            return;
        }
        let config = self.config.clone();
        self.import_error = None;
        self.edgetx_saving = true;
        self.edgetx_run_request = Some((files.clone(), include_already_imported));
        self.import_action.request((), move |_| {
            let outcome = service::start_edge_tx_import(&config, &files)
                .map_err(|err| err.to_string());
            (FormActionKind::EdgeTxStart, outcome)
        });
    }

    /// True while a background pipeline is currently in flight for `import_id`.
    pub fn is_import_running(&self, import_id: i64) -> bool {
        self.running_cancels.contains_key(&import_id)
    }

    /// "Resume" / "Re-import" a history row (background, non-VBar): delete
    /// its entities, reset the row and re-run the pipeline on the saved raw
    /// files. The row flips to `running` optimistically (the reset lands a
    /// moment later inside the request), and the run gets a cancel token so
    /// its **Stop** is available right away.
    pub fn reimport_import(&mut self, id: i64) {
        if self.is_import_running(id) {
            return;
        }
        let config = self.config.clone();
        self.import_error = None;
        let format = self
            .import_history
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.format.clone())
            .unwrap_or_else(|| service::FORMAT_EDGETX.to_owned());
        self.mark_row_running(id);
        self.active_imports
            .insert(id, ActiveImport::new(id, format));
        let (run_id, cancel) = self.start_cancel_token(id);
        let sink = ProgressSink::new(self.progress_queue.clone(), self.waker.clone());
        self.spawn_pipeline(run_id, PipelineActionKind::Reimport(id), move || {
            service::reimport(&config, id, None, cancel, Some(sink))
                .map(|()| id)
                .map_err(|err| err.to_string())
        });
    }

    /// Stop a running import (cooperative cancellation): set the run's cancel
    /// token — the pipeline checks it at every checkpoint, unwinds and stops
    /// pushing — flip the row to `stopped` optimistically, drop the run's queued
    /// progress events, and confirm the write in the background. The token stays
    /// registered until the stopped write lands, so a failed write leaves the
    /// row stoppable again.
    pub fn stop_import(&mut self, id: i64) {
        let run_id = self.running_cancels.get(&id).map(|(run_id, cancel)| {
            cancel.store(true, Ordering::Relaxed);
            *run_id
        });
        self.active_imports.remove(&id);
        self.mark_row_stopped(id);
        self.drop_queued_events(id);
        let db_path = self.config.db_path.clone();
        let done_queue = self.stop_done_queue.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let outcome = (|| -> Result<(), String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                db::imports::cancel(&mut conn, id).map_err(|err| err.to_string())
            })();
            if let Ok(mut queue) = done_queue.lock() {
                queue.push((id, run_id, outcome));
            }
            wake_ui(&waker);
        });
    }

    /// Delete a history row (background): the row cascades to its flights →
    /// telemetry, models and batteries; the raw-files directory goes best effort.
    pub fn delete_import(&mut self, id: i64) {
        if self.delete_busy {
            return;
        }
        let config = self.config.clone();
        self.delete_busy = true;
        self.import_error = None;
        self.import_delete.request(id, move |import_id| {
            let outcome = service::delete_import(&config, import_id).map_err(|err| err.to_string());
            (import_id, outcome)
        });
    }

    /// Arm (first click) or disarm (cancel) a row's delete confirmation.
    pub fn toggle_delete_confirm(&mut self, id: i64) {
        self.pending_delete =
            if self.pending_delete == Some(id) { None } else { Some(id) };
    }

    /// Expand or collapse a row's inline warnings list.
    pub fn toggle_warnings(&mut self, id: i64) {
        self.expanded_warnings =
            if self.expanded_warnings == Some(id) { None } else { Some(id) };
    }

    /// Open the manual entry form (the source picker's first card).
    pub fn open_manual(&mut self) {
        self.go_step(ImportStep::Manual);
    }

    /// Open the EdgeTX drop form (the source picker's second card).
    pub fn open_edgetx(&mut self) {
        self.go_step(ImportStep::EdgeTx);
    }

    /// Open the VBar credentials form for a fresh import (the source picker's
    /// third card).
    pub fn open_vbar(&mut self) {
        self.vbar_reimport_id = None;
        self.go_step(ImportStep::Vbar);
    }

    /// Re-import a VBar history row: open the credentials form in "Re-import"
    /// mode (the row keeps its id; credentials are re-entered because they were
    /// never stored).
    pub fn reimport_vbar(&mut self, id: i64) {
        self.vbar_reimport_id = Some(id);
        self.go_step(ImportStep::Vbar);
    }

    /// The web's `canSubmit`: username and password present.
    pub fn vbar_can_submit(&self) -> bool {
        !self.vbar_username.text.trim().is_empty() && !self.vbar_password.text.is_empty()
    }

    /// Empty the credentials form (the password is never kept around longer than
    /// a request needs it) and leave re-import mode.
    fn clear_vbar_form(&mut self) {
        self.vbar_saving = false;
        self.vbar_username.text.clear();
        self.vbar_password.text.clear();
        self.vbar_description.text.clear();
        self.vbar_reimport_id = None;
    }

    /// Start the VBar Cloud import from the credentials form (background).
    ///
    /// Fresh-import mode: phase 1 creates the row (with the optional
    /// description) and returns the id; phase 2 — fired from the id's landing —
    /// logs in and downloads everything. Re-import mode (`vbar_reimport_id`
    /// set): the whole re-import (delete entities → reset row → pipeline) runs
    /// in one work request, with the row flipped to `running` optimistically.
    /// Credentials live in memory only and are cleared the moment a request
    /// lands.
    pub fn submit_vbar(&mut self) {
        if self.import_action_busy() || !self.vbar_can_submit() {
            return;
        }
        let creds = VbarCredentials {
            username: self.vbar_username.text.trim().to_owned(),
            password: self.vbar_password.text.clone(),
        };
        let config = self.config.clone();
        self.import_error = None;

        if let Some(import_id) = self.vbar_reimport_id {
            if self.is_import_running(import_id) {
                return;
            }
            // Re-import: one pipeline job. Clear the credentials form right away
            // (the copy moves into the worker closure) and do NOT hold `vbar_saving`,
            // so unrelated fast form actions aren't blocked for the whole download.
            self.clear_vbar_form();
            self.go_step(ImportStep::Chooser);
            self.mark_row_running(import_id);
            self.active_imports
                .insert(import_id, ActiveImport::new(import_id, service::FORMAT_VBAR));
            let (run_id, cancel) = self.start_cancel_token(import_id);
            let sink = ProgressSink::new(self.progress_queue.clone(), self.waker.clone());
            self.vbar_run_creds = None;
            self.spawn_pipeline(run_id, PipelineActionKind::VbarReimport(import_id), move || {
                service::reimport(&config, import_id, Some(&creds), cancel, Some(sink))
                    .map(|()| import_id)
                    .map_err(|err| err.to_string())
            });
            return;
        }

        // Fresh import: phase 1 creates the row; phase 2 (fired from its
        // landing) needs the same credentials — keep the copy for the landing.
        self.vbar_saving = true;
        let description = {
            let text = self.vbar_description.text.trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_owned())
            }
        };
        self.vbar_run_creds = Some(creds.clone());
        self.import_action.request((), move |_| {
            let outcome =
                service::start_vbar_import(&config, &creds, description.as_deref())
                    .map_err(|err| err.to_string());
            (FormActionKind::VbarStart, outcome)
        });
    }

    /// Add dropped/picked paths to the EdgeTX drop form: keep CSV files, recursing
    /// into dropped folders (the web's `filesFromDataTransfer` walks the entry API's
    /// folders), deduped by file name, then kick off a fast background metadata scan.
    pub fn add_edgetx_paths(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if path.is_dir() {
                collect_csv_files(path, &mut self.edgetx_files);
            } else if is_csv_path(path) {
                push_unique_by_name(&mut self.edgetx_files, path.clone());
            }
        }
        self.refresh_edgetx_scan();
    }

    /// Remove one file from the drop form's list by path (matching the row's
    /// name-based identity) and refresh the metadata scan.
    pub fn remove_edgetx_file(&mut self, path: &Path) {
        self.edgetx_files.retain(|existing| existing != path);
        self.refresh_edgetx_scan();
    }

    /// Empty the drop form's list (the web's "Clear all").
    pub fn clear_edgetx_files(&mut self) {
        self.edgetx_files.clear();
        self.edgetx_scan = EdgeTxScanPlan::default();
        self.edgetx_scanning = false;
        self.edgetx_include_already_imported = false;
        self.edgetx_scan_gen += 1;
    }

    /// Classify [`State::edgetx_files`] against SQLite + file sizes in the background.
    fn refresh_edgetx_scan(&mut self) {
        self.edgetx_scan_gen += 1;
        let scan_gen = self.edgetx_scan_gen;
        if self.edgetx_files.is_empty() {
            self.edgetx_scan = EdgeTxScanPlan::default();
            self.edgetx_scanning = false;
            return;
        }
        self.edgetx_scanning = true;
        let db_path = self.config.db_path.clone();
        let files = self.edgetx_files.clone();
        self.edgetx_scan_latest
            .request((scan_gen, files), move |(scan_gen, files)| {
                let outcome = (|| -> Result<EdgeTxScanPlan, String> {
                    let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                    classify_edgetx_paths(&mut conn, &files).map_err(|err| err.to_string())
                })();
                (scan_gen, outcome)
            });
    }

    /// Classify all currently mounted EdgeTX devices in the background so USB
    /// banners always reflect accurate new vs. already-imported counts.
    fn refresh_device_scans(&mut self) {
        self.device_scans_gen += 1;
        let scan_gen = self.device_scans_gen;
        if self.detected_devices.is_empty() {
            self.detected_device_scans.clear();
            return;
        }
        let db_path = self.config.db_path.clone();
        let jobs: Vec<(String, Vec<PathBuf>)> = self
            .detected_devices
            .iter()
            .map(|(id, dev)| (id.clone(), dev.log_files.clone()))
            .collect();
        self.device_scans_latest
            .request((scan_gen, jobs), move |(scan_gen, jobs)| {
                let Ok(mut conn) = db::connect(&db_path) else {
                    return (scan_gen, Vec::new());
                };
                let mut results = Vec::with_capacity(jobs.len());
                for (id, files) in jobs {
                    if let Ok(plan) = classify_edgetx_paths(&mut conn, &files) {
                        results.push((id, plan));
                    }
                }
                (scan_gen, results)
            });
    }

    fn apply_edgetx_scan(
        &mut self,
        (scan_gen, result): (u64, Result<EdgeTxScanPlan, String>),
    ) -> bool {
        if scan_gen != self.edgetx_scan_gen {
            return false;
        }
        self.edgetx_scanning = false;
        match result {
            Ok(plan) => {
                self.edgetx_scan = plan;
            }
            Err(err) => {
                self.import_error = Some(err);
            }
        }
        true
    }

    fn apply_device_scans(
        &mut self,
        (scan_gen, scans): (u64, Vec<(String, EdgeTxScanPlan)>),
    ) -> bool {
        if scan_gen != self.device_scans_gen {
            return false;
        }
        let mut changed = false;
        for (id, plan) in scans {
            if self.detected_devices.contains_key(&id) {
                self.detected_device_scans.insert(id, plan);
                changed = true;
            }
        }
        changed
    }

    /// (Re)fetch the import history list. The first fetch hides the card until it
    /// lands (`import_history_loading`); later refetches keep showing the old rows.
    pub fn refresh_history(&mut self) {
        let db_path = self.config.db_path.clone();
        if self.import_history.is_empty() {
            self.import_history_loading = true;
        }
        self.import_history_latest.request((), move |_| {
            let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
            db::imports::list(&mut conn).map_err(|err| err.to_string())
        });
    }

    /// (Re)fetch all active model import rules (aliases & ignored models).
    pub fn refresh_import_rules(&mut self) {
        let db_path = self.config.db_path.clone();
        self.import_rules_latest.request((), move |_| {
            let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
            import_rules::list_all(&mut conn).map_err(|err| err.to_string())
        });
    }

    /// Remove a rule (delete an alias or un-ignore a model) from the Import Rules card.
    pub fn remove_import_rule(&mut self, rule_id: i64) {
        if self.import_rule_busy {
            return;
        }
        let db_path = self.config.db_path.clone();
        self.import_rule_busy = true;
        self.import_error = None;
        self.import_rule_remove_latest.request(rule_id, move |rid| {
            let outcome = (|| -> Result<(), String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                import_rules::remove_rule(&mut conn, rid).map_err(|err| err.to_string())
            })();
            (rid, outcome)
        });
    }

    /// True while any fast form action is in flight (manual save, EdgeTX/VBar
    /// phase 1). All of them share [`State::import_action`], so their saving
    /// flags are cross-checked to keep the slot free when one is submitted.
    fn import_action_busy(&self) -> bool {
        self.manual_saving || self.edgetx_saving || self.vbar_saving
    }

    /// Register a fresh `(run_id, cancel_token)` pair for a newly started run of
    /// `import_id`, superseding any cancelled leftover from an earlier run.
    fn start_cancel_token(&mut self, import_id: i64) -> (u64, Arc<AtomicBool>) {
        self.next_run_id += 1;
        let run_id = self.next_run_id;
        let token = Arc::new(AtomicBool::new(false));
        self.running_cancels.insert(import_id, (run_id, token.clone()));
        (run_id, token)
    }

    /// Spawn one background pipeline thread that pushes its completion into
    /// [`State::pipeline_done_queue`] and wakes the UI immediately.
    fn spawn_pipeline(
        &self,
        run_id: u64,
        kind: PipelineActionKind,
        work: impl FnOnce() -> Result<i64, String> + Send + 'static,
    ) {
        let done_queue = self.pipeline_done_queue.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let outcome = work();
            if let Ok(mut queue) = done_queue.lock() {
                queue.push((run_id, kind, outcome));
            }
            wake_ui(&waker);
        });
    }

    /// Flip a history row to `running` optimistically (re-import "Resume" /
    /// "Re-import"): the row's live **Stop** is available right away, and the
    /// dispatched work's reset brings the db row in line a moment later. Events
    /// queued by the row's *previous* run are dropped so they never leak into
    /// the new one.
    fn mark_row_running(&mut self, import_id: i64) {
        self.drop_queued_events(import_id);
        if let Some(record) = self
            .import_history
            .iter_mut()
            .find(|record| record.id == import_id)
        {
            record.status = ImportStatus::Running;
            record.message = Some("Starting…".to_owned());
            record.processed = Some(0);
            record.total = None;
        }
    }

    /// Drop every queued progress event for one import (Stop / re-import: the
    /// previous run's leftovers must not leak into the next one). A run that
    /// pushes again simply re-queues its own events.
    fn drop_queued_events(&mut self, import_id: i64) {
        if let Ok(mut queue) = self.progress_queue.lock() {
            queue.retain(|event| event.import_id != import_id);
        }
    }

    /// Flip a history row to `stopped` optimistically (Stop click): the
    /// background `cancel` write on [`State::import_stop`] confirms it.
    fn mark_row_stopped(&mut self, import_id: i64) {
        if let Some(record) = self
            .import_history
            .iter_mut()
            .find(|record| record.id == import_id)
        {
            record.status = ImportStatus::Stopped;
        }
    }

    /// Apply one fast form-action result; returns whether the view should re-render.
    fn apply_form_action(&mut self, (kind, result): (FormActionKind, Result<i64, String>)) -> bool {
        match kind {
            FormActionKind::Manual => {
                self.manual_saving = false;
                match result {
                    Ok(flight_id) => {
                        self.manual_model.text.clear();
                        self.manual_date.text.clear();
                        self.manual_minutes.text.clear();
                        self.manual_seconds.text.clear();
                        self.go_step(ImportStep::Chooser);
                        self.refresh_dashboard();
                        self.refresh_flights_list_if_loaded();
                        self.open_flight_detail(flight_id);
                    }
                    Err(err) => self.import_error = Some(err),
                }
            }
            FormActionKind::EdgeTxStart => {
                self.edgetx_saving = false;
                let run_request = self.edgetx_run_request.take();
                match result {
                    Ok(import_id) => {
                        self.clear_edgetx_files();
                        // Back on the chooser — which *is* the progress UI: the
                        // new row appears at the top of the table and streams
                        // its progress through the pushed progress events. If
                        // the user navigated away in the meantime, stay put and
                        // just refresh history — the table keeps showing the row.
                        if self.import_step == ImportStep::EdgeTx {
                            self.go_step(ImportStep::Chooser);
                            self.refresh_history();
                        }
                        let (source_files, include_already) = run_request.unwrap_or_default();
                        self.start_edgetx_pipeline(import_id, source_files, include_already);
                    }
                    Err(err) => {
                        // No row was created; phase 2 must not run.
                        if self.route != Route::Import {
                            self.push_import_error_notification(
                                None,
                                "EdgeTX import failed to start",
                                err.clone(),
                            );
                        }
                        self.import_error = Some(err);
                    }
                }
            }
            FormActionKind::VbarStart => {
                self.vbar_saving = false;
                match result {
                    Ok(import_id) => {
                        // The credentials are single-use: clear the form and
                        // hand the in-memory copy to phase 2.
                        self.clear_vbar_form();
                        if self.import_step == ImportStep::Vbar {
                            self.go_step(ImportStep::Chooser);
                            self.refresh_history();
                        }
                        if let Some(creds) = self.vbar_run_creds.take() {
                            self.start_vbar_pipeline(import_id, creds);
                        }
                    }
                    Err(err) => {
                        // No row was created; phase 2 must not run.
                        self.clear_vbar_form();
                        self.import_error = Some(err);
                    }
                }
            }
        }
        true
    }

    /// Apply one pipeline/re-import landing; returns whether the view should re-render.
    /// Does not switch `import_step` so a background import completing never hijacks
    /// a form the user is filling in for another import.
    fn apply_pipeline_action(
        &mut self,
        (run_id, kind, result): (u64, PipelineActionKind, Result<i64, String>),
    ) -> bool {
        let import_id = kind.import_id();
        self.pipeline_done(import_id, run_id, result);
        true
    }

    /// Apply one Stop confirmation write landing.
    fn apply_stop_action(
        &mut self,
        (import_id, run_id, result): (i64, Option<u64>, Result<(), String>),
    ) -> bool {
        match result {
            Ok(()) => {
                self.clear_cancel_if_matching(import_id, run_id);
                // Partial flights persisted before the stop should reflect on the dashboard.
                self.refresh_dashboard();
                self.refresh_flights_list_if_loaded();
            }
            // The `stopped` write failed — the row is still running, so
            // keep it stoppable and surface the error.
            Err(err) => {
                if self.route != Route::Import {
                    self.push_import_error_notification(
                        Some(format!("import-stop-err-{import_id}")),
                        "Could not stop import",
                        err.clone(),
                    );
                }
                self.import_error = Some(err);
            }
        }
        true
    }

    /// Apply one Delete landing.
    fn apply_delete_action(&mut self, (import_id, result): (i64, Result<(), String>)) -> bool {
        self.delete_busy = false;
        if self.pending_delete == Some(import_id) {
            self.pending_delete = None;
        }
        if self.expanded_warnings == Some(import_id) {
            self.expanded_warnings = None;
        }
        if let Err(err) = result {
            self.import_error = Some(err);
        }
        // Refresh history, rules, and dashboard so all reflect the cascaded delete.
        self.refresh_history();
        self.refresh_import_rules();
        self.refresh_dashboard();
        self.refresh_flights_list_if_loaded();
        self.refresh_device_scans();
        if !self.edgetx_files.is_empty() {
            self.refresh_edgetx_scan();
        }
        true
    }

    /// Run the Phase 2 EdgeTX pipeline (pre-filter → single-pass read/archive →
    /// parse → persist) on its own background thread.
    fn start_edgetx_pipeline(
        &mut self,
        import_id: i64,
        source_files: Vec<PathBuf>,
        include_already_imported: bool,
    ) {
        self.active_imports
            .insert(import_id, ActiveImport::new(import_id, service::FORMAT_EDGETX));
        let (run_id, cancel) = self.start_cancel_token(import_id);
        let sink = ProgressSink::new(self.progress_queue.clone(), self.waker.clone());
        let config = self.config.clone();
        self.spawn_pipeline(run_id, PipelineActionKind::EdgeTxPipeline(import_id), move || {
            service::run_edge_tx_pipeline(
                &config,
                import_id,
                &source_files,
                include_already_imported,
                cancel,
                Some(sink),
            )
            .map(|()| import_id)
            .map_err(|err| err.to_string())
        });
    }

    /// Run the Phase 2 VBar Cloud pipeline on its own background thread.
    fn start_vbar_pipeline(&mut self, import_id: i64, creds: VbarCredentials) {
        self.active_imports
            .insert(import_id, ActiveImport::new(import_id, service::FORMAT_VBAR));
        let (run_id, cancel) = self.start_cancel_token(import_id);
        let sink = ProgressSink::new(self.progress_queue.clone(), self.waker.clone());
        let config = self.config.clone();
        self.spawn_pipeline(run_id, PipelineActionKind::VbarPipeline(import_id), move || {
            service::run_vbar_pipeline(&config, import_id, &creds, cancel, Some(sink))
                .map(|()| import_id)
                .map_err(|err| err.to_string())
        });
    }

    /// Drop `import_id`'s cancel token only if it still belongs to `run_id`
    /// (or unconditionally when `run_id` is `None`). Returns whether an active
    /// token was matched and removed.
    fn clear_cancel_if_matching(&mut self, import_id: i64, run_id: Option<u64>) -> bool {
        let matches = match (self.running_cancels.get(&import_id), run_id) {
            (Some((active_id, _)), Some(target_id)) => *active_id == target_id,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if matches {
            self.running_cancels.remove(&import_id);
        }
        matches
    }

    /// Apply a pipeline/re-import landing: clear this run's cancel token, update
    /// top-of-app notifications when off the Import chooser, then refresh
    /// history and dashboard so both reflect the final state.
    fn pipeline_done(&mut self, import_id: i64, run_id: u64, result: Result<i64, String>) {
        let cleared = self.clear_cancel_if_matching(import_id, Some(run_id));
        let finished_active = if cleared {
            self.active_imports.remove(&import_id)
        } else {
            None
        };

        match result {
            Ok(_) => {
                if let Some(active) = finished_active
                    && !self.is_on_import_chooser()
                {
                    self.notifications.push(
                        Some(format!("import-done-{import_id}")),
                        BannerTone::Success,
                        "COMPLETE",
                        format!("{} import complete", active.format_label()),
                        Some("Flights and dashboard stats have been updated.".to_owned()),
                        vec![BannerAction::new(
                            "View",
                            BannerActionStyle::Secondary,
                            NotificationAction::OpenImports,
                        )],
                    );
                }
            }
            Err(err) => {
                if !self.is_on_import_chooser() {
                    let title = finished_active
                        .as_ref()
                        .map(|a| format!("{} import failed", a.format_label()))
                        .unwrap_or_else(|| "Import failed".to_owned());
                    self.push_import_error_notification(
                        Some(format!("import-err-{import_id}")),
                        &title,
                        err.clone(),
                    );
                }
                self.import_error = Some(err);
            }
        }
        self.refresh_history();
        self.refresh_import_rules();
        self.refresh_dashboard();
        self.refresh_flights_list_if_loaded();
        self.refresh_device_scans();
        if !self.edgetx_files.is_empty() {
            self.refresh_edgetx_scan();
        }
    }

    fn push_import_error_notification(
        &mut self,
        dedup_key: Option<String>,
        title: &str,
        detail: String,
    ) {
        self.notifications.push(
            dedup_key,
            BannerTone::Error,
            "ERROR",
            title,
            Some(detail),
            vec![BannerAction::new(
                "View imports",
                BannerActionStyle::Secondary,
                NotificationAction::OpenImports,
            )],
        );
    }

    fn drain_device_events(&mut self) -> bool {
        let events = {
            let mut queue = self
                .device_event_queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if queue.is_empty() {
                return false;
            }
            std::mem::take(&mut *queue)
        };
        let mut changed = false;
        let mut need_scan = false;
        for event in events {
            match event {
                DeviceEvent::Connected(device) => {
                    self.dismissed_devices.remove(&device.id);
                    self.detected_device_scans.remove(&device.id);
                    self.detected_devices.insert(device.id.clone(), device);
                    need_scan = true;
                    changed = true;
                }
                DeviceEvent::Disconnected { device_id } => {
                    self.dismissed_devices.remove(&device_id);
                    self.detected_device_scans.remove(&device_id);
                    changed |= self.detected_devices.remove(&device_id).is_some();
                }
            }
        }
        if need_scan {
            self.refresh_device_scans();
        }
        changed
    }

    fn drain_pipeline_completions(&mut self) -> bool {
        let completed = {
            let mut queue = self
                .pipeline_done_queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if queue.is_empty() {
                return false;
            }
            std::mem::take(&mut *queue)
        };
        let mut changed = false;
        for outcome in completed {
            changed |= self.apply_pipeline_action(outcome);
        }
        changed
    }

    fn drain_stop_completions(&mut self) -> bool {
        let completed = {
            let mut queue = self
                .stop_done_queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if queue.is_empty() {
                return false;
            }
            std::mem::take(&mut *queue)
        };
        let mut changed = false;
        for outcome in completed {
            changed |= self.apply_stop_action(outcome);
        }
        changed
    }

    /// Apply one import-rules list fetch; returns whether the view should re-render.
    fn apply_import_rules(
        &mut self,
        result: Result<Vec<import_rules::ModelImportRule>, String>,
    ) -> bool {
        match result {
            Ok(rules) => {
                self.import_rules = rules;
                true
            }
            Err(err) => {
                self.import_error = Some(err);
                true
            }
        }
    }

    /// Apply one rule removal landing from the Import Rules card.
    fn apply_import_rule_remove(&mut self, (_rule_id, result): (i64, Result<(), String>)) -> bool {
        self.import_rule_busy = false;
        if let Err(err) = result {
            self.import_error = Some(err);
        }
        self.refresh_import_rules();
        self.refresh_device_scans();
        if !self.edgetx_files.is_empty() {
            self.refresh_edgetx_scan();
        }
        true
    }

    /// Apply one history-list result; returns whether the view should re-render.
    fn apply_import_history(&mut self, result: Result<Vec<ImportRecord>, String>) -> bool {
        self.import_history_loading = false;
        match result {
            Ok(rows) => {
                self.import_history = rows;
                true
            }
            Err(err) => {
                self.import_error = Some(err);
                true
            }
        }
    }

    /// Apply the progress snapshots the running pipelines pushed (see
    /// [`ProgressSink`](crate::import::progress::ProgressSink)): each updates its
    /// row's live fields **while the row is still `running`** — a terminal state
    /// (or a row that is gone) always wins, so a late snapshot can never
    /// resurrect a finished import. Returns whether any row changed.
    fn apply_progress_events(&mut self) -> bool {
        // Take the whole queue in one go. A poisoned lock never blocks progress:
        // only `push` ever holds it, and nothing inside the queue can panic
        // mid-write, so the contents are still sound.
        let events: Vec<ImportProgressEvent> = {
            let mut queue = self
                .progress_queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if queue.is_empty() {
                return false;
            }
            std::mem::take(&mut *queue)
        };
        let mut changed = false;
        for event in events {
            if let Some(active) = self.active_imports.get_mut(&event.import_id) {
                active.message = event.message.clone();
                active.processed = event.processed;
                active.total = event.total;
                changed = true;
            }
            let Some(record) = self
                .import_history
                .iter_mut()
                .find(|record| record.id == event.import_id)
            else {
                continue;
            };
            if record.status != ImportStatus::Running {
                continue;
            }
            record.message = event.message;
            record.processed = event.processed;
            record.total = event.total;
            record.warnings = event.warnings;
            changed = true;
        }
        changed
    }
}

/// Drain finished background requests and the pipelines' pushed progress
/// snapshots; returns whether the view should re-render.
pub fn poll(state: &mut State, _tx: &mut Tx) -> bool {
    state.ensure_dashboard_started();
    state.ensure_flights_list_synced();
    let mut changed = state.sync_settings_hex_edits();
    if let Some(result) = state.dashboard_latest.take() {
        changed |= state.apply_dashboard(result);
    }
    if let Some(outcome) = state.dashboard_day_flights_latest.take() {
        changed |= state.apply_day_flights(outcome);
    }
    if let Some(outcome) = state.flights_list_latest.take() {
        changed |= state.apply_flights_list(outcome);
    }
    if let Some(outcome) = state.model_detail_latest.take() {
        changed |= state.apply_model_detail(outcome);
    }
    if let Some(outcome) = state.model_rename_latest.take() {
        changed |= state.apply_model_rename(outcome);
    }
    if let Some(outcome) = state.model_delete_latest.take() {
        changed |= state.apply_model_delete(outcome);
    }
    if let Some(outcome) = state.model_alias_add_latest.take() {
        changed |= state.apply_model_alias_add(outcome);
    }
    if let Some(outcome) = state.model_alias_remove_latest.take() {
        changed |= state.apply_model_alias_remove(outcome);
    }
    if let Some(outcome) = state.model_photo_upload_latest.take() {
        changed |= state.apply_model_photo_upload(outcome);
    }
    if let Some(outcome) = state.model_photo_cover_latest.take() {
        changed |= state.apply_model_photo_cover(outcome);
    }
    if let Some(outcome) = state.model_photo_delete_latest.take() {
        changed |= state.apply_model_photo_delete(outcome);
    }
    if let Some(outcome) = state.flight_detail_latest.take() {
        changed |= state.apply_flight_detail(outcome);
    }
    if let Some(outcome) = state.flight_merge_latest.take() {
        changed |= state.apply_flight_merge(outcome);
    }
    if let Some(outcome) = state.flight_reassign_latest.take() {
        changed |= state.apply_flight_reassign(outcome);
    }
    if let Some(outcome) = state.import_action.take() {
        changed |= state.apply_form_action(outcome);
    }
    changed |= state.drain_pipeline_completions();
    changed |= state.drain_stop_completions();
    if let Some(outcome) = state.import_delete.take() {
        changed |= state.apply_delete_action(outcome);
    }
    if let Some(outcome) = state.import_history_latest.take() {
        changed |= state.apply_import_history(outcome);
    }
    if let Some(outcome) = state.import_rules_latest.take() {
        changed |= state.apply_import_rules(outcome);
    }
    if let Some(outcome) = state.import_rule_remove_latest.take() {
        changed |= state.apply_import_rule_remove(outcome);
    }
    if let Some(outcome) = state.edgetx_scan_latest.take() {
        changed |= state.apply_edgetx_scan(outcome);
    }
    if let Some(outcome) = state.device_scans_latest.take() {
        changed |= state.apply_device_scans(outcome);
    }

    // The running pipelines' progress snapshots: this is what makes a running
    // row update live. Drained last, so a history fetch landing in this same
    // pass can't be overwritten by an older snapshot queued before it (events
    // are pushed *after* the matching db write, so a queued event is always at
    // least as fresh as what the fetch could have read).
    changed |= state.apply_progress_events();
    changed |= state.drain_device_events();
    changed
}

/// Wake the Rune event loop from a background worker thread without letting a
/// teardown panic unwind through the worker.
fn wake_ui(waker: &Option<Waker>) {
    if let Some(waker) = waker {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker()));
    }
}

fn hex_edits_for_seeds(seeds: theme::ThemeSeeds) -> ([TextEdit; 6], [String; 6]) {
    let hexes = [
        seeds.background.to_hex(),
        seeds.effective_card().to_hex(),
        seeds.effective_border().to_hex(),
        seeds.foreground.to_hex(),
        seeds.primary.to_hex(),
        seeds.secondary.to_hex(),
    ];
    let edits = [
        TextEdit::new(&hexes[0]),
        TextEdit::new(&hexes[1]),
        TextEdit::new(&hexes[2]),
        TextEdit::new(&hexes[3]),
        TextEdit::new(&hexes[4]),
        TextEdit::new(&hexes[5]),
    ];
    (edits, hexes)
}

// ---------------------------------------------------------------------------
// EdgeTX drop-form helpers (the web's `dropUtils.ts`)
// ---------------------------------------------------------------------------

/// `.csv` extension, compared without case (the web's `isCsv`).
fn is_csv_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
}

/// Collect every `.csv` under `dir`, recursing into subfolders, deduped by file
/// name (the web's `filesFromDataTransfer` folder walk). Unreadable folders are
/// skipped — one bad directory never blocks the rest.
fn collect_csv_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_csv_files(&path, out);
        } else if is_csv_path(&path) {
            push_unique_by_name(out, path);
        }
    }
}

/// Append `path` unless a file with the same *name* is already listed (the web's
/// `dedupeByName` — two folders can hold same-named logs; the first wins).
fn push_unique_by_name(files: &mut Vec<PathBuf>, path: PathBuf) {
    let name = path.file_name().map(|name| name.to_string_lossy());
    let Some(name) = name else { return };
    let duplicate = files.iter().any(|existing| {
        existing
            .file_name()
            .is_some_and(|existing_name| existing_name == name.as_ref())
    });
    if !duplicate {
        files.push(path);
    }
}

#[cfg(test)]
mod tests {
    use super::{FormActionKind, ImportProgressEvent, ImportStep, State, poll};
    use super::super::db::imports::{ImportCounts, ImportRecord, ImportStatus};
    use crate::config::Config;
    use crate::db::testutil::TempDb;
    use chrono::Utc;
    use rune::Tx;
    use std::sync::atomic::Ordering;

    fn state_on(name: &str) -> (TempDb, State) {
        let db = TempDb::new(name);
        let data_dir = db.path().parent().expect("temp db dir").to_path_buf();
        let mut config = Config::for_data_dir(data_dir);
        config.db_path = db.path().to_path_buf();
        (db, State::new(config))
    }

    fn record(id: i64, status: ImportStatus) -> ImportRecord {
        let now = Utc::now().naive_utc();
        ImportRecord {
            id,
            format: "edgetx".to_owned(),
            description: None,
            raw_data_path: String::new(),
            created_at: now,
            updated_at: now,
            status,
            phase: None,
            message: None,
            processed: None,
            total: None,
            error_message: None,
            warnings: None,
            finished_at: None,
            counts: ImportCounts::default(),
        }
    }

    #[test]
    fn start_cancel_token_assigns_unique_run_ids_and_prevents_stale_clear() {
        let (_db, mut s) = state_on("track-cancel");
        let (run1, tok1) = s.start_cancel_token(7);
        let (run2, tok2) = s.start_cancel_token(7);
        assert_ne!(run1, run2);
        assert!(!std::sync::Arc::ptr_eq(&tok1, &tok2));

        // A stale completion for run1 must not remove run2's active token.
        s.pipeline_done(7, run1, Ok(7));
        assert!(s.is_import_running(7));

        // Completion for run2 clears it.
        s.pipeline_done(7, run2, Ok(7));
        assert!(!s.is_import_running(7));
    }

    #[test]
    fn stop_flips_the_row_and_keeps_the_token_until_the_write_lands() {
        let (_db, mut s) = state_on("stop-flip");
        s.import_history.push(record(7, ImportStatus::Running));
        let (run_id, token) = s.start_cancel_token(7);
        assert!(!token.load(Ordering::Relaxed));

        s.stop_import(7);

        // The token is set (the pipeline unwinds at its next checkpoint) and the
        // row flips to `stopped` optimistically.
        assert!(token.load(Ordering::Relaxed));
        assert_eq!(s.import_history[0].status, ImportStatus::Stopped);
        // The token stays registered until the `stopped` write lands, so a
        // failed write leaves the row stoppable again.
        assert!(s.is_import_running(7));

        // The Stop confirmation lands: the token is dropped.
        s.apply_stop_action((7, Some(run_id), Ok(())));
        assert!(!s.is_import_running(7));
    }

    #[test]
    fn a_failed_stop_write_keeps_the_row_stoppable() {
        let (_db, mut s) = state_on("stop-failed");
        s.import_history.push(record(7, ImportStatus::Running));
        let (run_id, token) = s.start_cancel_token(7);
        s.stop_import(7);

        s.apply_stop_action((7, Some(run_id), Err("db is locked".to_owned())));

        // The `stopped` write failed — the row is still running in the db, so
        // the token must stay and the error must surface.
        assert!(s.is_import_running(7));
        assert_eq!(s.import_error.as_deref(), Some("db is locked"));
        let _ = token;
    }

    #[test]
    fn reimport_flips_rows_running_in_parallel_and_guards_same_row() {
        let (_db, mut s) = state_on("reimport-flip");
        s.import_history.push(record(5, ImportStatus::Complete));
        s.import_history.push(record(9, ImportStatus::Stopped));

        s.reimport_import(5);

        // Optimistic flip: row 5 shows `running` with a cancel token right away.
        assert_eq!(s.import_history[0].status, ImportStatus::Running);
        assert_eq!(s.import_history[0].message.as_deref(), Some("Starting…"));
        assert_eq!(s.import_history[0].processed, Some(0));
        assert!(s.is_import_running(5));

        // Starting a *second* distinct row while row 5 is running works in parallel.
        s.reimport_import(9);
        assert_eq!(s.import_history[1].status, ImportStatus::Running);
        assert!(s.is_import_running(5));
        assert!(s.is_import_running(9));

        // Re-clicking row 5 while it is already running is ignored (run_id unchanged).
        let run5_before = s.running_cancels.get(&5).expect("run 5").0;
        s.reimport_import(5);
        assert_eq!(s.running_cancels.get(&5).expect("run 5").0, run5_before);
    }

    #[test]
    fn pipeline_landing_clears_only_its_own_token_and_preserves_other_runs() {
        let (_db, mut s) = state_on("pipeline-done");
        s.import_history.push(record(3, ImportStatus::Running));
        s.import_history.push(record(4, ImportStatus::Running));
        let (run3, _) = s.start_cancel_token(3);
        let (_run4, _) = s.start_cancel_token(4);
        // Completing a background run must not kick the user out of an active form.
        s.import_step = ImportStep::EdgeTx;

        s.apply_pipeline_action((
            run3,
            super::PipelineActionKind::Reimport(3),
            Err("parse exploded".to_owned()),
        ));

        assert!(!s.is_import_running(3));
        assert!(s.is_import_running(4));
        assert_eq!(s.import_step, ImportStep::EdgeTx);
        assert_eq!(s.import_error.as_deref(), Some("parse exploded"));
    }

    #[test]
    fn a_failed_start_clears_saving_flag() {
        let (_db, mut s) = state_on("start-failed");
        s.edgetx_saving = true;

        s.apply_form_action((FormActionKind::EdgeTxStart, Err("no files".to_owned())));

        assert!(!s.edgetx_saving);
        assert_eq!(s.import_error.as_deref(), Some("no files"));
    }

    #[test]
    fn a_start_landing_never_hijacks_a_screen_the_user_navigated_to() {
        let (_db, mut s) = state_on("start-gated");
        // The user opened the manual form while phase 1 was in flight.
        s.import_step = ImportStep::Manual;
        s.edgetx_saving = true;

        s.apply_form_action((FormActionKind::EdgeTxStart, Ok(11)));

        // User navigation wins: stay on the manual form, but phase 2 still
        // runs (the table shows the row when the user comes back).
        assert_eq!(s.import_step, ImportStep::Manual);
        assert!(!s.edgetx_saving);
        assert!(s.is_import_running(11));
    }

    #[test]
    fn a_start_landing_on_the_form_returns_to_the_chooser() {
        let (_db, mut s) = state_on("start-normal");
        s.import_step = ImportStep::EdgeTx;
        s.edgetx_saving = true;
        s.edgetx_files.push(std::path::PathBuf::from("Logo700-2026-08-29-152349.csv"));

        s.apply_form_action((FormActionKind::EdgeTxStart, Ok(12)));

        // The chooser *is* the progress UI: the new row appears in the table and
        // the run gets a cancel token (its Stop is available right away).
        assert_eq!(s.import_step, ImportStep::Chooser);
        assert!(s.edgetx_files.is_empty());
        assert!(s.is_import_running(12));
    }

    #[test]
    fn live_progress_events_update_their_running_rows() {
        let (_db, mut s) = state_on("events-apply");
        s.import_history.push(record(2, ImportStatus::Running));
        s.import_history.push(record(3, ImportStatus::Complete));
        s.progress_queue.lock().unwrap().push(ImportProgressEvent {
            import_id: 2,
            message: Some("Reading Logo 700…".to_owned()),
            processed: Some(5),
            total: Some(10),
            warnings: Some("[\"a skipped row\"]".to_owned()),
        });
        // An event for a row that no longer exists is dropped.
        s.progress_queue.lock().unwrap().push(ImportProgressEvent {
            import_id: 99,
            message: Some("gone".to_owned()),
            processed: None,
            total: None,
            warnings: None,
        });
        // An event for a terminal row never resurrects it.
        s.progress_queue.lock().unwrap().push(ImportProgressEvent {
            import_id: 3,
            message: Some("late".to_owned()),
            processed: Some(99),
            total: Some(99),
            warnings: None,
        });

        let mut tx = Tx::default();
        assert!(poll(&mut s, &mut tx));

        let running = &s.import_history[0];
        assert_eq!(running.message.as_deref(), Some("Reading Logo 700…"));
        assert_eq!(running.processed, Some(5));
        assert_eq!(running.total, Some(10));
        assert_eq!(running.warnings.as_deref(), Some("[\"a skipped row\"]"));
        let complete = &s.import_history[1];
        assert_eq!(complete.status, ImportStatus::Complete);
        assert_eq!(complete.message, None);
        // The queue is drained: a second poll changes nothing.
        let mut tx2 = Tx::default();
        assert!(!poll(&mut s, &mut tx2));
    }

    #[test]
    fn stop_drops_the_stopped_runs_queued_events() {
        let (_db, mut s) = state_on("events-stop");
        s.import_history.push(record(7, ImportStatus::Running));
        s.start_cancel_token(7);
        s.progress_queue.lock().unwrap().push(ImportProgressEvent {
            import_id: 7,
            message: Some("in flight".to_owned()),
            processed: Some(1),
            total: Some(10),
            warnings: None,
        });

        s.stop_import(7);

        // The queued snapshot from the stopped run is gone, so it can never
        // leak back onto the row (the run stops pushing at its next checkpoint).
        assert!(s.progress_queue.lock().unwrap().is_empty());
        assert_eq!(s.import_history[0].status, ImportStatus::Stopped);
    }

    #[test]
    fn history_errors_surface_on_the_chooser() {
        let (_db, mut s) = state_on("history-error");
        let changed = s.apply_import_history(Err("db gone".to_owned()));
        assert!(changed);
        assert_eq!(s.import_error.as_deref(), Some("db gone"));
        assert!(!s.import_history_loading);
    }

    #[test]
    fn vbar_reimport_does_not_hold_vbar_saving_flag() {
        let (_db, mut s) = state_on("vbar-reimport-busy");
        s.import_history.push(record(4, ImportStatus::Stopped));
        s.vbar_reimport_id = Some(4);
        s.vbar_username.text = "pilot".to_owned();
        s.vbar_password.text = "secret".to_owned();

        s.submit_vbar();

        assert!(s.is_import_running(4));
        assert!(!s.vbar_saving, "fast form flag must stay clear during re-import pipeline");
        assert!(s.vbar_username.text.is_empty() && s.vbar_password.text.is_empty());
        assert_eq!(s.import_step, ImportStep::Chooser);
    }

    #[test]
    fn pipeline_delete_and_stop_refresh_dashboard() {
        let (_db, mut s) = state_on("refresh-dashboard-on-import");
        assert!(matches!(s.dashboard, super::DashboardLoad::Idle));
        let (run1, _) = s.start_cancel_token(1);
        s.pipeline_done(1, run1, Ok(1));
        assert!(matches!(s.dashboard, super::DashboardLoad::Loading));

        s.dashboard = super::DashboardLoad::Idle;
        s.apply_delete_action((2, Ok(())));
        assert!(matches!(s.dashboard, super::DashboardLoad::Loading));

        s.dashboard = super::DashboardLoad::Idle;
        let (run3, _) = s.start_cancel_token(3);
        s.apply_stop_action((3, Some(run3), Ok(())));
        assert!(matches!(s.dashboard, super::DashboardLoad::Loading));
    }

    #[test]
    fn open_flight_detail_tracks_return_route_and_ignores_stale_landings() {
        use super::{FlightDetailLoad, Route};

        let (_db, mut s) = state_on("flight-detail-nav");
        s.route = Route::Dashboard;
        s.open_flight_detail(42);
        assert_eq!(s.route, Route::FlightDetail(42));
        assert_eq!(s.route_return, Route::Dashboard);
        assert!(matches!(s.flight_detail, FlightDetailLoad::Loading(42)));

        // Switching to another flight keeps Dashboard as the return route.
        s.open_flight_detail(43);
        assert_eq!(s.route, Route::FlightDetail(43));
        assert_eq!(s.route_return, Route::Dashboard);

        // A stale landing for flight 42 is ignored.
        assert!(!s.apply_flight_detail((42, Err("stale".to_owned()))));
        assert!(matches!(s.flight_detail, FlightDetailLoad::Loading(43)));

        // Back returns to Dashboard.
        s.flight_detail_back();
        assert_eq!(s.route, Route::Dashboard);
    }

    #[test]
    fn telemetry_chart_zoom_and_pan_stay_clamped() {
        let mut chart = super::TelemetryChartState::default();
        assert!(!chart.is_zoomed());
        chart.zoom_at(2.0, 0.5);
        assert!(chart.is_zoomed());
        assert!((chart.zoom_start - 0.25).abs() < 1e-4);
        assert!((chart.zoom_end - 0.75).abs() < 1e-4);

        chart.pan_window_from((chart.zoom_start, chart.zoom_end), 0.5);
        assert!((chart.zoom_end - 1.0).abs() < 1e-4);
        assert!((chart.zoom_start - 0.5).abs() < 1e-4);

        chart.toggle_series(2);
        assert!(!chart.visible[2]);
        assert!(chart.visible[0]);

        chart.reset_zoom();
        assert!(!chart.is_zoomed());
    }

    #[test]
    fn multi_step_back_navigation_and_flights_filters_work() {
        use super::{ModelDetailLoad, Route};
        use crate::db::flights::{FlightSortColumn, FlightSortOrder};

        let (_db, mut s) = state_on("multi-nav");
        s.route = Route::Dashboard;

        // Dashboard -> Flights -> ModelDetail(3) -> FlightDetail(9)
        s.open_flights();
        assert_eq!(s.route, Route::Flights);
        s.open_model_detail(3);
        assert_eq!(s.route, Route::ModelDetail(3));
        assert!(matches!(s.model_detail, ModelDetailLoad::Loading(3)));
        s.open_flight_detail(9);
        assert_eq!(s.route, Route::FlightDetail(9));

        // Unwind back step by step.
        s.flight_detail_back();
        assert_eq!(s.route, Route::ModelDetail(3));
        s.model_detail_back();
        assert_eq!(s.route, Route::Flights);

        // Stale model detail landing is ignored once we've left ModelDetail(3).
        assert!(!s.apply_model_detail((3, Err("stale".to_owned()))));

        // Sort + filter state resets page to 1.
        s.flights_page = 3;
        s.set_flights_model_filter(Some(2));
        assert_eq!(s.flights_page, 1);
        assert_eq!(s.flights_model_filter, Some(2));
        assert!(s.flights_has_filters());

        s.flights_page = 2;
        s.toggle_flights_sort(FlightSortColumn::Date);
        assert_eq!(s.flights_page, 1);
        assert_eq!(s.flights_sort_by, FlightSortColumn::Date);
        assert_eq!(s.flights_sort_order, FlightSortOrder::Asc);

        s.toggle_flights_sort(FlightSortColumn::Duration);
        assert_eq!(s.flights_sort_by, FlightSortColumn::Duration);
        assert_eq!(s.flights_sort_order, FlightSortOrder::Desc);

        s.flights_search.text = "logo".to_owned();
        s.clear_flights_filters();
        assert!(!s.flights_has_filters());
        assert_eq!(s.flights_page, 1);
    }

    #[test]
    fn model_rename_applies_update_and_surfaces_errors() {
        use super::{ModelDetailData, ModelDetailLoad, Route};
        use crate::db::models::Model;

        let (_db, mut s) = state_on("model-rename-state");
        s.route = Route::ModelDetail(5);
        s.model_detail = ModelDetailLoad::Ready(ModelDetailData {
            model: Model {
                id: 5,
                name: "logo700".to_owned(),
                maintenance_interval: Some(20.0),
                last_maintenance: None,
                import_id: None,
            },
            flights: Vec::new(),
            photos: Vec::new(),
            cover_image: None,
            other_models: Vec::new(),
            aliases: Vec::new(),
        });

        s.start_model_rename();
        assert!(s.model_rename_editing);
        assert_eq!(s.model_rename_input.text, "logo700");
        assert!(!s.model_rename_can_submit(), "unchanged name cannot submit");

        s.model_rename_input.text = "Logo 700".to_owned();
        assert!(s.model_rename_can_submit());

        // Error keeps edit mode open with the message visible.
        s.model_rename_busy = true;
        s.apply_model_rename((5, Err("conflict".to_owned())));
        assert!(!s.model_rename_busy);
        assert!(s.model_rename_editing);
        assert_eq!(s.model_rename_error.as_deref(), Some("conflict"));

        // Success updates the ready model, closes edit mode, and refreshes dashboard.
        s.model_rename_busy = true;
        s.apply_model_rename((
            5,
            Ok(Model {
                id: 5,
                name: "Logo 700".to_owned(),
                maintenance_interval: Some(20.0),
                last_maintenance: None,
                import_id: None,
            }),
        ));
        assert!(!s.model_rename_editing);
        assert_eq!(s.model_rename_error, None);
        let ModelDetailLoad::Ready(data) = &s.model_detail else {
            panic!("expected ready model");
        };
        assert_eq!(data.model.name, "Logo 700");
    }

    #[test]
    fn dashboard_activity_defaults_to_latest_day_and_guards_stale_day_loads() {
        use super::{DashboardData, DayFlightsLoad};
        use crate::db::stats::{ActivityDay, ActivitySummary, DailyStreaks, DashboardStats};
        use chrono::NaiveDate;
        use std::collections::BTreeMap;

        let (_db, mut s) = state_on("dashboard-activity-state");
        let d2025 = NaiveDate::from_ymd_opt(2025, 8, 12).unwrap();
        let d2026 = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();

        let mut days = BTreeMap::new();
        days.insert(
            d2025,
            ActivityDay { date: d2025, flight_count: 2, total_duration: 600, models: vec![] },
        );
        days.insert(
            d2026,
            ActivityDay { date: d2026, flight_count: 4, total_duration: 1200, models: vec![] },
        );

        let data = DashboardData {
            stats: DashboardStats {
                total_flights: 6,
                total_hours: 0.5,
                average_duration: 300.0,
                flights_this_month: 4,
                top_models: vec![],
            },
            activity: ActivitySummary {
                days,
                available_years: vec![2026, 2025, 2024, 2023, 2022, 2021],
                latest_active_date: Some(d2026),
                streaks: DailyStreaks { current_days: 1, best_days: 3 },
            },
            initial_day_flights: Some((d2026, vec![])),
        };

        assert!(s.apply_dashboard(Ok(data)));
        assert_eq!(s.dashboard_activity.selected_year, Some(2026));
        assert_eq!(s.dashboard_activity.selected_date, Some(d2026));
        assert!(matches!(s.dashboard_day_flights, DayFlightsLoad::Ready(d, _) if d == d2026));

        // Year paging clamps cleanly to available_years.len() - MAX_VISIBLE_ACTIVITY_YEARS (6 - 5 = 1).
        s.page_activity_years(5);
        assert_eq!(s.dashboard_activity.year_page_offset, 1);
        s.page_activity_years(-5);
        assert_eq!(s.dashboard_activity.year_page_offset, 0);

        // Switching to 2025 auto-selects 2025's latest active day without flashing Loading.
        s.select_activity_year(2025);
        assert_eq!(s.dashboard_activity.selected_year, Some(2025));
        assert_eq!(s.dashboard_activity.selected_date, Some(d2025));

        // Stale landing for 2026-12-19 is ignored while 2025-08-12 is selected.
        assert!(!s.apply_day_flights((d2026, Ok(vec![]))));
        // Landing for the active date 2025-08-12 updates the table.
        assert!(s.apply_day_flights((d2025, Ok(vec![]))));
        assert!(matches!(s.dashboard_day_flights, DayFlightsLoad::Ready(d, _) if d == d2025));
    }

    #[test]
    fn running_import_banner_updates_live_without_history_and_notifies_on_complete() {
        use super::{BannerTone, NotificationAction, Route};

        let (_db, mut s) = state_on("banner-running-import");
        s.route = Route::Dashboard;

        // Start a pipeline directly (without ever opening the Import screen).
        s.start_edgetx_pipeline(21, Vec::new(), false);
        assert_eq!(s.active_banners().len(), 1);
        assert_eq!(s.active_banners()[0].tone, BannerTone::Progress);

        // Progress events update the top banner even though `import_history` is empty.
        s.progress_queue.lock().unwrap().push(ImportProgressEvent {
            import_id: 21,
            message: Some("Reading Oxy5…".to_owned()),
            processed: Some(2),
            total: Some(5),
            warnings: None,
        });
        let mut tx = Tx::default();
        assert!(poll(&mut s, &mut tx));
        let banners = s.active_banners();
        assert_eq!(banners[0].detail.as_deref(), Some("Reading Oxy5…"));
        assert_eq!(banners[0].progress, Some((2, 5)));

        // Completing while on Dashboard replaces the progress banner with a Success banner.
        let run_id = s.running_cancels.get(&21).expect("run 21").0;
        s.pipeline_done(21, run_id, Ok(21));
        let banners = s.active_banners();
        assert_eq!(banners.len(), 1);
        assert_eq!(banners[0].tone, BannerTone::Success);

        // Clicking View opens Import chooser and clears the completion alert.
        s.handle_notification_action(NotificationAction::OpenImports);
        assert_eq!(s.route, Route::Import);
        assert_eq!(s.import_step, ImportStep::Chooser);
        assert!(s.active_banners().is_empty());
    }

    #[test]
    fn stopping_import_clears_banner_without_spurious_complete_notification() {
        use super::Route;

        let (_db, mut s) = state_on("banner-stop-import");
        s.route = Route::Dashboard;
        s.start_edgetx_pipeline(30, Vec::new(), false);
        let run_id = s.running_cancels.get(&30).expect("run 30").0;
        assert_eq!(s.active_banners().len(), 1);

        s.stop_import(30);
        assert!(s.active_banners().is_empty());

        // When the cancelled thread unwinds with Ok(30), no Success banner appears.
        s.pipeline_done(30, run_id, Ok(30));
        assert!(s.active_banners().is_empty());
    }

    #[test]
    fn device_connect_dismiss_disconnect_and_review_actions() {
        use super::{BannerTone, DetectedEdgeTxDevice, DeviceEvent, NotificationAction, Route};
        use std::path::PathBuf;

        let (_db, mut s) = state_on("banner-device-lifecycle");
        s.route = Route::Dashboard;

        let device = DetectedEdgeTxDevice {
            id: "/media/pilot/TX16S".to_owned(),
            label: "TX16S".to_owned(),
            mount_point: PathBuf::from("/media/pilot/TX16S"),
            logs_dir: PathBuf::from("/media/pilot/TX16S/LOGS"),
            sdcard_version: Some("2.10".to_owned()),
            log_files: vec![PathBuf::from(
                "/media/pilot/TX16S/LOGS/Logo700-2026-08-29-152349.csv",
            )],
        };

        s.device_event_queue
            .lock()
            .unwrap()
            .push(DeviceEvent::Connected(device.clone()));
        let mut tx = Tx::default();
        assert!(poll(&mut s, &mut tx));

        // Simulate the background scan landing with 1 new file.
        let scan_gen = s.device_scans_gen;
        let scan_new = super::EdgeTxScanPlan {
            new_files: device.log_files.clone(),
            ..Default::default()
        };
        assert!(s.apply_device_scans((scan_gen, vec![(device.id.clone(), scan_new.clone())])));

        let banners = s.active_banners();
        assert_eq!(banners.len(), 1);
        assert_eq!(banners[0].tone, BannerTone::Action);
        assert!(banners[0].title.contains("TX16S"));

        // When all files on the device are already imported, show "Up to date, no new flights".
        let scan_up_to_date = super::EdgeTxScanPlan {
            already_imported: vec![(device.log_files[0].clone(), 42)],
            ..Default::default()
        };
        assert!(s.apply_device_scans((scan_gen, vec![(device.id.clone(), scan_up_to_date)])));
        let up_to_date_banners = s.active_banners();
        assert_eq!(up_to_date_banners.len(), 1);
        assert_eq!(up_to_date_banners[0].tone, BannerTone::Success);
        assert_eq!(up_to_date_banners[0].title, "Up to date, no new flights");

        // Restore new-file scan and verify dismiss / disconnect / reconnect / review.
        assert!(s.apply_device_scans((scan_gen, vec![(device.id.clone(), scan_new.clone())])));

        // Dismiss hides the banner until unplugged and reconnected.
        s.handle_notification_action(NotificationAction::DismissDevice {
            device_id: device.id.clone(),
        });
        assert!(s.active_banners().is_empty());

        // Disconnect + reconnect prompts again once scanned.
        s.device_event_queue
            .lock()
            .unwrap()
            .push(DeviceEvent::Disconnected {
                device_id: device.id.clone(),
            });
        s.device_event_queue
            .lock()
            .unwrap()
            .push(DeviceEvent::Connected(device.clone()));
        let mut tx2 = Tx::default();
        assert!(poll(&mut s, &mut tx2));
        let gen2 = s.device_scans_gen;
        assert!(s.apply_device_scans((gen2, vec![(device.id.clone(), scan_new)])));
        assert_eq!(s.active_banners().len(), 1);

        // Review files opens the EdgeTX drop form pre-populated with the device's CSVs.
        s.handle_notification_action(NotificationAction::ReviewDeviceFiles {
            device_id: device.id.clone(),
        });
        assert_eq!(s.route, Route::Import);
        assert_eq!(s.import_step, ImportStep::EdgeTx);
        assert_eq!(s.edgetx_files.len(), 1);
        assert!(s.active_banners().is_empty());
    }

    #[test]
    fn model_delete_panel_defaults_to_transfer_and_cleans_navigation_on_success() {
        use super::{
            ModelDeleteMode, ModelDetailData, ModelDetailLoad, Route,
        };
        use crate::db::flights::Flight;
        use crate::db::models::{DeleteModelFlightsAction, Model, ModelRef};

        let (_db, mut s) = state_on("model-delete-ui");
        s.route = Route::ModelDetail(1);
        s.flights_model_filter = Some(1);
        s.nav_history.push(Route::Flights);
        s.nav_history.push(Route::FlightDetail(10));
        s.model_detail = ModelDetailLoad::Ready(ModelDetailData {
            model: Model {
                id: 1,
                name: "Logo 700".to_owned(),
                maintenance_interval: None,
                last_maintenance: None,
                import_id: None,
            },
            flights: vec![Flight {
                id: 10,
                date: Utc::now().naive_utc(),
                duration: 300,
                max_power: None,
                max_rpm: None,
                charge_used: None,
                model: ModelRef { id: 1, name: "Logo 700".to_owned() },
            }],
            photos: vec![],
            cover_image: None,
            other_models: vec![ModelRef { id: 2, name: "Oxy 3".to_owned() }],
            aliases: vec![],
        });

        s.toggle_model_delete_panel();
        assert!(s.model_delete_open);
        assert_eq!(s.model_delete_mode, ModelDeleteMode::Transfer);
        assert_eq!(s.model_delete_target_id, Some(2));
        assert!(s.model_delete_can_submit());

        // Switching to DeleteFlights and landing Ok skips FlightDetail in history and
        // clears the deleted model from flights_model_filter.
        s.set_model_delete_mode(ModelDeleteMode::DeleteFlights);
        assert!(s.apply_model_delete((
            1,
            DeleteModelFlightsAction::DeleteFlights { ignore_aliases: true },
            Ok(()),
        )));
        assert_eq!(s.route, Route::Flights);
        assert_eq!(s.flights_model_filter, None);
        assert!(!s.model_delete_open);
    }

    #[test]
    fn flight_reassign_landing_clears_busy_and_surfaces_errors() {
        use super::Route;

        let (_db, mut s) = state_on("flight-reassign-ui");
        s.route = Route::FlightDetail(7);
        s.flight_reassign_busy = true;

        assert!(s.apply_flight_reassign((7, Err("Model 99 not found".to_owned()))));
        assert!(!s.flight_reassign_busy);
        assert_eq!(s.flight_reassign_error.as_deref(), Some("Model 99 not found"));

        s.flight_reassign_busy = true;
        assert!(s.apply_flight_reassign((7, Ok(()))));
        assert!(!s.flight_reassign_busy);
        assert_eq!(s.flight_reassign_error, None);
    }

    #[test]
    fn appearance_settings_support_mode_paired_presets_custom_seeds_and_reset() {
        use super::Route;
        use crate::config::Config;
        use crate::ui::theme::{self, AppearanceMode, Rgb, SeedSlot, ThemeMode};

        let (_db, mut s) = state_on("appearance-settings");
        let mut tx = Tx::default();
        assert_eq!(s.config.appearance.mode, AppearanceMode::Dark);
        assert_eq!(s.resolved_mode(false), ThemeMode::Dark);
        assert!(!s.active_palette(false).is_light());

        // Switching to System follows the live `system_dark` flag.
        s.set_appearance_mode(AppearanceMode::System, &mut tx);
        assert_eq!(s.resolved_mode(true), ThemeMode::Dark);
        assert_eq!(s.resolved_mode(false), ThemeMode::Light);
        assert!(s.active_palette(false).is_light());
        assert!(!s.active_palette(true).is_light());

        // Choosing a built-in preset syncs both Dark and Light when neither is custom.
        s.set_appearance_preset(ThemeMode::Dark, theme::PRESET_GOOSKY);
        assert_eq!(s.config.appearance.dark.preset, theme::PRESET_GOOSKY);
        assert_eq!(s.config.appearance.light.preset, theme::PRESET_GOOSKY);
        assert_eq!(s.appearance_save_error, None);

        // Editing a Dark seed switches only Dark to Custom without altering Light.
        let custom_bg = Rgb::new(0x14, 0x18, 0x24);
        s.set_appearance_seed(ThemeMode::Dark, SeedSlot::Background, custom_bg, true);
        assert_eq!(s.config.appearance.dark.preset, theme::PRESET_CUSTOM);
        assert_eq!(
            s.config.appearance.resolved_seeds(ThemeMode::Dark).background,
            custom_bg
        );
        assert_eq!(s.config.appearance.light.preset, theme::PRESET_GOOSKY);
        assert_eq!(
            s.settings_hex_edit(ThemeMode::Dark, SeedSlot::Background).text,
            "#141824"
        );

        // Switching Light preset while Dark is Custom preserves Dark's custom seeds.
        s.set_appearance_preset(ThemeMode::Light, theme::PRESET_LOGO_700);
        assert_eq!(s.config.appearance.light.preset, theme::PRESET_LOGO_700);
        assert_eq!(s.config.appearance.dark.preset, theme::PRESET_CUSTOM);
        assert_eq!(
            s.config.appearance.resolved_seeds(ThemeMode::Dark).background,
            custom_bg
        );

        // Persisted state reloads cleanly.
        let reloaded = Config::load_from(s.config.data_dir.clone());
        assert_eq!(reloaded.appearance.mode, AppearanceMode::System);
        assert_eq!(reloaded.appearance.dark.preset, theme::PRESET_CUSTOM);
        assert_eq!(
            reloaded.appearance.resolved_seeds(ThemeMode::Dark).background,
            custom_bg
        );
        assert_eq!(reloaded.appearance.light.preset, theme::PRESET_LOGO_700);

        // Live hex typing on Settings updates seeds and switches to Custom.
        s.route = Route::Settings;
        s.settings_hex_edit_mut(ThemeMode::Light, SeedSlot::Primary)
            .text = "#ff2288".to_owned();
        assert!(s.sync_settings_hex_edits());
        assert_eq!(s.config.appearance.light.preset, theme::PRESET_CUSTOM);
        assert_eq!(
            s.config.appearance.resolved_seeds(ThemeMode::Light).primary,
            Rgb::new(0xff, 0x22, 0x88)
        );

        // Card surface derives automatically from custom Background until overridden.
        assert_eq!(s.config.appearance.resolved_seeds(ThemeMode::Dark).card, None);
        assert_eq!(
            s.settings_hex_edit(ThemeMode::Dark, SeedSlot::Card).text,
            s.config
                .appearance
                .resolved_seeds(ThemeMode::Dark)
                .effective_card()
                .to_hex()
        );

        // Disabling derive locks Card to an explicit color; setting a custom Card persists.
        let custom_card = Rgb::new(0x1e, 0x24, 0x36);
        s.set_card_derive_from_background(ThemeMode::Dark, false);
        assert!(s.config.appearance.resolved_seeds(ThemeMode::Dark).card.is_some());
        s.set_appearance_seed(ThemeMode::Dark, SeedSlot::Card, custom_card, true);
        assert_eq!(
            s.config.appearance.resolved_seeds(ThemeMode::Dark).card,
            Some(custom_card)
        );

        // Re-enabling derive clears the explicit Card override while keeping custom Background.
        s.set_card_derive_from_background(ThemeMode::Dark, true);
        assert_eq!(s.config.appearance.resolved_seeds(ThemeMode::Dark).card, None);
        assert_eq!(s.config.appearance.dark.preset, theme::PRESET_CUSTOM);

        // Border derives automatically until overridden, then persists cleanly.
        let custom_border = Rgb::new(0x4a, 0x55, 0x78);
        assert_eq!(s.config.appearance.resolved_seeds(ThemeMode::Dark).border, None);
        s.set_border_derive(ThemeMode::Dark, false);
        assert!(s.config.appearance.resolved_seeds(ThemeMode::Dark).border.is_some());
        s.set_appearance_seed(ThemeMode::Dark, SeedSlot::Border, custom_border, true);
        assert_eq!(
            s.config.appearance.resolved_seeds(ThemeMode::Dark).border,
            Some(custom_border)
        );
        s.set_border_derive(ThemeMode::Dark, true);
        assert_eq!(s.config.appearance.resolved_seeds(ThemeMode::Dark).border, None);

        // Resetting Light restores Logo 700 defaults while leaving Dark custom intact.
        s.reset_appearance_mode(ThemeMode::Light);
        assert_eq!(s.config.appearance.light.preset, theme::PRESET_LOGO_700);
        assert_eq!(s.config.appearance.dark.preset, theme::PRESET_CUSTOM);

        // Font family & font size updates apply live to active_palette and persist.
        s.set_appearance_font(theme::FontFamily::Mono);
        s.set_appearance_font_size(theme::FontSize::Large);
        let pal = s.active_palette(true);
        assert_eq!(pal.typography.family, theme::FontFamily::Mono);
        assert_eq!(pal.typography.size, theme::FontSize::Large);
        let reloaded_font = Config::load_from(s.config.data_dir.clone());
        assert_eq!(reloaded_font.appearance.font, theme::FontFamily::Mono);
        assert_eq!(reloaded_font.appearance.font_size, theme::FontSize::Large);
    }
}
