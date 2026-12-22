//! VBar Cloud (vstabi.info) import parser — Rust port of
//! `apps/backend/src/import/parsers/vbar_v2.ts`.
//!
//! The vstabi.info cloud stores flight data in HTML pages. Each flight detail
//! page contains two `<textarea>` elements:
//!   [0] Event log  – timestamped event entries, one per line:
//!       "DD.MM.YYYY HH:MM:SS[status];event message"
//!       First line:  "DD.MM.YYYY HH:MM:SS;VStabi Start -- MODEL -- SERIAL -- ..."
//!       Last line:   "DD.MM.YYYY HH:MM:SS;VBar Logfile End -- DD.MM.YYYY -- HH:MM:SS"
//!       Motor-off:   "DD.MM.YYYY HH:MM:SS Info;Aus - Regler - Umin:X.XV Imax:X.XA Temp:X°"
//!   [1] Telemetry  – header row + data rows:
//!       timestamp;current_A;voltage_V;chargeUsed_mAh;headspeed_rpm;pwm_pct;temp_C
//!
//! The download phase ([`download_flights`]) writes:
//!   `F<id>_event.csv`      – event log textarea content
//!   `F<id>_telemetry.csv`  – telemetry textarea content (only when present)
//!   `<bat-id>_log.csv`     – per-battery flight-log CSV (flightno → battery link)
//!
//! Reimport: if `F*_event.csv` files already exist in the import dir the download
//! phase is skipped and the parser re-reads the saved files directly. Battery
//! logs are always re-downloaded (a pack's log grows on every reuse); pack
//! name/capacity/cells come from the overview page and are never persisted.
//!
//! Credentials are held in memory for the duration of one import and never
//! written anywhere — the same promise the web's `VbarCredentialsForm` makes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use regex::Regex;
use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::{COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use scraper::{ElementRef, Html, Selector};

use super::fingerprint::vbar_fingerprint;
use super::progress::ProgressReporter;
use super::types::{
    ParsedBattery, ParsedFlight, ParsedImport, ParsedModel, ParsedTelemetryPoint,
    local_naive_to_utc,
};
use super::ImportError;

const LOGIN_URL: &str = "https://www.vstabi.info/de/user/login";
const CLOUD_URL: &str = "https://www.vstabi.info/de/cloud";

/// Pages are server-rendered Drupal HTML; be polite between fetches.
const PAGE_SIZE: i64 = 30;
const FETCH_DELAY: Duration = Duration::from_millis(200);

/// Battery overview page + per-battery flight-log CSV. Each CSV row carries a
/// flightno column (the same numeric id used for `F<id>_event.csv`), so a flight is
/// linked to its battery by an exact id join, no date matching required.
///
/// The CSV download endpoint comes from the "Download" form on the battery detail
/// page: `node/2243?view=-1&file=<bat-id>&Sid=<sid>`. `node/2243` is a fixed
/// endpoint; the form's `file` field is the battery id (e.g. "bt_16").
const BATTERY_LOG_URL: &str = "https://www.vstabi.info/node/2243";

/// The VBar account credentials for one import run. Never persisted — see the
/// module docs.
#[derive(Clone)]
pub struct VbarCredentials {
    pub username: String,
    pub password: String,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// The backend's `AuthError` — a user-facing sentence, like every
/// [`ImportError::Pipeline`] message (it ends up in `import.error_message`).
fn auth_error(message: &str) -> ImportError {
    ImportError::Pipeline(message.to_owned())
}

fn net_error(context: &str, err: reqwest::Error) -> ImportError {
    ImportError::Pipeline(format!("vstabi.info {context}: {err}"))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// The Drupal session cookie pair (`SSESS…=…` / `SESS…=…`) inside a successful
/// login's Set-Cookie header — the backend's `/S?SESS\w+=[^;]+/`.
static SESSION_COOKIE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"S?SESS\w+=[^;]+").expect("valid regex"));
static FLIGHT_NO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"flightno=(\d+)").expect("valid regex"));
static SID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[?&]Sid=([A-Za-z0-9]+)").expect("valid regex"));
static BATTERY_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[?&]name=(bt_\d+)").expect("valid regex"));
static CAPACITY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([\d.,']+)\s*mAh").expect("valid regex"));
static CELLS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(\d+)\s*(?:Cells|Zellen)").expect("valid regex"));
static UMIN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Umin:([\d.]+)V").expect("valid regex"));
static IMAX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Imax:([\d.]+)A").expect("valid regex"));
static SOURCE_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^F(\d+)$").expect("valid regex"));
static EVENT_FILE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^F\d+_event\.csv$").expect("valid regex"));
/// Case-insensitive `<br>` / `<br/>` — the battery-name cell splits its lines with these.
static BR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").expect("valid regex"));

fn selector(pattern: &str) -> Selector {
    Selector::parse(pattern).unwrap_or_else(|err| panic!("invalid CSS selector {pattern:?}: {err}"))
}

/// "DD.MM.YYYY HH:MM:SS" → naive local wall time. Extra space-separated tokens
/// (the event log's status column, e.g. "24.03.2020 21:32:04 Info;...") are
/// ignored, like the backend's `const [datePart, timePart] = split(' ')`.
/// `None` for anything that does not parse (the backend's `Invalid Date`).
fn parse_german_date(value: &str) -> Option<NaiveDateTime> {
    let mut tokens = value.trim().split(' ');
    let date_part = tokens.next()?;
    let time_part = tokens.next()?;
    let mut parts = date_part.split('.');
    let day = parts.next()?.parse::<u32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let year = parts.next()?.parse::<i32>().ok()?;
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let time = NaiveTime::parse_from_str(time_part, "%H:%M:%S").ok()?;
    Some(date.and_time(time))
}

/// JS `parseFloat(x) || 0`: unparseable or empty reads as 0.
fn js_parse_f64(value: Option<&str>) -> f64 {
    value.and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0)
}

/// JS `parseInt(x) || 0`: unparseable or empty reads as 0.
fn js_parse_i64(value: Option<&str>) -> i64 {
    value.and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0)
}

/// JS `Math.round`: halves round toward +∞ (Rust's `.round()` differs for negatives).
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn build_client() -> Result<Client, ImportError> {
    Client::builder()
        .build()
        .map_err(|err| ImportError::Pipeline(format!("cannot build the HTTP client: {err}")))
}

/// A client that stops at the login POST's redirect so the 302's Set-Cookie
/// stays readable. reqwest's blocking API only exposes redirect policies at
/// client level, hence the separate client instead of a per-request policy.
fn build_no_redirect_client() -> Result<Client, ImportError> {
    Client::builder()
        .redirect(Policy::none())
        .build()
        .map_err(|err| ImportError::Pipeline(format!("cannot build the HTTP client: {err}")))
}

/// One GET. `cookie` is the Drupal session pair (`name=value`), threaded
/// through every request by hand — like the backend's
/// `fetch(url, { headers: { Cookie: cookie } })`. The desktop keeps no cookie
/// jar; an empty cookie (the pre-login page fetch) sends no header at all.
fn get_html(client: &Client, cookie: &str, url: &str) -> Result<String, ImportError> {
    let mut request = client.get(url);
    if !cookie.is_empty() {
        request = request.header(COOKIE, cookie);
    }
    let response = request
        .send()
        .map_err(|err| net_error("request failed", err))?;
    let status = response.status();
    if !status.is_success() {
        return Err(ImportError::Pipeline(format!(
            "vstabi.info responded with {status} to {url}"
        )));
    }
    response
        .text()
        .map_err(|err| net_error("could not read the response", err))
}

// ---------------------------------------------------------------------------
// Cloud authentication
// ---------------------------------------------------------------------------

/// The value of `<input name="..." value="...">` — the login page's CSRF token.
fn extract_form_field(html: &str, name: &str) -> Option<String> {
    let sel = selector(&format!("input[name=\"{name}\"]"));
    Html::parse_document(html)
        .select(&sel)
        .next()
        .and_then(|el| el.value().attr("value"))
        .map(str::to_owned)
}

/// Log in and return the Drupal session cookie pair (`name=value`) for the
/// authenticated fetches. The backend's `login`; the cookie is memory-only.
fn login(client: &Client, creds: &VbarCredentials) -> Result<String, ImportError> {
    // 1. Fetch the login page to extract the CSRF form_build_id.
    let login_page = get_html(client, "", LOGIN_URL)?;
    let form_build_id = extract_form_field(&login_page, "form_build_id")
        .ok_or_else(|| auth_error("Could not extract form_build_id from vstabi.info login page"))?;

    // 2. POST credentials – stop at the redirect so we can read Set-Cookie.
    let no_redirect = build_no_redirect_client()?;
    let response = no_redirect
        .post(LOGIN_URL)
        .form(&[
            ("name", creds.username.as_str()),
            ("pass", creds.password.as_str()),
            ("form_build_id", form_build_id.as_str()),
            ("form_id", "user_login"),
            ("op", "Anmelden"),
        ])
        .send()
        .map_err(|err| net_error("login request failed", err))?;

    // Drupal redirects away from the login page on success.
    let status = response.status();
    let location = response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if (status != StatusCode::MOVED_PERMANENTLY && status != StatusCode::FOUND)
        || location.contains("/user/login")
    {
        return Err(auth_error(
            "Login failed: invalid credentials or unexpected response from vstabi.info",
        ));
    }

    // Extract the Drupal session cookie pair (SESS* or SSESS*) — the backend's
    // `rawCookies.match(/S?SESS\w+=[^;]+/)`. The pair rides along as a Cookie
    // header on every later request; it is never written to disk.
    let cookie = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| SESSION_COOKIE_RE.find(value).map(|m| m.as_str().to_owned()))
        .ok_or_else(|| {
            auth_error("Login failed: session cookie not found in vstabi.info response")
        })?;
    Ok(cookie)
}

// ---------------------------------------------------------------------------
// Flight list pagination
// ---------------------------------------------------------------------------

/// Every flight id on the cloud (paginated `?action=flightlist`), plus the session
/// `Sid` carried by the page's hrefs. Ids keep insertion order, like the backend's
/// JS `Set`.
fn fetch_all_flight_ids(client: &Client, cookie: &str) -> Result<(Vec<i64>, String), ImportError> {
    let mut flight_ids: Vec<i64> = Vec::new();
    let mut sid = String::new();
    let mut start: i64 = 0;

    loop {
        let url = format!("{CLOUD_URL}?action=flightlist&start={start}");
        let html = get_html(client, cookie, &url)?;
        let document = Html::parse_document(&html);

        // Collect all hrefs from anchor elements that contain flightno.
        let hrefs: Vec<String> = document
            .select(&selector("a[href]"))
            .filter_map(|el| el.value().attr("href"))
            .filter(|href| href.contains("flightno="))
            .map(str::to_owned)
            .collect();

        if hrefs.is_empty() {
            break;
        }

        for href in &hrefs {
            let flight_id = FLIGHT_NO_RE
                .captures(href)
                .and_then(|caps| caps[1].parse::<i64>().ok());
            if let Some(id) = flight_id
                && !flight_ids.contains(&id)
            {
                flight_ids.push(id);
            }
            // Extract Sid from the first href that contains it.
            if sid.is_empty() && let Some(caps) = SID_RE.captures(href) {
                sid = caps[1].to_owned();
            }
        }

        start += PAGE_SIZE;
    }

    Ok((flight_ids, sid))
}

// ---------------------------------------------------------------------------
// Per-flight HTML download and textarea extraction
// ---------------------------------------------------------------------------

fn download_flights(
    client: &Client,
    cookie: &str,
    flight_ids: &[i64],
    dest_dir: &Path,
    sid: &str,
    mut reporter: Option<&mut ProgressReporter>,
) -> Result<(), ImportError> {
    fs::create_dir_all(dest_dir)?;

    let mut fetch_count = 0usize;
    for (i, flight_id) in flight_ids.iter().enumerate() {
        if let Some(reporter) = reporter.as_deref_mut() {
            reporter.report(
                "flights",
                &format!("Downloading flight {} of {}…", i + 1, flight_ids.len()),
                i as i64 + 1,
                flight_ids.len() as i64,
            )?;
        }

        // Skip flights whose CSV files already exist on disk.
        if dest_dir.join(format!("F{flight_id}_event.csv")).exists() {
            continue;
        }

        eprintln!(
            "HeliLog: downloading data for flight {flight_id} ({}/{})...",
            i + 1,
            flight_ids.len()
        );
        // Polite delay between requests (skip before the first download).
        if fetch_count > 0 {
            std::thread::sleep(FETCH_DELAY);
        }
        fetch_count += 1;

        let url = format!("{CLOUD_URL}?action=edit_flight&Sid={sid}&flightno={flight_id}");
        let html = get_html(client, cookie, &url)?;
        let document = Html::parse_document(&html);

        // [0] event log, [1] telemetry — empty when the page has fewer textareas.
        let textareas: Vec<String> = document
            .select(&selector("textarea"))
            .map(|el| el.text().collect::<String>())
            .map(|text| text.trim().to_owned())
            .collect();

        let event_log = textareas.first().map(String::as_str).unwrap_or("");
        let telemetry = textareas.get(1).map(String::as_str).unwrap_or("");

        if !event_log.is_empty() {
            fs::write(dest_dir.join(format!("F{flight_id}_event.csv")), event_log)?;
        } else {
            eprintln!("HeliLog: no event log found for flight {flight_id}, skipping...");
            if let Some(reporter) = reporter.as_deref_mut() {
                reporter.warn(&format!(
                    "Flight {flight_id}: no event log on VBar Cloud — skipped"
                ))?;
            }
        }
        if !telemetry.is_empty() {
            fs::write(
                dest_dir.join(format!("F{flight_id}_telemetry.csv")),
                telemetry,
            )?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Battery overview list + per-battery flight-log CSV download
// ---------------------------------------------------------------------------

/// One battery from the "All batteries overview" table.
struct BatteryInfo {
    /// "bt_14" — the cloud's battery identifier.
    id: String,
    /// User-assigned pack name.
    name: String,
    /// mAh.
    capacity: i64,
    cells: i64,
}

/// A [`BatteryInfo`] joined with the flightnos its downloaded log CSV lists.
#[derive(Debug, Clone)]
struct ParsedBatteryWithFlights {
    pub name: String,
    pub capacity: i64,
    pub cells: i64,
    pub flight_nos: Vec<i64>,
}

fn battery_log_file_name(id: &str) -> String {
    // `id.replace(/[^\w-]/g, '')` — ids are "bt_<n>", so this is a no-op in
    // practice; keep the sanitising for parity.
    let cleaned: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    format!("{cleaned}_log.csv")
}

/// Text of a "<line1><br><line2>" cell up to the first `<br>`, whitespace-collapsed
/// (the backend's `firstLine`).
fn first_line(cell_html: &str) -> String {
    let head = BR_RE.split(cell_html).next().unwrap_or("");
    let fragment = Html::parse_fragment(head);
    let text: String = fragment.root_element().text().collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parse the "All batteries overview" table. Each battery row holds cells +
/// capacity, the pack name, and a "Details" link carrying `name=bt_<n>`. The pack
/// name/capacity/cells live only here — the flight-log CSV does not repeat them.
fn parse_battery_list_html(html: &str) -> Vec<BatteryInfo> {
    let document = Html::parse_document(html);
    let batt_link = selector("a[href*=\"action=edit_batt\"]");
    let td_sel = selector("td");
    let mut entries: Vec<BatteryInfo> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Row layout: td[0] "<n> Cells<br><cap> mAh", td[1] "<name><br><username>".
    // The backend walks `anchor.closest('tr').find('td')`; iterating rows and
    // looking for the link inside is the same join without `closest`.
    for row in document.select(&selector("tr")) {
        let Some(link) = row.select(&batt_link).next() else {
            continue;
        };
        let Some(href) = link.value().attr("href") else {
            continue;
        };
        let Some(caps) = BATTERY_ID_RE.captures(href) else {
            continue;
        };
        let id = &caps[1];
        if seen.contains(id) {
            continue;
        }

        let tds: Vec<ElementRef> = row.select(&td_sel).collect();
        let cells_cap: String = tds.first().map(|td| td.text().collect()).unwrap_or_default();
        let capacity = CAPACITY_RE
            .captures(&cells_cap)
            .and_then(|caps| {
                let digits: String = caps[1]
                    .chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect();
                digits.parse::<i64>().ok()
            })
            .unwrap_or(0);
        let cells = CELLS_RE
            .captures(&cells_cap)
            .and_then(|caps| caps[1].parse::<i64>().ok())
            .unwrap_or(0);
        let name = tds
            .get(1)
            .map(|td| first_line(&td.inner_html()))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.to_owned());

        seen.insert(id.to_owned());
        entries.push(BatteryInfo {
            id: id.to_owned(),
            name,
            capacity,
            cells,
        });
    }

    entries
}

/// List phase — mirrors [`fetch_all_flight_ids`]. Paginates the battery overview,
/// collecting one [`BatteryInfo`] per battery id plus the session `Sid` from a
/// "Details" href. Pure network, nothing persisted: the pack name/capacity/cells
/// it reads exist only here and are carried in memory into the [`ParsedImport`].
fn fetch_all_battery_infos(client: &Client, cookie: &str) -> Result<(Vec<BatteryInfo>, String), ImportError> {
    let mut all: Vec<BatteryInfo> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut sid = String::new();
    let mut start: i64 = 0;

    loop {
        // ?action=battlist defaults to the logged-in account — no Aid needed.
        let url = format!("{CLOUD_URL}?action=battlist&start={start}");
        let html = get_html(client, cookie, &url)?;

        if sid.is_empty() && let Some(caps) = SID_RE.captures(&html) {
            sid = caps[1].to_owned();
        }

        let fresh: Vec<BatteryInfo> = parse_battery_list_html(&html)
            .into_iter()
            .filter(|entry| !seen.contains(&entry.id))
            .collect();
        if fresh.is_empty() {
            break;
        }
        for entry in fresh {
            seen.insert(entry.id.clone());
            all.push(entry);
        }
        start += PAGE_SIZE;
        std::thread::sleep(FETCH_DELAY);
    }

    Ok((all, sid))
}

/// Download phase — mirrors [`download_flights`]. Fetches one flight-log CSV per
/// battery id. Unlike the immutable per-flight pages, a pack's log grows every
/// time it is reused, so these are always re-fetched (no skip-if-exists).
fn download_battery_logs(
    client: &Client,
    cookie: &str,
    ids: &[String],
    dest_dir: &Path,
    sid: &str,
) -> Result<(), ImportError> {
    fs::create_dir_all(dest_dir)?;
    for (i, id) in ids.iter().enumerate() {
        eprintln!(
            "HeliLog: downloading battery log {id} ({}/{})...",
            i + 1,
            ids.len()
        );
        if i > 0 {
            std::thread::sleep(FETCH_DELAY);
        }
        let url = format!("{BATTERY_LOG_URL}?view=-1&file={id}&Sid={sid}");
        let csv = get_html(client, cookie, &url)?;
        fs::write(dest_dir.join(battery_log_file_name(id)), csv)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// CSV parsing
// ---------------------------------------------------------------------------

struct EventData {
    start_date: NaiveDateTime,
    duration: i64,
    model_name: String,
    min_voltage: Option<f64>,
    max_current: Option<f64>,
}

/// Parse an event log's content. `None` when the first line carries no parsable
/// start timestamp (the backend's `null`).
fn parse_event_csv(content: &str) -> Option<EventData> {
    let lines: Vec<&str> = content.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return None;
    }

    // First line: "DD.MM.YYYY HH:MM:SS;VStabi Start -- MODEL -- ..."
    let (first_ts, start_msg) = lines[0].split_once(';')?;
    let start_date = parse_german_date(first_ts)?;

    // Model name from "VStabi Start -- NAME -- ..." (trailing fields optional in
    // older firmware).
    let model_name = match start_msg.split_once("VStabi Start -- ") {
        None => "Unknown".to_owned(),
        Some((_, "")) => "Unknown".to_owned(),
        Some((_, after_start)) => after_start
            .split(" -- ")
            .next()
            .unwrap_or("")
            .trim()
            .to_owned(),
    };

    // End timestamp from the "VBar Logfile End" line (used as a duration fallback).
    let mut end_date: Option<NaiveDateTime> = None;
    for line in lines.iter().rev() {
        if line.contains("VBar Logfile End") {
            end_date = line
                .split_once(';')
                .and_then(|(ts, _)| parse_german_date(ts));
            break;
        }
    }

    // Min voltage and max current from "Aus - Regler" motor-off entries.
    let mut min_voltage: Option<f64> = None;
    let mut max_current: Option<f64> = None;
    for line in &lines {
        if !line.contains("Aus - Regler") {
            continue;
        }
        if let Some(caps) = UMIN_RE.captures(line)
            && let Ok(v) = caps[1].parse::<f64>()
            && min_voltage.is_none_or(|current| v < current)
        {
            min_voltage = Some(v);
        }
        if let Some(caps) = IMAX_RE.captures(line)
            && let Ok(a) = caps[1].parse::<f64>()
            && max_current.is_none_or(|current| a > current)
        {
            max_current = Some(a);
        }
    }

    // Duration: sum of motor cycles.
    // Each cycle runs from "Motorschalter Motor An" + 1 s (the +1 accounts for the
    // sub-second delay between the preceding idle-spool event and the actual
    // throttle-active state, both of which are logged at the same wall-clock
    // second) to the next "Motorschalter Leerlauf Durchstarten" (pilot moving
    // throttle to idle before shutdown). This matches the duration reported by the
    // VBar Cloud UI. Fallback: the full log span (VStabi Start → VBar Logfile End)
    // when no motor cycles are found.
    let mut total_duration: i64 = 0;
    let mut motor_an_time: Option<NaiveDateTime> = None;
    for line in &lines {
        let Some((ts_str, msg)) = line.split_once(';') else {
            continue;
        };
        let Some(ts) = parse_german_date(ts_str) else {
            continue;
        };
        if msg.contains("Motorschalter Motor An") {
            motor_an_time = Some(ts + TimeDelta::seconds(1));
        } else if msg.contains("Motorschalter Leerlauf Durchstarten")
            && let Some(an) = motor_an_time.take()
        {
            total_duration += (ts - an).num_seconds().max(0);
        }
    }
    if total_duration == 0 && let Some(end) = end_date {
        total_duration = (end - start_date).num_seconds();
    }
    let duration = total_duration.max(5);

    Some(EventData {
        start_date,
        duration,
        model_name,
        min_voltage,
        max_current,
    })
}

/// Parse a telemetry CSV (header row + `;`-separated data rows) into one point
/// per second — rows sharing a second are averaged, like the backend.
fn parse_telemetry_csv(content: &str) -> Vec<ParsedTelemetryPoint> {
    let lines: Vec<&str> = content.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // First line is the header; data starts at index 1.
    let mut buckets: BTreeMap<i64, Vec<ParsedTelemetryPoint>> = BTreeMap::new();
    for line in lines.iter().skip(1) {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 7 {
            continue;
        }
        let Some(timestamp) = parse_german_date(parts[0]) else {
            continue;
        };
        let point = ParsedTelemetryPoint {
            timestamp: local_naive_to_utc(timestamp),
            current: js_parse_f64(parts.get(1).copied()),
            voltage: js_parse_f64(parts.get(2).copied()),
            charge_used: js_parse_f64(parts.get(3).copied()),
            headspeed: js_parse_i64(parts.get(4).copied()),
            pwm: js_parse_i64(parts.get(5).copied()),
            temp: js_parse_f64(parts.get(6).copied()),
        };
        // Bucket key: the whole second (UTC, after the local→UTC conversion).
        let second = point.timestamp.and_utc().timestamp();
        buckets.entry(second).or_default().push(point);
    }

    buckets
        .into_values()
        .map(|points| average_bucket(&points))
        .collect()
}

/// Average the rows of one per-second bucket (the backend's bucket mapper):
/// floats to one decimal, rotor speed and throttle as integers — JS `Math.round`
/// semantics throughout.
fn average_bucket(points: &[ParsedTelemetryPoint]) -> ParsedTelemetryPoint {
    let count = points.len() as f64;
    let avg = |pick: fn(&ParsedTelemetryPoint) -> f64| {
        let sum: f64 = points.iter().map(pick).sum();
        js_round(sum / count * 10.0) / 10.0
    };
    ParsedTelemetryPoint {
        // Every row in the bucket shares its whole second.
        timestamp: points[0].timestamp,
        current: avg(|p| p.current),
        voltage: avg(|p| p.voltage),
        charge_used: avg(|p| p.charge_used),
        headspeed: js_round(points.iter().map(|p| p.headspeed as f64).sum::<f64>() / count) as i64,
        pwm: js_round(points.iter().map(|p| p.pwm as f64).sum::<f64>() / count) as i64,
        temp: avg(|p| p.temp),
    }
}

// ---------------------------------------------------------------------------
// Disk → ParsedImport
// ---------------------------------------------------------------------------

/// Parse every `F<id>_event.csv` (+ optional `F<id>_telemetry.csv`) in
/// `raw_data_path` into flights. Files are read in name order (the backend reads
/// them in `readdir` order; only the first-seen model spelling depends on order).
fn parse_csv_files(raw_data_path: &Path) -> Result<ParsedImport, ImportError> {
    let mut event_files: Vec<(String, std::path::PathBuf)> = fs::read_dir(raw_data_path)?
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, entry.path())
        })
        .filter(|(name, _)| EVENT_FILE_RE.is_match(name))
        .collect();
    event_files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut flights: Vec<ParsedFlight> = Vec::new();
    let mut model_names: Vec<String> = Vec::new();

    for (file_name, event_path) in &event_files {
        // "F1751024269_event.csv" → "F1751024269" — the battery join key.
        let Some(flight_id) = file_name.strip_suffix("_event.csv") else {
            continue;
        };
        // Lossy UTF-8 like the backend's `readFileSync(…, 'utf8')`.
        let bytes = fs::read(event_path)?;
        let event_content = String::from_utf8_lossy(&bytes);
        let Some(parsed) = parse_event_csv(&event_content) else {
            continue;
        };

        if !model_names.contains(&parsed.model_name) {
            model_names.push(parsed.model_name.clone());
        }

        // Parse telemetry if the file exists.
        let telemetry_path = event_path.with_file_name(format!("{flight_id}_telemetry.csv"));
        let telemetry = if telemetry_path.exists() {
            let bytes = fs::read(&telemetry_path)?;
            let tel_content = String::from_utf8_lossy(&bytes);
            parse_telemetry_csv(&tel_content)
        } else {
            Vec::new()
        };

        let charge_used = telemetry.last().map(|p| p.charge_used);
        let max_power = if telemetry.is_empty() {
            None
        } else {
            let max_raw = telemetry
                .iter()
                .map(|p| p.current * p.voltage)
                .fold(f64::NEG_INFINITY, f64::max);
            Some(js_round(max_raw * 100.0) / 100.0)
        };
        let max_rpm = telemetry.iter().map(|p| p.headspeed).max();

        flights.push(ParsedFlight {
            date: local_naive_to_utc(parsed.start_date),
            duration: parsed.duration,
            model_name: parsed.model_name,
            min_voltage: parsed.min_voltage,
            max_current: parsed.max_current,
            max_power,
            max_rpm,
            charge_used,
            telemetry,
            battery_name: None,
            source_id: Some(flight_id.to_owned()),
            fingerprints: vec![vbar_fingerprint(flight_id)],
        });
    }

    let models = model_names
        .into_iter()
        .map(|name| ParsedModel { name })
        .collect();
    Ok(ParsedImport {
        models,
        flights,
        batteries: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Battery flight-log parsing + flight matching
// ---------------------------------------------------------------------------

/// Collect the flightno of every row in a battery flight-log CSV. Rows are
/// semicolon-separated with no header:
/// `usedAt;cFull;cUsed;flightTime;uMin;iMax;uEmpty;batteryHwId;flightno;model`
fn parse_battery_log_csv(content: &str) -> Vec<i64> {
    let mut nos: Vec<i64> = Vec::new();
    for line in content.split('\n') {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 9 {
            continue;
        }
        let no = js_parse_i64(Some(parts[8]));
        if no != 0 && !nos.contains(&no) {
            nos.push(no);
        }
    }
    nos
}

/// Pair each in-memory [`BatteryInfo`] with the flightnos from its downloaded
/// `<bat-id>_log.csv` on disk. Mirrors [`parse_csv_files`]: reads only the saved
/// CSVs; a missing log leaves the pack without flights.
fn read_battery_logs(
    raw_data_path: &Path,
    infos: &[BatteryInfo],
) -> Result<Vec<ParsedBatteryWithFlights>, ImportError> {
    let mut batteries = Vec::with_capacity(infos.len());
    for info in infos {
        let csv_path = raw_data_path.join(battery_log_file_name(&info.id));
        let flight_nos = if csv_path.exists() {
            let bytes = fs::read(&csv_path)?;
            let content = String::from_utf8_lossy(&bytes);
            parse_battery_log_csv(&content)
        } else {
            Vec::new()
        };
        batteries.push(ParsedBatteryWithFlights {
            name: info.name.clone(),
            capacity: info.capacity,
            cells: info.cells,
            flight_nos,
        });
    }
    Ok(batteries)
}

/// Set `flight.battery_name` by joining `flight.source_id` ("F<flightno>") against
/// each battery's `flight_nos`. Mutates the flights in place. When two packs claim
/// the same flightno, the first one wins (with a warning).
fn annotate_flights_with_batteries(
    flights: &mut [ParsedFlight],
    batteries: &[ParsedBatteryWithFlights],
) {
    let mut by_flight_no: HashMap<i64, String> = HashMap::new();
    for battery in batteries {
        for no in &battery.flight_nos {
            match by_flight_no.get(no) {
                Some(existing) if existing != &battery.name => {
                    eprintln!(
                        "vbar-cloud: flight {no} is claimed by batteries \"{}\" and \"{}\"; keeping \"{}\"",
                        existing, battery.name, existing
                    );
                    continue;
                }
                _ => {
                    by_flight_no.insert(*no, battery.name.clone());
                }
            }
        }
    }

    for flight in flights {
        let Some(source_id) = flight.source_id.as_deref() else {
            continue;
        };
        let Some(caps) = SOURCE_ID_RE.captures(source_id) else {
            continue;
        };
        let Ok(no) = caps[1].parse::<i64>() else {
            continue;
        };
        if let Some(name) = by_flight_no.get(&no) {
            flight.battery_name = Some(name.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Parser export
// ---------------------------------------------------------------------------

/// The battery phase: overview list → per-battery flight-log CSVs → flight links.
/// Pack metadata stays in memory (never written to disk). A failure here degrades
/// to a warning — the flights are already parsed.
fn run_battery_phase(
    client: &Client,
    cookie: &str,
    parsed: &mut ParsedImport,
    dest_dir: &Path,
    flight_sid: &str,
    mut reporter: Option<&mut ProgressReporter>,
) -> Result<(), ImportError> {
    if let Some(reporter) = reporter.as_deref_mut() {
        reporter.report("batteries", "Retrieving battery list…", 0, 0)?;
    }
    let (infos, batt_sid) = fetch_all_battery_infos(client, cookie)?;
    eprintln!(
        "HeliLog: retrieved {} batteries. Downloading battery logs...",
        infos.len()
    );
    if let Some(reporter) = reporter {
        reporter.report(
            "batteries",
            &format!(
                "Downloading {} battery log{}…",
                infos.len(),
                if infos.len() == 1 { "" } else { "s" }
            ),
            0,
            infos.len() as i64,
        )?;
    }
    let ids: Vec<String> = infos.iter().map(|info| info.id.clone()).collect();
    let sid = if batt_sid.is_empty() { flight_sid } else { &batt_sid };
    download_battery_logs(client, cookie, &ids, dest_dir, sid)?;

    let batteries = read_battery_logs(dest_dir, &infos)?;
    annotate_flights_with_batteries(&mut parsed.flights, &batteries);
    parsed.batteries = batteries
        .into_iter()
        .map(|battery| ParsedBattery {
            name: battery.name,
            capacity: battery.capacity,
            // The overview always yields a number (0 when the page hides it).
            cells: Some(battery.cells),
        })
        .collect();
    Ok(())
}

/// Full VBar Cloud import: login → flight list → per-flight download → battery
/// phase → [`ParsedImport`]. Mirrors the backend's `vbarV2Parser.parse`; the raw
/// files land in `dest_dir` (skipped when already present — the reimport path).
pub fn parse_vbar_dir(
    dest_dir: &Path,
    creds: &VbarCredentials,
    mut reporter: Option<&mut ProgressReporter>,
) -> Result<ParsedImport, ImportError> {
    if creds.username.trim().is_empty() || creds.password.is_empty() {
        return Err(ImportError::Pipeline(
            "vbar-cloud requires options.username and options.password".to_owned(),
        ));
    }
    let client = build_client()?;

    // Download phase: login, fetch the full flight list, download only the flights
    // missing on disk.
    if let Some(reporter) = reporter.as_deref_mut() {
        reporter.report("login", "Logging in to VBar Cloud…", 0, 0)?;
    }
    let cookie = login(&client, creds)?;
    eprintln!(
        "HeliLog: login successful, session cookie obtained. Starting flight list retrieval..."
    );
    if let Some(reporter) = reporter.as_deref_mut() {
        reporter.report("flights", "Retrieving flight list…", 0, 0)?;
    }
    let (flight_ids, sid) = fetch_all_flight_ids(&client, &cookie)?;
    eprintln!(
        "HeliLog: retrieved {} flight IDs. Starting download of flight data...",
        flight_ids.len()
    );
    if let Some(reporter) = reporter.as_deref_mut() {
        reporter.report(
            "flights",
            &format!(
                "Found {} flight{}",
                flight_ids.len(),
                if flight_ids.len() == 1 { "" } else { "s" }
            ),
            0,
            flight_ids.len() as i64,
        )?;
    }
    download_flights(&client, &cookie, &flight_ids, dest_dir, &sid, reporter.as_deref_mut())?;

    let mut parsed = parse_csv_files(dest_dir)?;

    // Battery phase: overview list → per-battery flight-log CSV → flight links.
    // A failure here is non-fatal — the flights are already parsed.
    if let Err(err) = run_battery_phase(
        &client,
        &cookie,
        &mut parsed,
        dest_dir,
        &sid,
        reporter.as_deref_mut(),
    ) {
        eprintln!(
            "HeliLog: vbar-cloud battery extraction failed, continuing without batteries: {err}"
        );
        if let Some(reporter) = reporter {
            reporter.warn("Battery data could not be downloaded from VBar Cloud")?;
        }
    }

    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};
    use std::path::PathBuf;

    fn testdata_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/import/testdata/vbar")
    }

    /// Format a stored UTC timestamp as radio-local `YYYY-MM-DDTHH:MM:SS` for
    /// timezone-safe comparisons (the backend test's `localISOString`).
    fn local_iso(value: &NaiveDateTime) -> String {
        Local
            .from_utc_datetime(value)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string()
    }

    struct ExpectedFlight {
        model_name: &'static str,
        date: &'static str,
        duration: i64,
        min_voltage: Option<f64>,
        max_current: Option<f64>,
        charge_used: Option<f64>,
        max_power: Option<f64>,
        max_rpm: Option<i64>,
        telemetry_length: usize,
    }

    // testdata/vbar/ holds the backend's fixtures:
    //   F1751024269_event.csv + _telemetry.csv — a short OXY 5 flight (2 telemetry
    //                                            seconds, motor-cycle duration)
    //   F1585085523_event.csv                  — a TREX 600 flight, no telemetry,
    //                                            old-firmware start line
    //   F1749579155_event.csv                  — an empty log (parses to nothing)
    //   bt_14_log.csv / bt_16_log.csv          — battery flight logs
    const EXPECTED_FLIGHTS: &[ExpectedFlight] = &[
        ExpectedFlight {
            model_name: "OXY 5",
            date: "2025-06-27T11:37:50",
            duration: 15,
            min_voltage: Some(26.9),
            max_current: Some(12.6),
            charge_used: Some(50.0),
            max_power: Some(338.94),
            max_rpm: Some(1200),
            telemetry_length: 2,
        },
        ExpectedFlight {
            model_name: "TREX 600",
            date: "2020-03-24T21:32:03",
            duration: 145,
            min_voltage: None,
            max_current: None,
            charge_used: None,
            max_power: None,
            max_rpm: None,
            telemetry_length: 0,
        },
    ];

    #[test]
    fn parses_all_flights_with_correct_values() {
        let result = parse_csv_files(&testdata_dir()).expect("parse testdata");
        assert_eq!(result.flights.len(), 2, "the empty log parses to nothing");
        for expected in EXPECTED_FLIGHTS {
            let flight = result
                .flights
                .iter()
                .find(|f| f.model_name == expected.model_name)
                .unwrap_or_else(|| panic!("flight {}", expected.model_name));
            assert_eq!(local_iso(&flight.date), expected.date);
            assert_eq!(flight.duration, expected.duration);
            assert_eq!(flight.min_voltage, expected.min_voltage);
            assert_eq!(flight.max_current, expected.max_current);
            assert_eq!(flight.charge_used, expected.charge_used);
            assert_eq!(flight.max_power, expected.max_power);
            assert_eq!(flight.max_rpm, expected.max_rpm);
            assert_eq!(flight.telemetry.len(), expected.telemetry_length);
            // sourceId is the battery join key, never persisted.
            assert!(flight.source_id.as_deref().is_some_and(|id| id.starts_with('F')));
        }
    }

    #[test]
    fn battery_log_csv_collects_flightnos_and_ignores_short_blank_lines() {
        let csv = [
            "27.06.2025 11:40:50;5000;23;17;0.0;12.6;27.1;0020029606;1751024269;OXY 5",
            "",
            "garbage;row",
            "27.06.2025 13:50:51;5000;2715;321;24.1;88.8;26.3;0020029606;1751031777;OXY 5",
        ]
        .join("\n");
        assert_eq!(
            parse_battery_log_csv(&csv),
            vec![1751024269, 1751031777]
        );
    }

    fn info(id: &str, name: &str) -> BatteryInfo {
        BatteryInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            capacity: 5000,
            cells: 6,
        }
    }

    #[test]
    fn read_battery_logs_pairs_each_info_with_its_log() {
        let batteries = read_battery_logs(
            &testdata_dir(),
            &[info("bt_16", "Neuer Akku 16"), info("bt_14", "02 1st")],
        )
        .expect("read battery logs");
        // Order follows the `infos` argument, so index into it.
        let bt16 = &batteries[0];
        let bt14 = &batteries[1];

        assert_eq!(bt16.name, "Neuer Akku 16");
        let mut nos = bt16.flight_nos.clone();
        nos.sort();
        assert_eq!(nos, vec![1751024269, 1751031777]);
        assert_eq!(bt14.flight_nos, vec![1640604638]);
    }

    #[test]
    fn read_battery_logs_missing_log_is_empty() {
        let batteries = read_battery_logs(&testdata_dir(), &[info("bt_999", "no log")])
            .expect("read battery logs");
        assert_eq!(batteries.len(), 1);
        assert!(batteries[0].flight_nos.is_empty());
    }

    fn flight(source_id: &str) -> ParsedFlight {
        let date = local_naive_to_utc(
            NaiveDate::from_ymd_opt(2025, 6, 27)
                .unwrap()
                .and_hms_opt(11, 37, 50)
                .unwrap(),
        );
        ParsedFlight {
            date,
            duration: 15,
            model_name: "OXY 5".to_owned(),
            min_voltage: None,
            max_current: None,
            max_power: None,
            max_rpm: None,
            charge_used: None,
            telemetry: Vec::new(),
            battery_name: None,
            source_id: Some(source_id.to_owned()),
            fingerprints: vec![vbar_fingerprint(source_id)],
        }
    }

    fn battery(name: &str, flight_nos: Vec<i64>) -> ParsedBatteryWithFlights {
        ParsedBatteryWithFlights {
            name: name.to_owned(),
            capacity: 5000,
            cells: 6,
            flight_nos,
        }
    }

    #[test]
    fn annotate_links_a_flight_whose_id_appears_in_a_battery_list() {
        let mut flights = vec![flight("F1751024269"), flight("F999")];
        annotate_flights_with_batteries(&mut flights, &[battery("pack a", vec![1751024269])]);
        assert_eq!(flights[0].battery_name.as_deref(), Some("pack a"));
        assert_eq!(flights[1].battery_name, None);
    }

    #[test]
    fn annotate_keeps_the_first_battery_when_two_claim_the_same_flight() {
        let mut flights = vec![flight("F1751024269")];
        annotate_flights_with_batteries(
            &mut flights,
            &[
                battery("pack a", vec![1751024269]),
                battery("pack b", vec![1751024269]),
            ],
        );
        assert_eq!(flights[0].battery_name.as_deref(), Some("pack a"));
    }

    #[test]
    fn annotate_links_a_parsed_flight_to_the_pack_whose_log_lists_its_flightno() {
        let mut parsed = parse_csv_files(&testdata_dir()).expect("parse testdata");
        let batteries = read_battery_logs(
            &testdata_dir(),
            &[BatteryInfo {
                id: "bt_16".to_owned(),
                name: "Neuer Akku 16".to_owned(),
                capacity: 4958,
                cells: 7,
            }],
        )
        .expect("read battery logs");
        annotate_flights_with_batteries(&mut parsed.flights, &batteries);

        let oxy = parsed
            .flights
            .iter()
            .find(|f| f.model_name == "OXY 5")
            .unwrap();
        let trex = parsed
            .flights
            .iter()
            .find(|f| f.model_name == "TREX 600")
            .unwrap();
        assert_eq!(oxy.battery_name.as_deref(), Some("Neuer Akku 16"));
        assert_eq!(trex.battery_name, None);
    }

    #[test]
    fn event_log_without_a_parsable_start_line_is_skipped() {
        assert!(parse_event_csv("").is_none());
        assert!(parse_event_csv("no timestamp here\n").is_none());
    }

    #[test]
    fn telemetry_rows_sharing_a_second_are_averaged() {
        let csv = "\
27.06.2025 11:39:19;I(A);U(V);(Q)mAh;Headspeed(rpm);PWM(%);Temp(C)
27.06.2025 11:39:19;10.0;27.0;10.0;1400;50;25
27.06.2025 11:39:19;20.0;28.0;30.0;1600;70;29
27.06.2025 11:39:20;5.0;27.5;40.0;1500;60;30
";
        let points = parse_telemetry_csv(csv);
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].current, 15.0);
        assert_eq!(points[0].voltage, 27.5);
        assert_eq!(points[0].charge_used, 20.0);
        assert_eq!(points[0].headspeed, 1500);
        assert_eq!(points[0].pwm, 60);
        assert_eq!(points[0].temp, 27.0);
        assert_eq!(points[1].current, 5.0);
    }
}