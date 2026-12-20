//! Pure telemetry aggregation, continuation detection, and cell-count inference — Rust port of
//! `apps/backend/src/shared/telemetry-metrics.ts`.
//! No I/O: everything operates on plain sample data so it stays unit-testable and works for
//! both `ParsedTelemetryPoint` (import) and `db::flights::TelemetryPoint` (flight detail/merge).

/// Common numeric telemetry fields shared by parsed and persisted telemetry points
/// (mirrors `TelemetryMetricsPoint` in `apps/backend/src/shared/telemetry-metrics.ts`).
pub trait TelemetryMetricsPoint {
    fn current(&self) -> f64;
    fn voltage(&self) -> f64;
    fn charge_used(&self) -> f64;
    fn headspeed(&self) -> i64;
}

impl TelemetryMetricsPoint for crate::import::types::ParsedTelemetryPoint {
    fn current(&self) -> f64 { self.current }
    fn voltage(&self) -> f64 { self.voltage }
    fn charge_used(&self) -> f64 { self.charge_used }
    fn headspeed(&self) -> i64 { self.headspeed }
}

/// A per-second sample counts as "spinning" when headspeed exceeds this (rpm) …
pub const SPIN_RPM_MIN: f64 = 100.0;
/// … or when ESC current draw exceeds this (A).
pub const SPIN_CURRENT_MIN: f64 = 2.0;

/// Flight duration for an ESC-telemetry flight: the number of ~1 Hz samples in which
/// the rotor was turning or the ESC was pulling current.
pub fn count_spin_seconds<P: TelemetryMetricsPoint>(points: &[P]) -> i64 {
    points
        .iter()
        .filter(|p| {
            (p.headspeed() as f64) > SPIN_RPM_MIN || p.current() > SPIN_CURRENT_MIN
        })
        .count() as i64
}

/// Aggregate metrics over a flight's telemetry (mirrors `TelemetrySummary`). `None`
/// only where the data cannot support the metric (e.g. no positive voltage sample).
/// Callers that know a source column was absent discard the field themselves.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TelemetrySummary {
    pub min_voltage: Option<f64>,
    pub max_current: Option<f64>,
    pub max_power: Option<f64>,
    pub max_rpm: Option<i64>,
    pub charge_used: Option<f64>,
}

/// The cumulative mAh counter's peak reading. The counter only climbs while the pack
/// stays connected and resets to ~0 when it is unplugged — and the radio keeps logging
/// past the disconnect: dead rows (Vbat/Curr/Capa all 0) for a while, or even a freshly
/// reconnected pack with a reset counter. The raw last row of a log can therefore be 0;
/// the peak is what the flight actually pulled.
fn peak_charge_used<P: TelemetryMetricsPoint>(points: &[P]) -> Option<f64> {
    points.iter().map(|p| p.charge_used()).reduce(f64::max)
}

/// Aggregate metrics over a flight's telemetry.
pub fn summarize_telemetry<P: TelemetryMetricsPoint>(points: &[P]) -> TelemetrySummary {
    if points.is_empty() {
        return TelemetrySummary::default();
    }

    let positive_voltages: Vec<f64> =
        points.iter().map(|p| p.voltage()).filter(|v| *v > 0.0).collect();
    let has_voltage = !positive_voltages.is_empty();

    TelemetrySummary {
        min_voltage: positive_voltages.iter().cloned().fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |min: f64| min.min(v)))
        }),
        max_current: points.iter().map(|p| p.current()).fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |max: f64| max.max(v)))
        }),
        max_power: has_voltage.then(|| {
            let peak = points
                .iter()
                .map(|p| p.current() * p.voltage())
                .fold(f64::NEG_INFINITY, f64::max);
            // JS `Math.round(x * 100) / 100`: round to 2 decimals.
            (peak * 100.0).round() / 100.0
        }),
        max_rpm: points.iter().map(|p| p.headspeed()).max(),
        charge_used: peak_charge_used(points),
    }
}

// ---------------------------------------------------------------------------
// Continuation detection — is `next` the same battery flown again after a brief
// motor-off pause (land, kill motor, spin back up), rather than a fresh flight?
// EdgeTX closes the log at throttle-hold/disarm and opens a new one on the next
// spin-up, so one such outing lands as two logs / two flights.
// ---------------------------------------------------------------------------

/// Largest pause we still treat as one flight (seconds).
pub const MERGE_MAX_GAP_SECONDS: f64 = 300.0;
/// With no usable charge counter, fall back to this much tighter pause.
pub const MERGE_NO_COUNTER_MAX_GAP_SECONDS: f64 = 45.0;
/// The next log's opening charge reading may dip a hair below the previous log's last
/// reading (sensor noise); still treat the counter as continuous.
pub const CHARGE_CONTINUITY_TOLERANCE_MAH: f64 = 30.0;

/// The end of the previous flight (for [`is_continuation_flight`]).
#[derive(Debug, Clone, Copy)]
pub struct ContinuationPrev {
    /// Epoch ms of the previous flight's last telemetry sample.
    pub end_ms: i64,
    /// Previous flight's last cumulative charge reading (mAh), or `None` if unknown.
    pub charge_used: Option<f64>,
}

/// The start of the next flight (for [`is_continuation_flight`]).
#[derive(Debug, Clone, Copy)]
pub struct ContinuationNext {
    /// Epoch ms of the next flight's first telemetry sample.
    pub start_ms: i64,
    /// Next flight's first cumulative charge reading (mAh).
    pub charge_used: f64,
}

/// Whether two consecutive same-model flights look like one battery session. The
/// caller is responsible for checking they share a model and both have telemetry.
pub fn is_continuation_flight(prev: ContinuationPrev, next: ContinuationNext) -> bool {
    let gap_seconds = (next.start_ms - prev.end_ms) as f64 / 1000.0;
    if gap_seconds <= 0.0 || gap_seconds > MERGE_MAX_GAP_SECONDS {
        return false;
    }

    if let Some(charge) = prev.charge_used
        && charge > 0.0
    {
        // The ESC's cumulative mAh counter resets to ~0 only when the pack is
        // unplugged. If the next log opens near where this one ended, it is the
        // same pack still connected.
        return next.charge_used >= charge - CHARGE_CONTINUITY_TOLERANCE_MAH;
    }
    gap_seconds <= MERGE_NO_COUNTER_MAX_GAP_SECONDS
}

// ---------------------------------------------------------------------------
// Cell-count inference from resting voltage, used to show the detected pack
// size on the flight detail screen without a schema column. "Resting" is the
// first sample with current below REST_CURRENT_MAX_A (pre-flight, before load).
// ---------------------------------------------------------------------------

pub const NOMINAL_V_PER_CELL: f64 = 4.1;
pub const REST_CURRENT_MAX_A: f64 = 5.0;

/// Series cell count inferred from the resting pack voltage, or `None` when the
/// log has no usable positive voltage sample.
pub fn detect_cells<P: TelemetryMetricsPoint>(points: &[P]) -> Option<i64> {
    let mut positive = points.iter().filter(|p| p.voltage() > 0.0);
    let first = positive.next()?;
    let resting = if first.current() < REST_CURRENT_MAX_A {
        first
    } else {
        positive
            .find(|p| p.current() < REST_CURRENT_MAX_A)
            .unwrap_or(first)
    };
    Some((resting.voltage() / NOMINAL_V_PER_CELL).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::types::ParsedTelemetryPoint;
    use chrono::NaiveDate;

    fn point(current: f64, voltage: f64, charge: f64, rpm: i64) -> ParsedTelemetryPoint {
        ParsedTelemetryPoint {
            timestamp: NaiveDate::from_ymd_opt(2026, 1, 1)
                .expect("date")
                .and_hms_opt(0, 0, 0)
                .expect("time"),
            current,
            voltage,
            charge_used: charge,
            headspeed: rpm,
            pwm: 0,
            temp: 0.0,
        }
    }

    /// Spinning counts samples above either threshold; dead samples do not count.
    #[test]
    fn spin_counts_rpm_or_current_samples() {
        let points = vec![
            point(0.0, 0.0, 0.0, 0),      // dead
            point(1.0, 4.0, 0.0, 50),     // neither: current 1 <= 2, rpm 50 <= 100
            point(0.0, 4.0, 0.0, 101),    // rpm above threshold
            point(2.1, 4.0, 0.0, 0),      // current above threshold
            point(10.0, 4.0, 100.0, 5000), // both
        ];
        assert_eq!(count_spin_seconds(&points), 3);
        assert_eq!(count_spin_seconds::<ParsedTelemetryPoint>(&[]), 0);
    }

    /// `summarize_telemetry` aggregates; nulls only where data cannot support them.
    #[test]
    fn summarize_aggregates() {
        let points = vec![
            point(5.0, 4.2, 100.0, 1000),
            point(20.0, 3.9, 350.0, 5000),
            point(0.0, 0.0, 350.0, 0), // dead row after disconnect: counter stays
            point(1.0, 4.1, 10.0, 2000), // reconnected pack: counter reset
        ];
        let summary = summarize_telemetry(&points);
        assert_eq!(summary.min_voltage, Some(3.9));
        assert_eq!(summary.max_current, Some(20.0));
        // max(current * voltage) = 20 * 3.9 = 78.0, rounded to 2 decimals.
        assert_eq!(summary.max_power, Some(78.0));
        assert_eq!(summary.max_rpm, Some(5000));
        // The peak, not the last row (which a reconnected pack would read ~0).
        assert_eq!(summary.charge_used, Some(350.0));

        let empty = summarize_telemetry::<ParsedTelemetryPoint>(&[]);
        assert_eq!(empty, TelemetrySummary::default());
    }

    /// No positive voltage sample → min_voltage/max_power stay null.
    #[test]
    fn summarize_without_voltage() {
        let points = vec![point(5.0, 0.0, 100.0, 1000)];
        let summary = summarize_telemetry(&points);
        assert_eq!(summary.min_voltage, None);
        assert_eq!(summary.max_power, None);
        assert_eq!(summary.max_current, Some(5.0));
    }

    /// Continuation: same counter within tolerance across a short gap → continuation.
    #[test]
    fn continuation_with_counter() {
        let prev = ContinuationPrev { end_ms: 100_000, charge_used: Some(500.0) };
        // 60 s gap, next opens 20 mAh below the end: within the 30 mAh tolerance.
        assert!(is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 160_000, charge_used: 480.0 },
        ));
        // Next opens 100 mAh below: a fresh pack, not a continuation.
        assert!(!is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 160_000, charge_used: 400.0 },
        ));
    }

    /// Continuation without a usable counter: only a tight gap merges.
    #[test]
    fn continuation_without_counter() {
        let prev = ContinuationPrev { end_ms: 100_000, charge_used: None };
        assert!(is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 140_000, charge_used: 0.0 },
        ));
        // 60 s gap: beyond MERGE_NO_COUNTER_MAX_GAP_SECONDS.
        assert!(!is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 160_000, charge_used: 0.0 },
        ));
    }

    /// Gaps: zero/negative or beyond MERGE_MAX_GAP_SECONDS never merge.
    #[test]
    fn continuation_gap_bounds() {
        let prev = ContinuationPrev { end_ms: 100_000, charge_used: Some(500.0) };
        assert!(!is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 100_000, charge_used: 500.0 },
        ));
        assert!(!is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 90_000, charge_used: 500.0 },
        ));
        // Exactly 300 s is still one flight (> 300 s is not).
        assert!(is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 400_000, charge_used: 500.0 },
        ));
        assert!(!is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 400_001, charge_used: 500.0 },
        ));
    }

    /// A zero prev counter (unknown usage) falls back to the tight no-counter gap.
    #[test]
    fn continuation_zero_counter_uses_tight_gap() {
        let prev = ContinuationPrev { end_ms: 0, charge_used: Some(0.0) };
        assert!(is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 40_000, charge_used: 0.0 },
        ));
        assert!(!is_continuation_flight(
            prev,
            ContinuationNext { start_ms: 50_000, charge_used: 0.0 },
        ));
    }

    /// Sanity: the ms epoch math matches chrono's (timestamps are UTC naive).
    #[test]
    fn epoch_ms_matches_chrono() {
        let ts = chrono::DateTime::from_timestamp_millis(1_757_251_200_000)
            .expect("valid epoch")
            .naive_utc();
        assert_eq!(ts.and_utc().timestamp_millis(), 1_757_251_200_000);
    }

    #[test]
    fn detect_cells_uses_first_resting_positive_voltage() {
        let points = vec![
            point(0.0, 24.6, 0.0, 0),
            point(42.0, 22.1, 100.0, 2000),
        ];
        assert_eq!(detect_cells(&points), Some(6));

        // Skips earlier zero/unplugged voltage.
        let skipped = vec![point(0.0, 0.0, 0.0, 0), point(0.0, 24.6, 0.0, 0)];
        assert_eq!(detect_cells(&skipped), Some(6));

        // Falls back to first positive voltage when no sample is low-current.
        let loaded = vec![point(42.0, 22.1, 0.0, 2000), point(44.0, 21.8, 0.0, 2000)];
        assert_eq!(detect_cells(&loaded), Some(5));

        // Rounding matches backend.
        assert_eq!(detect_cells(&[point(0.0, 12.3, 0.0, 0)]), Some(3));
        assert_eq!(detect_cells(&[point(0.0, 14.3, 0.0, 0)]), Some(3));
        assert_eq!(detect_cells(&[point(0.0, 14.4, 0.0, 0)]), Some(4));

        // Empty or zero voltage → None.
        assert_eq!(detect_cells(&Vec::<ParsedTelemetryPoint>::new()), None);
        assert_eq!(detect_cells(&[point(0.0, 0.0, 0.0, 0)]), None);
    }
}
