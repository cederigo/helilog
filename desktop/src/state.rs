//! App state, navigation, and latest-wins background request plumbing.
//!
//! Async pattern: views call [`State::request_*`] helpers, which hand a blocking closure
//! to [`rune::Latest`]; it runs on the shared worker pool. [`poll`] drains finished
//! answers each frame and applies the newest one only.
//!
//! Each independent data source gets its own `Latest` slot: latest-wins is per slot, so
//! sharing one slot between the dashboard and the connection test would silently drop
//! whichever answer was overtaken.
//!
//! Data sources: the dashboard reads the app's own SQLite db (see [`crate::db`]) — one
//! fresh connection per request, WAL mode so readers never block a writer. The HTTP
//! client ([`crate::api::Api`]) survives only for the Settings connection smoke test.
//!
//! The import screens add three more sources ([`State::import_action`],
//! [`State::import_poll`], [`State::import_history_latest`]) plus a poll schedule:
//! while an import row is `running` the progress/history screens re-request it via
//! [`Tx::wake_after`](rune::Tx::wake_after) ticks (500 ms / 2000 ms), mirroring the
//! web's `refetchInterval`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rune::{Latest, TextEdit, Tx};

use crate::api::Api;
use crate::config::Config;
use crate::db::{self, batteries, flights, stats};
use crate::db::imports::{ImportRecord, ImportStatus};
use crate::import::service;

/// Top-level screens of the app.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Dashboard,
    Flights,
    Models,
    Batteries,
    Import,
    Settings,
}

impl Route {
    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Flights => "Flights",
            Self::Models => "Models",
            Self::Batteries => "Batteries",
            Self::Import => "Import",
            Self::Settings => "Settings",
        }
    }
}

/// Everything the dashboard screen renders, bundled into one background request so a
/// single `Latest` slot stays consistent (stats, recent flights, and batteries all
/// describe the same moment).
pub struct DashboardData {
    pub stats: stats::DashboardStats,
    pub recent_flights: Vec<flights::Flight>,
    /// Most-used first; the db sorts, so the screen just takes the head.
    pub batteries: Vec<batteries::BatteryWithUsage>,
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
/// (`ImportFlight.tsx`'s nested routes).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportStep {
    /// Source picker + import history (the web's `/import` index).
    #[default]
    Chooser,
    /// Manual entry form (the web's `/import/manual`).
    Manual,
    /// EdgeTX drop form (the web's `/import/edgetx`).
    EdgeTx,
    /// Progress of the active import (the web's `ImportProgress`).
    Progress,
    /// Result of a completed import (the web's `/import/result`).
    Result,
}

/// Which background import work a [`FetchOutcome::ImportAction`] result belongs to.
/// The result's `i64` is the affected import id: the new row for [`EdgeTxStart`](Self::EdgeTxStart),
/// the target row for the rest (`0` for [`Manual`](Self::Manual), which creates no row).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ImportActionKind {
    /// Save the manual entry form as a flight (no import row).
    Manual,
    /// Start an EdgeTX import: create the row + save the raw files.
    EdgeTxStart,
    /// Run parse → persist for the given (already started) import.
    EdgeTxPipeline(i64),
    /// Re-import the given row (delete its entities, re-run the pipeline).
    Reimport(i64),
    /// Delete the given row (and its raw files).
    Delete(i64),
}

/// What a background request returned, tagged so `poll` can route it to the right state.
pub enum FetchOutcome {
    /// `GET /api/models` → number of models; also serves as the connection smoke test.
    Models(Result<usize, String>),
    /// The bundled dashboard fetch.
    Dashboard(Result<DashboardData, String>),
    /// An import action's result, tagged with which action it was.
    ImportAction((ImportActionKind, Result<i64, String>)),
    /// One poll of the active import's row (progress screen).
    ImportPoll(Result<Option<ImportRecord>, String>),
    /// The import history list (chooser screen).
    ImportHistory(Result<Vec<ImportRecord>, String>),
}

pub struct State {
    pub route: Route,
    pub config: Config,
    /// The HTTP client for the configured base URL, rebuilt when the URL changes.
    /// Only the Settings connection smoke test uses it — every data source reads
    /// the local db.
    pub api: Option<Api>,
    /// `None` until the first connection test lands; `Some(Ok(n))` / `Some(Err(msg))` after.
    pub ping: Option<Result<usize, String>>,
    pub dashboard: DashboardLoad,
    pub latest: Latest<FetchOutcome>,
    /// Dedicated slot for the dashboard fetch (latest-wins is per slot).
    pub dashboard_latest: Latest<FetchOutcome>,

    // -- Import screens ------------------------------------------------------
    /// Which step of the import screen is shown.
    pub import_step: ImportStep,
    /// The import the progress/result screens track (`Some` once an EdgeTX import starts).
    pub active_import: Option<i64>,
    /// Latest snapshot of the active import's row (progress + result screens).
    pub import_record: Option<ImportRecord>,
    /// True once the active import's pipeline request landed (success or failure);
    /// stops the row poll when the row somehow never reached a terminal state.
    pub active_pipeline_done: bool,
    /// Error of the active import's pipeline request, when the row itself could not
    /// be failed (double failure) — the progress screen shows it as a fallback.
    pub active_pipeline_err: Option<String>,
    /// History rows for the chooser screen (newest first).
    pub import_history: Vec<ImportRecord>,
    /// True while the *first* history fetch is in flight (the card stays hidden,
    /// like the web's `isPending` early return; refetches keep showing the old rows).
    pub import_history_loading: bool,
    /// Error from the last import action or form (manual flight, create, reimport,
    /// delete, history list); cleared whenever the step changes.
    pub import_error: Option<String>,
    /// True while a re-import/delete background request runs (disables the
    /// history table's action buttons, like the web's `isPending`).
    pub import_busy: bool,
    /// The row whose delete confirmation is armed (two-step confirm — the web
    /// uses `window.confirm`, which has no native counterpart here).
    pub pending_delete: Option<i64>,
    /// True while a manual flight save is in flight (disables the manual form).
    pub manual_saving: bool,
    /// Manual entry form fields.
    pub manual_model: TextEdit,
    pub manual_date: TextEdit,
    pub manual_minutes: TextEdit,
    pub manual_seconds: TextEdit,
    /// EdgeTX drop form: chosen CSV paths (csv-filtered, deduped by name, like
    /// the web's `EdgetxDropForm`).
    pub edgetx_files: Vec<PathBuf>,
    /// Whether the drop zone is hovered during a drag (highlight the border).
    pub edgetx_hover: bool,

    /// Dedicated slot for import actions (create/reimport/delete/manual).
    pub import_action: Latest<FetchOutcome>,
    /// Dedicated slot for the active import's row poll.
    pub import_poll: Latest<FetchOutcome>,
    /// Dedicated slot for the history list.
    pub import_history_latest: Latest<FetchOutcome>,
    /// Guard against queuing a poll request every frame while one is in flight.
    import_poll_pending: bool,
    history_poll_pending: bool,
}

impl State {
    pub fn new(config: Config) -> Self {
        Self {
            route: Route::default(),
            config,
            api: None,
            ping: None,
            dashboard: DashboardLoad::default(),
            latest: Latest::default(),
            dashboard_latest: Latest::default(),
            import_step: ImportStep::default(),
            active_import: None,
            import_record: None,
            active_pipeline_done: false,
            active_pipeline_err: None,
            import_history: Vec::new(),
            import_history_loading: false,
            import_error: None,
            import_busy: false,
            pending_delete: None,
            manual_saving: false,
            manual_model: TextEdit::default(),
            manual_date: TextEdit::default(),
            manual_minutes: TextEdit::default(),
            manual_seconds: TextEdit::default(),
            edgetx_files: Vec::new(),
            edgetx_hover: false,
            import_action: Latest::default(),
            import_poll: Latest::default(),
            import_history_latest: Latest::default(),
            import_poll_pending: false,
            history_poll_pending: false,
        }
    }

    /// The API client for the configured base URL, rebuilding it when the URL changed.
    fn ensure_api(&mut self) -> Result<Api, String> {
        let base = self.config.api_base_url.trim_end_matches('/');
        if self.api.as_ref().map(Api::base_url) != Some(base) {
            self.api = Some(Api::new(base).map_err(|err| err.to_string())?);
        }
        Ok(self.api.clone().expect("api set above"))
    }

    /// Kick a connection smoke test against the configured API base URL.
    pub fn test_connection(&mut self) {
        let api = match self.ensure_api() {
            Ok(api) => api,
            Err(err) => {
                self.ping = Some(Err(err));
                return;
            }
        };
        self.latest.request((), move |_| {
            let outcome = api.list_models().map(|models| models.len()).map_err(|err| err.to_string());
            FetchOutcome::Models(outcome)
        });
    }

    /// Start the dashboard fetch unless it already ran or is running.
    pub fn ensure_dashboard_started(&mut self) {
        if self.route == Route::Dashboard && matches!(self.dashboard, DashboardLoad::Idle) {
            self.refresh_dashboard();
        }
    }

    /// (Re)fetch everything the dashboard screen shows from the local db.
    pub fn refresh_dashboard(&mut self) {
        let db_path = self.config.db_path.clone();
        self.dashboard = DashboardLoad::Loading;
        self.dashboard_latest.request((), move |_| {
            let outcome = (|| -> Result<DashboardData, String> {
                // Fresh connection per request (WAL: reads never block a writer);
                // migrations ran once at startup, so no migration work here.
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                let stats = stats::dashboard_stats(&mut conn).map_err(|err| err.to_string())?;
                let recent_flights =
                    flights::find_recent(&mut conn).map_err(|err| err.to_string())?;
                let batteries =
                    batteries::find_all_with_usage(&mut conn).map_err(|err| err.to_string())?;
                Ok(DashboardData { stats, recent_flights, batteries })
            })();
            FetchOutcome::Dashboard(outcome)
        });
    }

    // -- Import screens ------------------------------------------------------

    /// Enter the import screen at the chooser step (the nav's "Log flight" / the
    /// dashboard's header button) and fetch the history.
    pub fn open_import(&mut self) {
        self.route = Route::Import;
        self.go_step(ImportStep::Chooser);
        self.refresh_history();
    }

    /// The import screen's "← Back": chooser → dashboard (the web's `navigate(-1)`
    /// has no history stack here), any other step → chooser.
    pub fn import_back(&mut self) {
        if self.import_step == ImportStep::Chooser {
            self.go_step(ImportStep::Chooser);
            self.route = Route::Dashboard;
        } else {
            self.go_step(ImportStep::Chooser);
        }
    }

    /// Switch the import step, clearing the per-screen error and the delete confirm.
    fn go_step(&mut self, step: ImportStep) {
        self.import_step = step;
        self.import_error = None;
        self.pending_delete = None;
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
        if self.manual_saving || !self.manual_can_submit() {
            return;
        }
        let Some(date) = service::parse_manual_date(&self.manual_date.text) else {
            self.import_error =
                Some("Enter a valid date: YYYY-MM-DD or YYYY-MM-DD HH:MM".to_owned());
            return;
        };
        let db_path = self.config.db_path.clone();
        let model = self.manual_model.text.trim().to_owned();
        let duration = self.manual_duration_seconds();
        self.manual_saving = true;
        self.import_error = None;
        self.import_action.request((), move |_| {
            let outcome = service::create_manual_flight(&db_path, &model, date, duration)
                .map(|()| 0)
                .map_err(|err| err.to_string());
            FetchOutcome::ImportAction((ImportActionKind::Manual, outcome))
        });
    }

    /// Start the EdgeTX import with the chosen files (background): phase 1 creates
    /// the row + saves the raw files and returns the id, phase 2 (fired from the
    /// id's landing) runs parse → persist while the row poll shows progress.
    pub fn submit_edgetx(&mut self) {
        if self.edgetx_files.is_empty() {
            return;
        }
        let config = self.config.clone();
        let files = self.edgetx_files.clone();
        self.import_error = None;
        self.import_action.request((), move |_| {
            let outcome = service::start_edge_tx_import(&config, &files)
                .map_err(|err| err.to_string());
            FetchOutcome::ImportAction((ImportActionKind::EdgeTxStart, outcome))
        });
    }

    /// Re-import a history row (background): the row goes back to `running`, the
    /// history poll shows it, and the final counts land with the list refresh.
    pub fn reimport_import(&mut self, id: i64) {
        if self.import_busy {
            return;
        }
        let config = self.config.clone();
        self.import_busy = true;
        self.import_error = None;
        self.import_action.request((), move |_| {
            let outcome =
                service::reimport(&config, id).map(|()| id).map_err(|err| err.to_string());
            FetchOutcome::ImportAction((ImportActionKind::Reimport(id), outcome))
        });
    }

    /// Delete a history row (background): the row cascades to its flights →
    /// telemetry, models and batteries; the raw-files directory goes best effort.
    pub fn delete_import(&mut self, id: i64) {
        if self.import_busy {
            return;
        }
        let config = self.config.clone();
        self.import_busy = true;
        self.import_error = None;
        self.import_action.request((), move |_| {
            let outcome =
                service::delete_import(&config, id).map(|()| id).map_err(|err| err.to_string());
            FetchOutcome::ImportAction((ImportActionKind::Delete(id), outcome))
        });
    }

    /// Arm (first click) or disarm (cancel) a row's delete confirmation.
    pub fn toggle_delete_confirm(&mut self, id: i64) {
        self.pending_delete =
            if self.pending_delete == Some(id) { None } else { Some(id) };
    }

    /// Open the manual entry form (the source picker's first card).
    pub fn open_manual(&mut self) {
        self.go_step(ImportStep::Manual);
    }

    /// Open the EdgeTX drop form (the source picker's second card).
    pub fn open_edgetx(&mut self) {
        self.go_step(ImportStep::EdgeTx);
    }

    /// Leave a failed progress screen and start over on the drop form (the web's
    /// `onRetry`); the chosen files stay selected.
    pub fn retry_import(&mut self) {
        self.active_import = None;
        self.import_record = None;
        self.active_pipeline_done = false;
        self.active_pipeline_err = None;
        self.go_step(ImportStep::EdgeTx);
    }

    /// Leave the result screen for another import (the web's "Import more").
    pub fn import_more(&mut self) {
        self.active_import = None;
        self.import_record = None;
        self.active_pipeline_done = false;
        self.active_pipeline_err = None;
        self.go_step(ImportStep::Chooser);
        self.refresh_history();
    }

    /// Leave the result screen for the dashboard (the web's "View flights" → `/`).
    pub fn view_flights(&mut self) {
        self.active_import = None;
        self.import_record = None;
        self.active_pipeline_done = false;
        self.active_pipeline_err = None;
        self.go_step(ImportStep::Chooser);
        self.route = Route::Dashboard;
        self.refresh_dashboard();
    }

    /// Add dropped/picked paths to the EdgeTX drop form: keep CSV files, recursing
    /// into dropped folders (the web's `filesFromDataTransfer` walks the entry API's
    /// folders), deduped by file name. The directory walk reads metadata only, so
    /// it stays cheap enough for the UI thread.
    pub fn add_edgetx_paths(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if path.is_dir() {
                collect_csv_files(path, &mut self.edgetx_files);
            } else if is_csv_path(path) {
                push_unique_by_name(&mut self.edgetx_files, path.clone());
            }
        }
    }

    /// Remove one file from the drop form's list.
    pub fn remove_edgetx_file(&mut self, index: usize) {
        if index < self.edgetx_files.len() {
            self.edgetx_files.remove(index);
        }
    }

    /// Empty the drop form's list (the web's "Clear all").
    pub fn clear_edgetx_files(&mut self) {
        self.edgetx_files.clear();
    }

    /// (Re)fetch the import history list. The first fetch hides the card until it
    /// lands (`import_history_loading`); later refetches keep showing the old rows.
    pub fn refresh_history(&mut self) {
        let db_path = self.config.db_path.clone();
        if self.import_history.is_empty() {
            self.import_history_loading = true;
        }
        self.history_poll_pending = true;
        self.import_history_latest.request((), move |_| {
            let outcome = (|| -> Result<Vec<ImportRecord>, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                db::imports::list(&mut conn).map_err(|err| err.to_string())
            })();
            FetchOutcome::ImportHistory(outcome)
        });
    }

    /// Request one poll of the active import's row (progress screen).
    fn poll_import_row(&mut self) {
        let Some(import_id) = self.active_import else { return };
        let db_path = self.config.db_path.clone();
        self.import_poll_pending = true;
        self.import_poll.request(import_id, move |_| {
            let outcome = (|| -> Result<Option<ImportRecord>, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                db::imports::find(&mut conn, import_id).map_err(|err| err.to_string())
            })();
            FetchOutcome::ImportPoll(outcome)
        });
    }

    /// Apply one import-action result; returns whether the view should re-render.
    fn apply_import_action(
        &mut self,
        (kind, result): (ImportActionKind, Result<i64, String>),
        tx: &mut Tx,
    ) -> bool {
        match kind {
            ImportActionKind::Manual => {
                self.manual_saving = false;
                match result {
                    Ok(_) => {
                        self.manual_model.text.clear();
                        self.manual_date.text.clear();
                        self.manual_minutes.text.clear();
                        self.manual_seconds.text.clear();
                        self.import_step = ImportStep::Chooser;
                        self.refresh_dashboard();
                    }
                    Err(err) => self.import_error = Some(err),
                }
            }
            ImportActionKind::EdgeTxStart => match result {
                Ok(import_id) => {
                    self.import_error = None;
                    self.active_import = Some(import_id);
                    self.import_record = None;
                    self.active_pipeline_done = false;
                    self.active_pipeline_err = None;
                    self.import_step = ImportStep::Progress;
                    // Phase 2 in the background; poll the row from the next frame on.
                    let config = self.config.clone();
                    self.import_action.request(import_id, move |import_id| {
                        let outcome = service::run_edge_tx_pipeline(&config, import_id)
                            .map(|()| import_id)
                            .map_err(|err| err.to_string());
                        FetchOutcome::ImportAction((ImportActionKind::EdgeTxPipeline(import_id), outcome))
                    });
                    self.poll_import_row();
                    tx.wake_after(Duration::ZERO);
                }
                Err(err) => {
                    // Stay on the drop form with the error (the web keeps the form
                    // up and shows a destructive alert).
                    self.import_error = Some(err);
                }
            },
            ImportActionKind::EdgeTxPipeline(import_id) => {
                self.active_pipeline_done = true;
                if let Err(err) = &result {
                    self.active_pipeline_err = Some(err.clone());
                }
                // One more poll to catch the row's terminal state (complete →
                // result screen, error → error alert).
                debug_assert_eq!(self.active_import, Some(import_id));
                self.poll_import_row();
                tx.wake_after(Duration::ZERO);
            }
            ImportActionKind::Reimport(_) => {
                self.import_busy = false;
                if let Err(err) = result {
                    self.import_error = Some(err);
                }
                self.refresh_history();
            }
            ImportActionKind::Delete(_) => {
                self.import_busy = false;
                self.pending_delete = None;
                if let Err(err) = result {
                    self.import_error = Some(err);
                }
                self.refresh_history();
            }
        }
        true
    }

    /// Apply one row poll; returns whether the view should re-render.
    fn apply_import_poll(&mut self, result: Result<Option<ImportRecord>, String>) -> bool {
        match result {
            Ok(Some(record)) => {
                let status = record.status;
                self.import_record = Some(record);
                if status == ImportStatus::Complete {
                    // Complete → result screen; Error stays on the progress screen
                    // (its error alert). Both stop the poll: the schedule only keeps
                    // going while the row is `running`.
                    self.import_step = ImportStep::Result;
                }
                // Any landed snapshot re-renders: the progress bar moved, or the
                // terminal state arrived.
                true
            }
            // The row vanished (deleted out from under us) — leave the progress screen.
            Ok(None) => {
                self.active_import = None;
                if self.import_step == ImportStep::Progress {
                    self.go_step(ImportStep::Chooser);
                }
                true
            }
            // Transient db error: keep the last snapshot, retry on the next tick.
            Err(_) => false,
        }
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
                false
            }
        }
    }
}

/// Drain finished background requests; returns whether the view should re-render.
pub fn poll(state: &mut State, tx: &mut Tx) -> bool {
    state.ensure_dashboard_started();
    let mut changed = false;
    if let Some(FetchOutcome::Models(result)) = state.latest.take() {
        state.ping = Some(result);
        changed = true;
    }
    if let Some(FetchOutcome::Dashboard(result)) = state.dashboard_latest.take() {
        state.dashboard = match result {
            Ok(data) => DashboardLoad::Ready(data),
            Err(err) => DashboardLoad::Error(err),
        };
        changed = true;
    }
    if let Some(FetchOutcome::ImportAction(outcome)) = state.import_action.take() {
        changed |= state.apply_import_action(outcome, tx);
    }
    if let Some(FetchOutcome::ImportPoll(outcome)) = state.import_poll.take() {
        state.import_poll_pending = false;
        changed |= state.apply_import_poll(outcome);
    }
    if let Some(FetchOutcome::ImportHistory(outcome)) = state.import_history_latest.take() {
        state.history_poll_pending = false;
        changed |= state.apply_import_history(outcome);
    }

    // Schedule the next poll tick while something is running (the web's
    // `refetchInterval`: 500 ms on the progress screen, 2 s on the history table).
    if state.route == Route::Import {
        match state.import_step {
            ImportStep::Progress if state.active_import.is_some() => {
                let running = state
                    .import_record
                    .as_ref()
                    .is_none_or(|record| record.status == ImportStatus::Running);
                if running && !state.active_pipeline_done && !state.import_poll_pending {
                    state.poll_import_row();
                    tx.wake_after(Duration::from_millis(500));
                }
            }
            ImportStep::Chooser => {
                let any_running = state
                    .import_history
                    .iter()
                    .any(|record| record.status == ImportStatus::Running);
                if any_running && !state.history_poll_pending {
                    state.refresh_history();
                    tx.wake_after(Duration::from_millis(2000));
                }
            }
            _ => {}
        }
    }
    changed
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

/// EdgeTX writes `<MODEL NAME>-YYYY-MM-DD-HHMMSS.csv`; the parser skips any file
/// that does not match this, so the drop form warns about them up front (the web's
/// `isEdgetxName`). The model part is any non-empty text — dashes included.
pub fn is_edgetx_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".csv") else { return false };
    // stem = `<model>-YYYY-MM-DD-HHMMSS`: split off the four date chunks and
    // require the model part to be non-empty, like the regex's leading `.+`.
    let parts: Vec<&str> = stem.split('-').collect();
    if parts.len() < 5 {
        return false;
    }
    let split = parts.len() - 4;
    if parts[..split].join("-").is_empty() {
        return false;
    }
    [
        (parts[split], 4),
        (parts[split + 1], 2),
        (parts[split + 2], 2),
        (parts[split + 3], 6),
    ]
    .iter()
    .all(|(part, len)| part.len() == *len && part.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::is_edgetx_name;

    #[test]
    fn edgetx_names_match_the_parser_pattern() {
        assert!(is_edgetx_name("Logo 700-2026-12-20-143059.csv"));
        assert!(is_edgetx_name("logo-2026-01-02-030405.CSV"));
        // The model name may itself contain dashes.
        assert!(is_edgetx_name("Logo 700X-Team-2026-12-20-143059.csv"));
    }

    #[test]
    fn other_names_are_flagged() {
        assert!(!is_edgetx_name("logo.csv"));
        assert!(!is_edgetx_name("Logo 700-2026-12-20.csv"));
        assert!(!is_edgetx_name("Logo 700-26-12-20-143059.csv")); // 2-digit year
        assert!(!is_edgetx_name("-2026-12-20-143059.csv")); // empty model name
        assert!(!is_edgetx_name("notes.txt"));
        assert!(!is_edgetx_name("2026-12-20-143059.csv")); // no model part
        // Digit-only pattern, like the web regex: calendar-invalid parts still match.
        assert!(is_edgetx_name("Logo 700-2026-13-20-143059.csv"));
    }
}
