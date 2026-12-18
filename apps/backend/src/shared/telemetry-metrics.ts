// Pure telemetry aggregation and continuation detection shared by the EdgeTX
// parser and the flight merge service. No I/O, no Prisma — operates on plain
// sample arrays so it stays unit-testable and works for both ParsedTelemetryPoint
// (import) and Prisma FlightTelemetryPoint (edit) shapes.

export interface TelemetryMetricsPoint {
  current: number // A
  voltage: number // V
  chargeUsed: number // mAh consumed, cumulative
  headspeed: number // RPM
}

// A per-second sample counts as "spinning" when headspeed exceeds this (rpm) ...
export const SPIN_RPM_MIN = 100
// ... or when ESC current draw exceeds this (A).
export const SPIN_CURRENT_MIN = 2

/**
 * Flight duration for an ESC-telemetry flight: the number of ~1 Hz samples in
 * which the rotor was turning or the ESC was pulling current.
 */
export function countSpinSeconds(points: TelemetryMetricsPoint[]): number {
  return points.filter((p) => p.headspeed > SPIN_RPM_MIN || p.current > SPIN_CURRENT_MIN).length
}

export interface TelemetrySummary {
  minVoltage: number | null
  maxCurrent: number | null
  maxPower: number | null
  maxRPM: number | null
  chargeUsed: number | null
}

/**
 * The cumulative mAh counter's peak reading. The counter only climbs while the
 * pack stays connected and resets to ~0 when it is unplugged — and the radio
 * keeps logging past the disconnect: dead rows (Vbat/Curr/Capa all 0) for a
 * while, or even a freshly reconnected pack with a reset counter. The raw last
 * row of a log can therefore be 0; the peak is what the flight actually pulled.
 */
function peakChargeUsed(points: TelemetryMetricsPoint[]): number | null {
  let peak: number | null = null
  for (const p of points) {
    if (peak === null || p.chargeUsed > peak) peak = p.chargeUsed
  }
  return peak
}

/**
 * Aggregate metrics over a flight's telemetry. `null` only where the data cannot
 * support the metric (e.g. no positive voltage sample). Callers that know a
 * source column was absent should discard the corresponding field themselves.
 */
export function summarizeTelemetry(points: TelemetryMetricsPoint[]): TelemetrySummary {
  if (points.length === 0) {
    return { minVoltage: null, maxCurrent: null, maxPower: null, maxRPM: null, chargeUsed: null }
  }

  const positiveVoltages = points.map((p) => p.voltage).filter((v) => v > 0)
  const hasVoltage = positiveVoltages.length > 0

  return {
    minVoltage: hasVoltage ? Math.min(...positiveVoltages) : null,
    maxCurrent: Math.max(...points.map((p) => p.current)),
    maxPower: hasVoltage
      ? Math.round(Math.max(...points.map((p) => p.current * p.voltage)) * 100) / 100
      : null,
    maxRPM: Math.max(...points.map((p) => p.headspeed)),
    chargeUsed: peakChargeUsed(points),
  }
}

// Continuation detection — is `next` the same battery flown again after a brief
// motor-off pause (land, kill motor, spin back up), rather than a fresh flight?
// EdgeTX closes the log at throttle-hold/disarm and opens a new one on the next
// spin-up, so one such outing lands as two logs / two flights.

// Largest pause we still treat as one flight (seconds).
export const MERGE_MAX_GAP_SECONDS = 300
// With no usable charge counter, fall back to this much tighter pause.
export const MERGE_NO_COUNTER_MAX_GAP_SECONDS = 45
// The next log's opening charge reading may dip a hair below the previous log's
// last reading (sensor noise); still treat the counter as continuous.
export const CHARGE_CONTINUITY_TOLERANCE_MAH = 30

export interface ContinuationPrev {
  /** Epoch ms of the previous flight's last telemetry sample. */
  endMs: number
  /** Previous flight's last cumulative charge reading (mAh), or null if unknown. */
  chargeUsed: number | null
}

export interface ContinuationNext {
  /** Epoch ms of the next flight's first telemetry sample. */
  startMs: number
  /** Next flight's first cumulative charge reading (mAh). */
  chargeUsed: number
}

/**
 * Whether two consecutive same-model flights look like one battery session. The
 * caller is responsible for checking they share a model and both have telemetry.
 */
export function isContinuationFlight(prev: ContinuationPrev, next: ContinuationNext): boolean {
  const gapSeconds = (next.startMs - prev.endMs) / 1000
  if (gapSeconds <= 0 || gapSeconds > MERGE_MAX_GAP_SECONDS) return false

  if (prev.chargeUsed !== null && prev.chargeUsed > 0) {
    // The ESC's cumulative mAh counter resets to ~0 only when the pack is
    // unplugged. If the next log opens near where this one ended, it is the same
    // pack still connected.
    return next.chargeUsed >= prev.chargeUsed - CHARGE_CONTINUITY_TOLERANCE_MAH
  }
  return gapSeconds <= MERGE_NO_COUNTER_MAX_GAP_SECONDS
}

// Cell-count inference from resting voltage, used to show the detected pack
// size on the flight detail page without a schema column. "Resting" is the
// first sample with current below REST_CURRENT_MAX_A (the pre-flight sample,
// before the load began); 4.1 V/cell was calibrated against known battery.cells
// across 447 real flights — a lower nominal voltage overcounts by one cell on
// roughly half of them, since the resting pack reads near full charge.

export const NOMINAL_V_PER_CELL = 4.1
export const REST_CURRENT_MAX_A = 5

/**
 * Series cell count inferred from the resting pack voltage, or null when the
 * log has no usable voltage sample.
 */
export function detectCells(points: { current: number; voltage: number }[]): number | null {
  const positiveVoltages = points.filter((p) => p.voltage > 0)
  if (positiveVoltages.length === 0) return null

  const resting = positiveVoltages.find((p) => p.current < REST_CURRENT_MAX_A)
  const voltage = (resting ?? positiveVoltages[0]).voltage
  return Math.round(voltage / NOMINAL_V_PER_CELL)
}
