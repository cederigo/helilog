#![allow(dead_code)] // scaffold: endpoints not yet wired to a screen still compile

//! Typed HTTP client for the HeliLog backend, mirroring `packages/shared` schemas and
//! `apps/backend` route responses. All calls are blocking (`reqwest::blocking`) and run on
//! Rune's worker pool via [`crate::state::State`] request helpers.

use std::time::Duration;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Request timeout for API calls.
const TIMEOUT: Duration = Duration::from_secs(30);

/// A non-2xx response or transport failure.
#[derive(Debug, Clone)]
pub struct ApiError {
    /// HTTP status when the server answered; `None` for transport errors.
    pub status: Option<u16>,
    pub message: String,
}

impl ApiError {
    fn transport(e: impl std::fmt::Display) -> Self {
        Self { status: None, message: e.to_string() }
    }

    fn http(status: u16, body: &str) -> Self {
        // Backend errors serialize as `{ "error": "..." }`.
        let message = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
            .unwrap_or_else(|| if body.is_empty() { format!("HTTP {status}") } else { body.to_owned() });
        Self { status: Some(status), message }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(status) => write!(f, "HTTP {status}: {}", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for ApiError {}

pub type Result<T> = std::result::Result<T, ApiError>;

/// The backend client. Holds a reusable blocking client (internal tokio runtime).
#[derive(Debug, Clone)]
pub struct Api {
    client: reqwest::blocking::Client,
    base_url: String,
}

impl Api {
    pub fn new(base_url: &str) -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(ApiError::transport)?;
        Ok(Self { client, base_url: base_url.trim_end_matches('/').to_owned() })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        let url = format!("{}{path}", self.base_url);
        let mut req = self.client.get(&url);
        if !query.is_empty() {
            req = req.query(query);
        }
        self.send(req)
    }

    fn post_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let url = format!("{}{path}", self.base_url);
        self.send(self.client.post(&url).json(body))
    }

    fn put_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let url = format!("{}{path}", self.base_url);
        self.send(self.client.put(&url).json(body))
    }

    fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let url = format!("{}{path}", self.base_url);
        self.send(self.client.delete(&url))
    }

    fn send<T: DeserializeOwned>(
        &self,
        req: reqwest::blocking::RequestBuilder,
    ) -> Result<T> {
        let response = req.send().map_err(ApiError::transport)?;
        let status = response.status();
        let body = response.text().map_err(ApiError::transport)?;
        if !status.is_success() {
            return Err(ApiError::http(status.as_u16(), &body));
        }
        serde_json::from_str(&body).map_err(|e| ApiError::transport(format!("bad JSON: {e}")))
    }
}

// ---------------------------------------------------------------------------
// Response types (mirror `apps/backend` + `packages/shared`)
// ---------------------------------------------------------------------------

// The backend (Prisma + Hono) serializes with camelCase keys throughout, so every
// response struct opts into `rename_all = "camelCase"`. Exceptions: `maxRPM` keeps
// the backend's exact casing (camelCase conversion would produce `maxRpm`), and
// fields the service renames (e.g. `_count` → `counts`) follow the service's key.

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: i64,
    pub name: String,
    pub maintenance_interval: Option<f64>,
    pub last_maintenance: Option<String>,
    pub import_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRef {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Battery {
    pub id: i64,
    pub name: String,
    /// Capacity in mAh.
    pub capacity: i64,
    pub cells: i64,
    pub import_id: Option<i64>,
    /// Flight-derived usage; `None` when the pack has never flown. `GET /api/batteries`
    /// sorts most-used first, so list views can just take the first N.
    pub usage: Option<BatteryUsage>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryUsage {
    pub flight_count: i64,
    /// Seconds flown with this pack.
    pub total_duration: i64,
    /// mAh consumed, summed over flights.
    pub total_charge_used: Option<f64>,
    pub first_flight_date: String,
    pub last_flight_date: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flight {
    pub id: i64,
    pub model_id: i64,
    pub date: String,
    /// Duration in seconds.
    pub duration: i64,
    pub min_voltage: Option<f64>,
    pub max_current: Option<f64>,
    pub max_power: Option<f64>,
    /// mAh consumed during the flight.
    pub charge_used: Option<f64>,
    #[serde(rename = "maxRPM")]
    pub max_rpm: Option<i64>,
    pub battery_id: Option<i64>,
    pub model: ModelRef,
    /// Omitted entirely by list/recent queries (they only include `model`).
    pub battery: Option<Battery>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryPoint {
    pub id: i64,
    pub flight_id: i64,
    pub timestamp: String,
    /// Current in amperes.
    pub current: f64,
    /// Voltage in volts.
    pub voltage: f64,
    /// mAh consumed up to this point.
    pub charge_used: f64,
    /// Headspeed in RPM.
    pub headspeed: i64,
    /// Throttle in percent.
    pub pwm: i64,
    /// Temperature in °C.
    pub temp: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pagination {
    pub page: i64,
    pub limit: i64,
    pub total: i64,
    pub total_pages: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlightPage {
    pub flights: Vec<Flight>,
    pub pagination: Pagination,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeSuggestion {
    pub previous_flight_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardStats {
    pub total_flights: i64,
    pub total_hours: f64,
    pub average_duration: f64,
    pub flights_this_month: i64,
    pub top_models: Vec<TopModel>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopModel {
    pub id: i64,
    pub name: String,
    pub flight_count: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyTrend {
    pub week: String,
    pub count: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyTrends {
    pub weeks: Vec<WeeklyTrend>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthlyTrend {
    pub month: String,
    pub hours: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthlyTrends {
    pub months: Vec<MonthlyTrend>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceRecord {
    pub id: i64,
    pub model_id: i64,
    pub date: String,
    pub description: String,
    pub hours_at_maintenance: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceAlert {
    pub model: ModelRef,
    pub total_hours: f64,
    pub maintenance_interval: f64,
    pub last_maintenance_hours: f64,
    pub hours_since_maintenance: f64,
    pub next_due_at: f64,
    pub hours_overdue: f64,
    /// `"overdue"` | `"due_soon"` | `"ok"`.
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertsResponse {
    pub alerts: Vec<MaintenanceAlert>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCounts {
    pub models: i64,
    pub flights: i64,
    pub batteries: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRecord {
    pub id: i64,
    pub format: String,
    pub description: Option<String>,
    pub raw_data_path: String,
    pub created_at: String,
    /// `"running"` | `"complete"` | `"error"`.
    pub status: String,
    /// `"login"` | `"flights"` | `"batteries"` | `"persist"`.
    pub phase: Option<String>,
    pub message: Option<String>,
    pub processed: Option<i64>,
    pub total: Option<i64>,
    pub error_message: Option<String>,
    /// JSON-encoded `string[]` of non-fatal issues.
    pub warnings: Option<String>,
    pub finished_at: Option<String>,
    /// The import service maps Prisma's `_count` to `counts` before responding.
    #[serde(default)]
    pub counts: Option<ImportCounts>,
}

// ---------------------------------------------------------------------------
// Request payloads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct FlightQuery {
    /// ISO date string filter (lower bound).
    pub start_date: Option<String>,
    /// ISO date string filter (upper bound).
    pub end_date: Option<String>,
    /// `"date"` (default) or `"duration"`.
    pub sort_by: Option<String>,
    /// `"asc"` or `"desc"`.
    pub sort_order: Option<String>,
    pub model_id: Option<i64>,
    pub battery_id: Option<i64>,
    /// Free-text search (model name / battery name).
    pub search: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

impl FlightQuery {
    fn to_query_pairs(&self) -> Vec<(&str, String)> {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(v) = &self.start_date {
            pairs.push(("startDate", v.clone()));
        }
        if let Some(v) = &self.end_date {
            pairs.push(("endDate", v.clone()));
        }
        if let Some(v) = &self.sort_by {
            pairs.push(("sortBy", v.clone()));
        }
        if let Some(v) = &self.sort_order {
            pairs.push(("sortOrder", v.clone()));
        }
        if let Some(v) = self.model_id {
            pairs.push(("modelId", v.to_string()));
        }
        if let Some(v) = self.battery_id {
            pairs.push(("batteryId", v.to_string()));
        }
        if let Some(v) = &self.search {
            if !v.is_empty() {
                pairs.push(("search", v.clone()));
            }
        }
        if let Some(v) = self.page {
            pairs.push(("page", v.to_string()));
        }
        if let Some(v) = self.limit {
            pairs.push(("limit", v.to_string()));
        }
        pairs
    }
}

// ---------------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------------

impl Api {
    // -- Models ---------------------------------------------------------------

    pub fn list_models(&self) -> Result<Vec<Model>> {
        self.get("/api/models", &[])
    }

    pub fn get_model(&self, id: i64) -> Result<Model> {
        self.get(&format!("/api/models/{id}"), &[])
    }

    pub fn create_model(&self, name: &str, maintenance_interval: Option<f64>) -> Result<Model> {
        let body = serde_json::json!({
            "name": name,
            "maintenanceInterval": maintenance_interval,
        });
        self.post_json("/api/models", &body)
    }

    pub fn update_model(
        &self,
        id: i64,
        name: Option<&str>,
        maintenance_interval: Option<Option<f64>>,
    ) -> Result<Model> {
        let mut body = serde_json::Map::new();
        if let Some(name) = name {
            body.insert("name".into(), serde_json::json!(name));
        }
        if let Some(interval) = maintenance_interval {
            body.insert("maintenanceInterval".into(), serde_json::json!(interval));
        }
        self.put_json(&format!("/api/models/{id}"), &body)
    }

    pub fn merge_model(&self, id: i64, source_id: i64) -> Result<Model> {
        let body = serde_json::json!({ "sourceId": source_id });
        self.post_json(&format!("/api/models/{id}/merge"), &body)
    }

    pub fn delete_model(&self, id: i64) -> Result<()> {
        self.delete(&format!("/api/models/{id}"))
    }

    // -- Flights --------------------------------------------------------------

    pub fn list_flights(&self, query: &FlightQuery) -> Result<FlightPage> {
        self.get("/api/flights", &query.to_query_pairs())
    }

    pub fn get_flight(&self, id: i64) -> Result<Flight> {
        self.get(&format!("/api/flights/{id}"), &[])
    }

    pub fn get_telemetry(&self, flight_id: i64) -> Result<Vec<TelemetryPoint>> {
        self.get(&format!("/api/flights/{flight_id}/telemetry"), &[])
    }

    pub fn merge_suggestion(&self, flight_id: i64) -> Result<MergeSuggestion> {
        self.get(&format!("/api/flights/{flight_id}/merge-suggestion"), &[])
    }

    pub fn create_flight(
        &self,
        model_id: i64,
        date_iso: &str,
        duration_secs: i64,
    ) -> Result<Flight> {
        let body = serde_json::json!({
            "modelId": model_id,
            "date": date_iso,
            "duration": duration_secs,
        });
        self.post_json("/api/flights", &body)
    }

    pub fn update_flight(
        &self,
        id: i64,
        model_id: Option<i64>,
        date_iso: Option<&str>,
        duration_secs: Option<i64>,
    ) -> Result<Flight> {
        let mut body = serde_json::Map::new();
        if let Some(v) = model_id {
            body.insert("modelId".into(), serde_json::json!(v));
        }
        if let Some(v) = date_iso {
            body.insert("date".into(), serde_json::json!(v));
        }
        if let Some(v) = duration_secs {
            body.insert("duration".into(), serde_json::json!(v));
        }
        self.put_json(&format!("/api/flights/{id}"), &body)
    }

    pub fn merge_flights(&self, ids: &[i64]) -> Result<Flight> {
        let body = serde_json::json!({ "ids": ids });
        self.post_json("/api/flights/merge", &body)
    }

    pub fn delete_flight(&self, id: i64) -> Result<()> {
        self.delete(&format!("/api/flights/{id}"))
    }

    // -- Stats ----------------------------------------------------------------

    pub fn stats(&self) -> Result<DashboardStats> {
        self.get("/api/stats", &[])
    }

    pub fn weekly_trends(&self) -> Result<WeeklyTrends> {
        self.get("/api/stats/trends/weekly", &[])
    }

    pub fn monthly_trends(&self) -> Result<MonthlyTrends> {
        self.get("/api/stats/trends/monthly", &[])
    }

    pub fn recent_flights(&self) -> Result<Vec<Flight>> {
        self.get("/api/stats/recent", &[])
    }

    // -- Maintenance ----------------------------------------------------------

    pub fn maintenance_records(&self, model_id: i64) -> Result<Vec<MaintenanceRecord>> {
        self.get(&format!("/api/maintenance/models/{model_id}/maintenance"), &[])
    }

    pub fn maintenance_alerts(&self) -> Result<AlertsResponse> {
        self.get("/api/maintenance/alerts", &[])
    }

    pub fn create_maintenance(
        &self,
        model_id: i64,
        date_iso: &str,
        description: &str,
        hours_at_maintenance: f64,
    ) -> Result<MaintenanceRecord> {
        let body = serde_json::json!({
            "modelId": model_id,
            "date": date_iso,
            "description": description,
            "hoursAtMaintenance": hours_at_maintenance,
        });
        self.post_json("/api/maintenance", &body)
    }

    // -- Batteries ------------------------------------------------------------

    pub fn list_batteries(&self) -> Result<Vec<Battery>> {
        self.get("/api/batteries", &[])
    }

    // -- Imports --------------------------------------------------------------

    pub fn list_imports(&self) -> Result<Vec<ImportRecord>> {
        self.get("/api/imports", &[])
    }

    pub fn get_import(&self, id: i64) -> Result<ImportRecord> {
        self.get(&format!("/api/imports/{id}"), &[])
    }

    /// Upload log files for a background import. `files` are (filename, bytes) pairs;
    /// `options` carries parser options (e.g. VBar credentials).
    pub fn create_import(
        &self,
        format: &str,
        files: &[(&str, Vec<u8>)],
        options: &serde_json::Map<String, serde_json::Value>,
        description: Option<&str>,
    ) -> Result<ImportRecord> {
        let mut form = reqwest::blocking::multipart::Form::new().text("format", format.to_owned());
        for (filename, bytes) in files {
            // `(*filename).to_owned()`, not `filename.to_owned()`: on a `&&str` the latter
            // resolves to a `ToOwned` impl that yields a borrowed `&str`, dragging the
            // `files` borrow into the `Into<Cow<'static, str>>` bound (E0521).
            let part = reqwest::blocking::multipart::Part::bytes(bytes.to_vec())
                .file_name((*filename).to_owned())
                .mime_str("application/octet-stream")
                .map_err(ApiError::transport)?;
            // The backend reads `files[]` (with `parseBody({ all: true })`); repeated
            // field names collapse into an array, so every part uses the same key.
            form = form.part("files[]", part);
        }
        if !options.is_empty() {
            form = form.text(
                "options",
                serde_json::to_string(options).map_err(ApiError::transport)?,
            );
        }
        if let Some(desc) = description {
            form = form.text("description", desc.to_owned());
        }
        let url = format!("{}/api/imports", self.base_url);
        self.send(self.client.post(&url).multipart(form))
    }

    pub fn reimport(
        &self,
        id: i64,
        options: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<ImportRecord> {
        let body = serde_json::json!({ "options": options });
        self.post_json(&format!("/api/imports/{id}/reimport"), &body)
    }

    pub fn delete_import(&self, id: i64) -> Result<()> {
        self.delete(&format!("/api/imports/{id}"))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// `GET /api/stats` — the payload that broke the dashboard before
    /// `rename_all = "camelCase"` was set on the response structs.
    #[test]
    fn deserializes_dashboard_stats() {
        let stats: DashboardStats = serde_json::from_str(
            r#"{
                "totalFlights": 42,
                "totalHours": 12.34,
                "averageDuration": 320,
                "flightsThisMonth": 7,
                "topModels": [{ "id": 1, "name": "Logo 600", "flightCount": 20 }]
            }"#,
        )
        .expect("dashboard stats");
        assert_eq!(stats.total_flights, 42);
        assert_eq!(stats.total_hours, 12.34);
        assert_eq!(stats.flights_this_month, 7);
        assert_eq!(stats.top_models.len(), 1);
        assert_eq!(stats.top_models[0].name, "Logo 600");
        assert_eq!(stats.top_models[0].flight_count, 20);
    }

    /// List/recent shape: only `model` is included — `battery` is absent entirely —
    /// and nullable scalars arrive as `null`. Extra keys (createdAt/updatedAt) are ignored.
    #[test]
    fn deserializes_flight_without_battery() {
        let flight: Flight = serde_json::from_str(
            r#"{
                "id": 1,
                "modelId": 2,
                "date": "2025-06-01T12:34:56.000Z",
                "duration": 300,
                "minVoltage": 3.7,
                "maxCurrent": 45.2,
                "maxPower": 500.5,
                "chargeUsed": 1234.5,
                "maxRPM": 1800,
                "importId": null,
                "batteryId": null,
                "createdAt": "2025-06-01T12:35:00.000Z",
                "updatedAt": "2025-06-01T12:35:00.000Z",
                "model": { "id": 2, "name": "Logo 600" }
            }"#,
        )
        .expect("flight (list shape)");
        assert_eq!(flight.model_id, 2);
        assert_eq!(flight.max_rpm, Some(1800));
        assert_eq!(flight.charge_used, Some(1234.5));
        assert_eq!(flight.model.name, "Logo 600");
        assert!(flight.battery.is_none());
    }

    /// Detail shape: full `model` record (extra keys ignored) and a nested `battery`
    /// without a `usage` key.
    #[test]
    fn deserializes_flight_with_battery() {
        let flight: Flight = serde_json::from_str(
            r#"{
                "id": 1,
                "modelId": 2,
                "date": "2025-06-01T12:34:56.000Z",
                "duration": 300,
                "minVoltage": null,
                "maxCurrent": null,
                "maxPower": null,
                "chargeUsed": null,
                "maxRPM": null,
                "importId": null,
                "batteryId": 5,
                "createdAt": "2025-06-01T12:35:00.000Z",
                "updatedAt": "2025-06-01T12:35:00.000Z",
                "model": { "id": 2, "name": "Logo 600", "maintenanceInterval": 50.0, "lastMaintenance": null, "importId": null },
                "battery": { "id": 5, "name": "Tattu 5000", "capacity": 5000, "cells": 6, "importId": null }
            }"#,
        )
        .expect("flight (detail shape)");
        let battery = flight.battery.as_ref().expect("battery");
        assert_eq!(battery.name, "Tattu 5000");
        assert!(battery.usage.is_none());
    }

    /// `GET /api/batteries` — most-used first, `usage` attached with camelCase keys.
    #[test]
    fn deserializes_battery_with_usage() {
        let batteries: Vec<Battery> = serde_json::from_str(
            r#"[{
                "id": 5,
                "name": "Tattu 5000",
                "capacity": 5000,
                "cells": 6,
                "importId": null,
                "usage": {
                    "flightCount": 10,
                    "totalDuration": 3000,
                    "totalChargeUsed": 12000.5,
                    "firstFlightDate": "2025-01-01T00:00:00.000Z",
                    "lastFlightDate": "2025-06-01T00:00:00.000Z"
                }
            }]"#,
        )
        .expect("batteries");
        let usage = batteries[0].usage.as_ref().expect("usage");
        assert_eq!(usage.flight_count, 10);
        assert_eq!(usage.total_charge_used, Some(12000.5));
    }

    /// `GET /api/models` — nullable scalars arrive as `null`.
    #[test]
    fn deserializes_model() {
        let model: Model = serde_json::from_str(
            r#"{ "id": 1, "name": "Logo 600", "maintenanceInterval": 50.0, "lastMaintenance": null, "importId": null }"#,
        )
        .expect("model");
        assert_eq!(model.maintenance_interval, Some(50.0));
        assert!(model.last_maintenance.is_none());
    }

    /// `GET /api/flights/:id/telemetry`.
    #[test]
    fn deserializes_telemetry_point() {
        let point: TelemetryPoint = serde_json::from_str(
            r#"{ "id": 1, "flightId": 2, "timestamp": "2025-06-01T12:34:56.000Z", "current": 30.0, "voltage": 3.9, "chargeUsed": 100.0, "headspeed": 1800, "pwm": 60, "temp": 45.0 }"#,
        )
        .expect("telemetry point");
        assert_eq!(point.flight_id, 2);
        assert_eq!(point.charge_used, 100.0);
    }

    /// `GET /api/maintenance/alerts`.
    #[test]
    fn deserializes_alerts_response() {
        let alerts: AlertsResponse = serde_json::from_str(
            r#"{
                "alerts": [{
                    "model": { "id": 1, "name": "Logo 600" },
                    "totalHours": 12.5,
                    "maintenanceInterval": 50.0,
                    "lastMaintenanceHours": 10.0,
                    "hoursSinceMaintenance": 2.5,
                    "nextDueAt": 47.5,
                    "hoursOverdue": 0.0,
                    "status": "ok"
                }]
            }"#,
        )
        .expect("alerts");
        assert_eq!(alerts.alerts.len(), 1);
        assert_eq!(alerts.alerts[0].status, "ok");
    }

    /// `GET /api/imports` — the import service maps Prisma's `_count` to `counts`.
    #[test]
    fn deserializes_import_record() {
        let record: ImportRecord = serde_json::from_str(
            r#"{
                "id": 3,
                "format": "vbar_v2",
                "description": null,
                "rawDataPath": "/data/raw/3",
                "createdAt": "2025-06-01T00:00:00.000Z",
                "updatedAt": "2025-06-01T00:01:00.000Z",
                "status": "complete",
                "phase": null,
                "message": null,
                "processed": 10,
                "total": 10,
                "errorMessage": null,
                "warnings": null,
                "finishedAt": "2025-06-01T00:01:00.000Z",
                "counts": { "models": 2, "flights": 10, "batteries": 1 }
            }"#,
        )
        .expect("import record");
        assert_eq!(record.raw_data_path, "/data/raw/3");
        let counts = record.counts.expect("counts");
        assert_eq!(counts.flights, 10);
    }

    /// `GET /api/flights` — paginated list envelope.
    #[test]
    fn deserializes_flight_page() {
        let page: FlightPage = serde_json::from_str(
            r#"{
                "flights": [],
                "pagination": { "page": 1, "limit": 50, "total": 0, "totalPages": 0 }
            }"#,
        )
        .expect("flight page");
        assert_eq!(page.pagination.total_pages, 0);
    }
}
