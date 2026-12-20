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
//! The import screens add five more `Latest` sources. Import progress is *pushed*,
//! not polled: each running pipeline pushes throttled snapshots onto
//! [`State::progress_queue`] and wakes the app (via the
//! [`ProgressSink`](crate::import::progress::ProgressSink) it carries); [`poll`]
//! drains the queue and applies each snapshot to its row.
//!
//! The history table *is* the import progress UI — there is no separate progress
//! or result screen. A running row offers **Stop** (cooperative cancellation via
//! the run's token in [`State::running_cancels`]; the pipeline unwinds at its
//! next checkpoint and stops pushing), a stopped or errored row **Start again**,
//! and live events show each row's message / processed / total until it flips to
//! counts or an error.
//!
//! Slot layout — `Latest::request` supersedes earlier requests and drops their
//! answers (the work itself keeps running), so every slot is guarded against
//! superseding a landing that still matters:
//!
//! - [`State::import_action`] — the fast form actions (manual save, EdgeTX/VBar
//!   phase 1); the three saving flags are cross-checked, so two can never
//!   overlap on the slot.
//! - [`State::import_pipeline`] — the import work: phase-2 pipelines and
//!   re-imports ("Start again"/"Re-import"), serialized through
//!   [`State::pipeline_busy`] (reserved at submit, cleared at the landing).
//! - [`State::import_stop`] — the Stop confirmation write; its own slot
//!   because a Stop must never supersede an in-flight pipeline's landing.
//! - [`State::import_delete`] — deletes, serialized through
//!   [`State::delete_busy`]; own slot so a delete never supersedes other
//!   landings (and a double confirm can't supersede itself).
//! - [`State::import_history_latest`] — the history list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{Latest, TextEdit, Tx, Waker};

use crate::api::Api;
use crate::config::Config;
use crate::db::{self, batteries, flights, stats};
use crate::db::imports::{ImportRecord, ImportStatus};
use crate::import::progress::{ImportProgressEvent, ProgressSink};
use crate::import::service;
use crate::import::vbar::VbarCredentials;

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

/// Which background import work a [`FetchOutcome::ImportAction`] result belongs to.
/// The result's `i64` is the affected import id: the new row for
/// [`EdgeTxStart`](Self::EdgeTxStart) / [`VbarStart`](Self::VbarStart), the target
/// row for the rest (`0` for [`Manual`](Self::Manual), which creates no row).
/// The kind also says which slot the result arrived on — kinds are unique per
/// slot, so [`State::poll`] can route every slot's answer through one handler.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ImportActionKind {
    /// Save the manual entry form as a flight (no import row).
    Manual,
    /// Start an EdgeTX import: create the row + save the raw files.
    EdgeTxStart,
    /// Run parse → persist for the given (already started) import.
    EdgeTxPipeline(i64),
    /// Start a VBar Cloud import: create the row + record its directory (the
    /// flights are downloaded by [`VbarPipeline`](Self::VbarPipeline)).
    VbarStart,
    /// Run the VBar Cloud pipeline (login → download → parse → persist) for the
    /// given (already started) import.
    VbarPipeline(i64),
    /// Re-import the given VBar row with fresh credentials (delete its entities,
    /// re-run the pipeline).
    VbarReimport(i64),
    /// Re-import the given row (delete its entities, re-run the pipeline).
    Reimport(i64),
    /// Stop the given run: set its cancel token and confirm the `stopped` write.
    Stop(i64),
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
    /// True while a VBar start/re-import background request runs (disables the
    /// credentials form's submit button, like the web's `isPending`).
    pub vbar_saving: bool,
    /// True while import work runs on [`State::import_pipeline`]: a fresh
    /// import's phase 2 or a re-import ("Start again"/"Re-import"). Reserved
    /// at submit, cleared at the work's landing — one at a time, because the
    /// slot's latest-wins supersession would drop the running work's landing.
    pub pipeline_busy: bool,
    /// True while a delete request runs on [`State::import_delete`].
    pub delete_busy: bool,
    /// Cancel tokens of the runs this process started, keyed by import id.
    /// The presence of a token is what makes a running row's **Stop**
    /// available: [`State::stop_import`] sets it, and every reporter
    /// checkpoint checks it (see [`crate::import::progress`]).
    running_cancels: HashMap<i64, Arc<AtomicBool>>,
    /// Live progress snapshots pushed by running pipelines (see
    /// [`ProgressSink`](crate::import::progress::ProgressSink)); [`poll`] drains
    /// the queue and applies each snapshot to its row, so a running row re-renders
    /// the moment a checkpoint lands — no poll tick in between.
    progress_queue: Arc<Mutex<Vec<ImportProgressEvent>>>,
    /// The app's waker (set in `AppSpec::setup`), handed to every pipeline's sink
    /// so a pushed snapshot wakes [`poll`] immediately.
    waker: Option<Waker>,

    /// Dedicated slot for the fast form actions (manual save, phase 1 starts);
    /// the saving flags are cross-checked so no landing is superseded.
    pub import_action: Latest<FetchOutcome>,
    /// Dedicated slot for import work (phase-2 pipelines, re-imports),
    /// serialized through [`State::pipeline_busy`].
    pub import_pipeline: Latest<FetchOutcome>,
    /// Dedicated slot for the Stop confirmation write — its own slot so a Stop
    /// never supersedes an in-flight pipeline's landing.
    pub import_stop: Latest<FetchOutcome>,
    /// Dedicated slot for deletes, serialized through [`State::delete_busy`].
    pub import_delete: Latest<FetchOutcome>,
    /// Dedicated slot for the history list.
    pub import_history_latest: Latest<FetchOutcome>,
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
            import_history: Vec::new(),
            import_history_loading: false,
            import_error: None,
            pending_delete: None,
            manual_saving: false,
            edgetx_saving: false,
            manual_model: TextEdit::default(),
            manual_date: TextEdit::default(),
            manual_minutes: TextEdit::default(),
            manual_seconds: TextEdit::default(),
            edgetx_files: Vec::new(),
            edgetx_hover: false,
            vbar_username: TextEdit::default(),
            vbar_password: TextEdit::default(),
            vbar_description: TextEdit::default(),
            vbar_reimport_id: None,
            vbar_run_creds: None,
            vbar_saving: false,
            pipeline_busy: false,
            delete_busy: false,
            running_cancels: HashMap::new(),
            progress_queue: Arc::new(Mutex::new(Vec::new())),
            waker: None,
            import_action: Latest::default(),
            import_pipeline: Latest::default(),
            import_stop: Latest::default(),
            import_delete: Latest::default(),
            import_history_latest: Latest::default(),
        }
    }

    /// Store the app's waker (set in `AppSpec::setup`): it rides into every
    /// pipeline's progress sink, so a pushed snapshot wakes [`poll`] immediately.
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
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
    /// has no history stack here), any other step → chooser (with a history
    /// refresh — the table may have moved while the form was open).
    pub fn import_back(&mut self) {
        let from_chooser = self.import_step == ImportStep::Chooser;
        self.go_step(ImportStep::Chooser);
        if from_chooser {
            self.route = Route::Dashboard;
        } else {
            self.refresh_history();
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
        if self.import_action_busy() || !self.manual_can_submit() {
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
    /// the row + saves the raw files and returns the id; phase 2 (fired from the
    /// id's landing) runs parse → persist while the history table shows the row's
    /// progress live. The work slot is reserved here ([`State::pipeline_busy`])
    /// so nothing else can take it before phase 2 starts.
    pub fn submit_edgetx(&mut self) {
        if self.import_action_busy() || self.pipeline_busy || self.edgetx_files.is_empty() {
            return;
        }
        let config = self.config.clone();
        let files = self.edgetx_files.clone();
        self.import_error = None;
        self.edgetx_saving = true;
        self.pipeline_busy = true;
        self.import_action.request((), move |_| {
            let outcome = service::start_edge_tx_import(&config, &files)
                .map_err(|err| err.to_string());
            FetchOutcome::ImportAction((ImportActionKind::EdgeTxStart, outcome))
        });
    }

    /// "Start again" / "Re-import" a history row (background, non-VBar): delete
    /// its entities, reset the row and re-run the pipeline on the saved raw
    /// files. The row flips to `running` optimistically (the reset lands a
    /// moment later inside the request), and the run gets a cancel token so
    /// its **Stop** is available right away.
    pub fn reimport_import(&mut self, id: i64) {
        if self.pipeline_busy {
            return;
        }
        let config = self.config.clone();
        self.pipeline_busy = true;
        self.import_error = None;
        self.mark_row_running(id);
        let cancel = self.track_cancel(id);
        let sink = ProgressSink::new(self.progress_queue.clone(), self.waker.clone());
        self.import_pipeline.request(id, move |import_id| {
            let outcome = service::reimport(&config, import_id, None, cancel, Some(sink))
                .map(|()| import_id)
                .map_err(|err| err.to_string());
            FetchOutcome::ImportAction((ImportActionKind::Reimport(import_id), outcome))
        });
    }

    /// Stop a running import (cooperative cancellation): set the run's cancel
    /// token — the pipeline checks it at every checkpoint, unwinds and stops
    /// pushing — flip the row to `stopped` optimistically, drop the run's queued
    /// progress events, and confirm the write in the background (its own slot:
    /// a Stop must never supersede the pipeline's landing). The token stays
    /// registered until the stopped write lands, so a failed write leaves the
    /// row stoppable again.
    pub fn stop_import(&mut self, id: i64) {
        if let Some(cancel) = self.running_cancels.get(&id) {
            cancel.store(true, Ordering::Relaxed);
        }
        self.mark_row_stopped(id);
        self.drop_queued_events(id);
        let db_path = self.config.db_path.clone();
        self.import_stop.request(id, move |import_id| {
            let outcome = (|| -> Result<(), String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                db::imports::cancel(&mut conn, import_id).map_err(|err| err.to_string())
            })()
            .map(|()| import_id);
            FetchOutcome::ImportAction((ImportActionKind::Stop(import_id), outcome))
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
            let outcome =
                service::delete_import(&config, import_id).map(|()| import_id).map_err(|err| {
                    err.to_string()
                });
            FetchOutcome::ImportAction((ImportActionKind::Delete(import_id), outcome))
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
        if self.import_action_busy() || self.pipeline_busy || !self.vbar_can_submit() {
            return;
        }
        let creds = VbarCredentials {
            username: self.vbar_username.text.trim().to_owned(),
            password: self.vbar_password.text.clone(),
        };
        let config = self.config.clone();
        self.import_error = None;
        self.vbar_saving = true;

        if let Some(import_id) = self.vbar_reimport_id {
            // Re-import: one work request; the credentials are consumed by it.
            self.pipeline_busy = true;
            self.mark_row_running(import_id);
            let cancel = self.track_cancel(import_id);
            let sink = ProgressSink::new(self.progress_queue.clone(), self.waker.clone());
            self.vbar_run_creds = None;
            self.import_pipeline.request(import_id, move |import_id| {
                let outcome =
                    service::reimport(&config, import_id, Some(&creds), cancel, Some(sink))
                        .map(|()| import_id)
                        .map_err(|err| err.to_string());
                FetchOutcome::ImportAction((ImportActionKind::VbarReimport(import_id), outcome))
            });
            return;
        }

        // Fresh import: phase 1 creates the row; phase 2 (fired from its
        // landing) needs the same credentials — keep the copy for the landing.
        let description = {
            let text = self.vbar_description.text.trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_owned())
            }
        };
        self.vbar_run_creds = Some(creds.clone());
        self.pipeline_busy = true;
        self.import_action.request((), move |_| {
            let outcome =
                service::start_vbar_import(&config, &creds, description.as_deref())
                    .map_err(|err| err.to_string());
            FetchOutcome::ImportAction((ImportActionKind::VbarStart, outcome))
        });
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
        self.import_history_latest.request((), move |_| {
            let outcome = (|| -> Result<Vec<ImportRecord>, String> {
                let mut conn = db::connect(&db_path).map_err(|err| err.to_string())?;
                db::imports::list(&mut conn).map_err(|err| err.to_string())
            })();
            FetchOutcome::ImportHistory(outcome)
        });
    }

    /// True while any fast form action is in flight (manual save, EdgeTX/VBar
    /// phase 1). All of them share [`State::import_action`], so their saving
    /// flags are cross-checked to keep the slot free when one is submitted.
    fn import_action_busy(&self) -> bool {
        self.manual_saving || self.edgetx_saving || self.vbar_saving
    }

    /// Register (or reuse) the run's cancel token, keyed by import id.
    fn track_cancel(&mut self, import_id: i64) -> Arc<AtomicBool> {
        self.running_cancels.entry(import_id).or_default().clone()
    }

    /// Flip a history row to `running` optimistically (re-import "Start again" /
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

    /// Apply one import-action result; returns whether the view should re-render.
    fn apply_import_action(
        &mut self,
        (kind, result): (ImportActionKind, Result<i64, String>),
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
            ImportActionKind::EdgeTxStart => {
                self.edgetx_saving = false;
                match result {
                    Ok(import_id) => {
                        // Back on the chooser — which *is* the progress UI: the
                        // new row appears at the top of the table and streams
                        // its progress through the pushed progress events. If
                        // the user navigated away in the meantime, stay put and
                        // just refresh history — the table keeps showing the row.
                        if self.import_step == ImportStep::EdgeTx {
                            self.go_step(ImportStep::Chooser);
                            self.refresh_history();
                        }
                        self.start_pipeline(import_id, None);
                    }
                    Err(err) => {
                        // No row was created; phase 2 must not run.
                        self.pipeline_busy = false;
                        self.import_error = Some(err);
                    }
                }
            }
            ImportActionKind::EdgeTxPipeline(import_id) | ImportActionKind::VbarPipeline(import_id) => {
                // The pipeline itself swallows `Cancelled` (the stop's `stopped`
                // write is confirmed on its own slot), so a landing here is a
                // real completion or error.
                self.pipeline_done(import_id, result);
            }
            ImportActionKind::VbarStart => {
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
                        let creds = self.vbar_run_creds.take();
                        self.start_pipeline(import_id, creds);
                    }
                    Err(err) => {
                        // No row was created; phase 2 must not run.
                        self.clear_vbar_form();
                        self.pipeline_busy = false;
                        self.import_error = Some(err);
                    }
                }
            }
            ImportActionKind::VbarReimport(import_id) => {
                // The credentials were consumed by the request.
                self.clear_vbar_form();
                self.go_step(ImportStep::Chooser);
                self.pipeline_done(import_id, result);
            }
            ImportActionKind::Reimport(import_id) => {
                self.go_step(ImportStep::Chooser);
                self.pipeline_done(import_id, result);
            }
            ImportActionKind::Stop(import_id) => match result {
                Ok(_) => {
                    self.running_cancels.remove(&import_id);
                }
                // The `stopped` write failed — the row is still running, so
                // keep it stoppable and surface the error.
                Err(err) => self.import_error = Some(err),
            },
            ImportActionKind::Delete(import_id) => {
                self.delete_busy = false;
                if self.pending_delete == Some(import_id) {
                    self.pending_delete = None;
                }
                if let Err(err) = result {
                    self.import_error = Some(err);
                }
                // Refresh history so the table reflects the delete (and shows
                // anything that landed in the meantime).
                self.refresh_history();
            }
        }
        true
    }

    /// Run the phase-2 pipeline (parse → persist) for a started import on the
    /// work slot: the history table shows the row's progress live — the pipeline
    /// pushes snapshots to [`State::progress_queue`] and wakes the app — and the
    /// landing just flips the row out of `running` (its final state is visible in
    /// the refreshed history list). `creds` carries the VBar credentials a fresh
    /// import's phase 2 needs; re-imports re-prompt instead.
    fn start_pipeline(&mut self, import_id: i64, creds: Option<VbarCredentials>) {
        self.pipeline_busy = true;
        let cancel = self.track_cancel(import_id);
        let sink = ProgressSink::new(self.progress_queue.clone(), self.waker.clone());
        let config = self.config.clone();
        match creds {
            None => {
                self.import_pipeline.request(import_id, move |import_id| {
                    let outcome =
                        service::run_edge_tx_pipeline(&config, import_id, cancel, Some(sink))
                            .map(|()| import_id)
                            .map_err(|err| err.to_string());
                    FetchOutcome::ImportAction((ImportActionKind::EdgeTxPipeline(import_id), outcome))
                });
            }
            Some(creds) => {
                self.import_pipeline.request(import_id, move |import_id| {
                    let outcome =
                        service::run_vbar_pipeline(&config, import_id, &creds, cancel, Some(sink))
                            .map(|()| import_id)
                            .map_err(|err| err.to_string());
                    FetchOutcome::ImportAction((ImportActionKind::VbarPipeline(import_id), outcome))
                });
            }
        }
    }

    /// Apply a pipeline/re-import landing: clear the busy flags and the run's
    /// cancel token, then refresh history so the table shows the row's final
    /// state. Errors surface on the chooser (the table is the only progress UI).
    fn pipeline_done(&mut self, import_id: i64, result: Result<i64, String>) {
        self.pipeline_busy = false;
        self.running_cancels.remove(&import_id);
        if let Err(err) = result {
            self.import_error = Some(err);
        }
        self.refresh_history();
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
        changed |= state.apply_import_action(outcome);
    }
    if let Some(FetchOutcome::ImportAction(outcome)) = state.import_pipeline.take() {
        changed |= state.apply_import_action(outcome);
    }
    if let Some(FetchOutcome::ImportAction(outcome)) = state.import_stop.take() {
        changed |= state.apply_import_action(outcome);
    }
    if let Some(FetchOutcome::ImportAction(outcome)) = state.import_delete.take() {
        changed |= state.apply_import_action(outcome);
    }
    if let Some(FetchOutcome::ImportHistory(outcome)) = state.import_history_latest.take() {
        changed |= state.apply_import_history(outcome);
    }

    // The running pipelines' progress snapshots: this is what makes a running
    // row update live. Drained last, so a history fetch landing in this same
    // pass can't be overwritten by an older snapshot queued before it (events
    // are pushed *after* the matching db write, so a queued event is always at
    // least as fresh as what the fetch could have read).
    changed |= state.apply_progress_events();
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
    use super::{ImportActionKind, ImportProgressEvent, ImportStep, State, is_edgetx_name, poll};
    use super::super::db::imports::{ImportCounts, ImportRecord, ImportStatus};
    use crate::config::Config;
    use crate::db::testutil::TempDb;
    use chrono::Utc;
    use rune::Tx;
    use std::sync::atomic::Ordering;

    fn state_on(name: &str) -> (TempDb, State) {
        let db = TempDb::new(name);
        let config = Config {
            api_base_url: String::new(),
            db_path: db.path().to_path_buf(),
        };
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

    #[test]
    fn track_cancel_reuses_one_token_per_import() {
        let (_db, mut s) = state_on("track-cancel");
        let first = s.track_cancel(7);
        let second = s.track_cancel(7);
        assert!(std::sync::Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn stop_flips_the_row_and_keeps_the_token_until_the_write_lands() {
        let (_db, mut s) = state_on("stop-flip");
        s.import_history.push(record(7, ImportStatus::Running));
        let token = s.track_cancel(7);
        assert!(!token.load(Ordering::Relaxed));

        s.stop_import(7);

        // The token is set (the pipeline unwinds at its next checkpoint) and the
        // row flips to `stopped` optimistically.
        assert!(token.load(Ordering::Relaxed));
        assert_eq!(s.import_history[0].status, ImportStatus::Stopped);
        // The token stays registered until the `stopped` write lands, so a
        // failed write leaves the row stoppable again.
        assert!(s.running_cancels.contains_key(&7));

        // The Stop confirmation lands: the token is dropped.
        s.apply_import_action((ImportActionKind::Stop(7), Ok(7)));
        assert!(!s.running_cancels.contains_key(&7));
    }

    #[test]
    fn a_failed_stop_write_keeps_the_row_stoppable() {
        let (_db, mut s) = state_on("stop-failed");
        s.import_history.push(record(7, ImportStatus::Running));
        let token = s.track_cancel(7);
        s.stop_import(7);

        s.apply_import_action((ImportActionKind::Stop(7), Err("db is locked".to_owned())));

        // The `stopped` write failed — the row is still running in the db, so
        // the token must stay and the error must surface.
        assert!(s.running_cancels.contains_key(&7));
        assert_eq!(s.import_error.as_deref(), Some("db is locked"));
        let _ = token;
    }

    #[test]
    fn reimport_flips_the_row_running_optistically() {
        let (_db, mut s) = state_on("reimport-flip");
        s.import_history.push(record(5, ImportStatus::Complete));

        s.reimport_import(5);

        // Optimistic flip: the row shows `running` (with a fresh progress
        // line) until the reset lands inside the request.
        let row = &s.import_history[0];
        assert_eq!(row.status, ImportStatus::Running);
        assert_eq!(row.message.as_deref(), Some("Starting…"));
        assert_eq!(row.processed, Some(0));
        assert!(s.pipeline_busy);
        // The run gets a cancel token, so its Stop is available right away.
        assert!(s.running_cancels.contains_key(&5));

        // A second start while the work slot is taken does nothing.
        s.reimport_import(9);
        assert_eq!(s.import_history[0].id, 5);
    }

    #[test]
    fn pipeline_landing_clears_busy_and_the_token() {
        let (_db, mut s) = state_on("pipeline-done");
        s.import_history.push(record(3, ImportStatus::Running));
        s.track_cancel(3);
        s.pipeline_busy = true;

        s.pipeline_done(3, Err("parse exploded".to_owned()));

        assert!(!s.pipeline_busy);
        assert!(!s.running_cancels.contains_key(&3));
        assert_eq!(s.import_error.as_deref(), Some("parse exploded"));
    }

    #[test]
    fn a_failed_start_releases_the_pipeline_reservation() {
        let (_db, mut s) = state_on("start-failed");
        // `submit_edgetx` reserved the work slot and marked phase 1 in flight.
        s.edgetx_saving = true;
        s.pipeline_busy = true;

        s.apply_import_action((ImportActionKind::EdgeTxStart, Err("no files".to_owned())));

        // No row was created, so phase 2 must not run: both flags clear.
        assert!(!s.edgetx_saving);
        assert!(!s.pipeline_busy);
        assert_eq!(s.import_error.as_deref(), Some("no files"));
    }

    #[test]
    fn a_start_landing_never_hijacks_a_screen_the_user_navigated_to() {
        let (_db, mut s) = state_on("start-gated");
        // The user opened the manual form while phase 1 was in flight.
        s.import_step = ImportStep::Manual;
        s.edgetx_saving = true;
        s.pipeline_busy = true;

        s.apply_import_action((ImportActionKind::EdgeTxStart, Ok(11)));

        // User navigation wins: stay on the manual form, but phase 2 still
        // runs (the table shows the row when the user comes back).
        assert_eq!(s.import_step, ImportStep::Manual);
        assert!(!s.edgetx_saving);
        assert!(s.pipeline_busy);
        assert!(s.running_cancels.contains_key(&11));
    }

    #[test]
    fn a_start_landing_on_the_form_returns_to_the_chooser() {
        let (_db, mut s) = state_on("start-normal");
        s.import_step = ImportStep::EdgeTx;
        s.edgetx_saving = true;
        s.pipeline_busy = true;

        s.apply_import_action((ImportActionKind::EdgeTxStart, Ok(12)));

        // The chooser *is* the progress UI: the new row appears in the table and
        // the run gets a cancel token (its Stop is available right away). The
        // row's live updates arrive as pushed progress events, not a poll.
        assert_eq!(s.import_step, ImportStep::Chooser);
        assert!(s.running_cancels.contains_key(&12));
        assert!(s.pipeline_busy);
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
        s.track_cancel(7);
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
        assert!(!changed);
        assert_eq!(s.import_error.as_deref(), Some("db gone"));
        assert!(!s.import_history_loading);
    }
}
