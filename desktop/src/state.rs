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

use rune::{Latest, Tx};

use crate::api::Api;
use crate::config::Config;
use crate::db::{self, batteries, flights, stats};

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

/// What a background request returned, tagged so `poll` can route it to the right state.
pub enum FetchOutcome {
    /// `GET /api/models` → number of models; also serves as the connection smoke test.
    Models(Result<usize, String>),
    /// The bundled dashboard fetch.
    Dashboard(Result<DashboardData, String>),
}

pub struct State {
    pub route: Route,
    pub config: Config,
    /// `None` until the first connection test lands; `Some(Ok(n))` / `Some(Err(msg))` after.
    pub ping: Option<Result<usize, String>>,
    pub dashboard: DashboardLoad,
    pub latest: Latest<FetchOutcome>,
    /// Dedicated slot for the dashboard fetch (latest-wins is per slot).
    pub dashboard_latest: Latest<FetchOutcome>,
    /// API client for the current `api_base_url`; rebuilt when the base URL changes.
    api: Option<Api>,
}

impl State {
    pub fn new(config: Config) -> Self {
        Self {
            route: Route::default(),
            config,
            ping: None,
            dashboard: DashboardLoad::default(),
            latest: Latest::default(),
            dashboard_latest: Latest::default(),
            api: None,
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
}

/// Drain finished background requests; returns whether the view should re-render.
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
    changed
}
