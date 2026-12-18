import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  countSpinSeconds,
  detectCells,
  isContinuationFlight,
  summarizeTelemetry,
} from './telemetry-metrics'

function point(overrides: Partial<Parameters<typeof countSpinSeconds>[0][number]>) {
  return { current: 0, voltage: 0, chargeUsed: 0, headspeed: 0, ...overrides }
}

describe('countSpinSeconds', () => {
  it('counts samples where the rotor turns or the ESC pulls current', () => {
    const points = [
      point({ headspeed: 0, current: 0.5 }), // idle
      point({ headspeed: 1500, current: 40 }), // spinning
      point({ headspeed: 80, current: 5 }), // spinning via current
      point({ headspeed: 300, current: 1 }), // spinning via rpm
      point({ headspeed: 50, current: 1 }), // idle
    ]
    assert.equal(countSpinSeconds(points), 3)
  })

  it('is zero for an empty array', () => {
    assert.equal(countSpinSeconds([]), 0)
  })
})

describe('summarizeTelemetry', () => {
  it('computes the aggregate metrics the way the EdgeTX parser does', () => {
    const points = [
      point({ current: 0.3, voltage: 50.1, chargeUsed: 0, headspeed: 0 }),
      point({ current: 44, voltage: 48.8, chargeUsed: 120, headspeed: 1550 }),
      point({ current: 47, voltage: 48.6, chargeUsed: 260, headspeed: 1500 }),
      point({ current: 2, voltage: 49.8, chargeUsed: 263, headspeed: 0 }),
    ]
    const s = summarizeTelemetry(points)
    assert.equal(s.minVoltage, 48.6)
    assert.equal(s.maxCurrent, 47)
    assert.equal(s.maxPower, Math.round(47 * 48.6 * 100) / 100)
    assert.equal(s.maxRPM, 1550)
    assert.equal(s.chargeUsed, 263) // peak cumulative reading
  })

  it('ignores post-disconnect zero rows when reading the charge counter', () => {
    // The pack was unplugged after landing; the radio kept logging dead rows.
    const points = [
      point({ current: 0.3, voltage: 12.4, chargeUsed: 0 }),
      point({ current: 30, voltage: 11.9, chargeUsed: 400, headspeed: 1800 }),
      point({ current: 25, voltage: 11.2, chargeUsed: 590, headspeed: 1700 }),
      point({ current: 0, voltage: 0, chargeUsed: 0 }),
      point({ current: 0, voltage: 0, chargeUsed: 0 }),
    ]
    const s = summarizeTelemetry(points)
    assert.equal(s.chargeUsed, 590)
  })

  it('ignores a reset counter from a freshly reconnected pack', () => {
    // The log ends with a fresh pack plugged in after landing: live voltage but
    // the ESC counter restarted at 0. The flight's charge is the peak before it.
    const points = [
      point({ current: 30, voltage: 11.9, chargeUsed: 400, headspeed: 1800 }),
      point({ current: 25, voltage: 11.2, chargeUsed: 544, headspeed: 1700 }),
      point({ current: 0.13, voltage: 12.39, chargeUsed: 0, headspeed: 0 }),
      point({ current: 0.13, voltage: 12.39, chargeUsed: 0, headspeed: 0 }),
    ]
    const s = summarizeTelemetry(points)
    assert.equal(s.chargeUsed, 544)
  })

  it('reports zero chargeUsed when the capacity counter never reported', () => {
    const points = [point({ current: 0, voltage: 0, chargeUsed: 0 })]
    assert.equal(summarizeTelemetry(points).chargeUsed, 0)
  })

  it('returns null voltage-derived metrics when no sample has a positive voltage', () => {
    const points = [
      point({ current: 10, headspeed: 1200 }),
      point({ current: 20, headspeed: 1400 }),
    ]
    const s = summarizeTelemetry(points)
    assert.equal(s.minVoltage, null)
    assert.equal(s.maxPower, null)
    assert.equal(s.maxCurrent, 20)
    assert.equal(s.maxRPM, 1400)
    assert.equal(s.chargeUsed, 0)
  })

  it('returns all-null for an empty array', () => {
    assert.deepEqual(summarizeTelemetry([]), {
      minVoltage: null,
      maxCurrent: null,
      maxPower: null,
      maxRPM: null,
      chargeUsed: null,
    })
  })
})

describe('isContinuationFlight', () => {
  const base = Date.parse('2026-09-05T11:00:00Z')
  const at = (sec: number) => base + sec * 1000

  it('accepts a short gap with a carried-over charge counter', () => {
    assert.equal(
      isContinuationFlight(
        { endMs: at(0), chargeUsed: 3064 },
        { startMs: at(90), chargeUsed: 3065 },
      ),
      true,
    )
  })

  it('rejects when the charge counter reset (pack unplugged)', () => {
    assert.equal(
      isContinuationFlight({ endMs: at(0), chargeUsed: 3064 }, { startMs: at(90), chargeUsed: 5 }),
      false,
    )
  })

  it('rejects a gap longer than five minutes', () => {
    assert.equal(
      isContinuationFlight(
        { endMs: at(0), chargeUsed: 3064 },
        { startMs: at(600), chargeUsed: 3065 },
      ),
      false,
    )
  })

  it('rejects a non-positive gap', () => {
    assert.equal(
      isContinuationFlight(
        { endMs: at(100), chargeUsed: 3064 },
        { startMs: at(50), chargeUsed: 3065 },
      ),
      false,
    )
  })

  it('falls back to a tight gap when there is no charge counter', () => {
    assert.equal(
      isContinuationFlight({ endMs: at(0), chargeUsed: null }, { startMs: at(30), chargeUsed: 0 }),
      true,
    )
    assert.equal(
      isContinuationFlight({ endMs: at(0), chargeUsed: null }, { startMs: at(90), chargeUsed: 0 }),
      false,
    )
  })
})

describe('detectCells', () => {
  it('uses the first low-current (resting) sample, not the loaded ones', () => {
    const points = [
      point({ current: 0, voltage: 24.6 }), // resting: 6S near full charge
      point({ current: 42, voltage: 22.1 }), // under load — sags, must not be used
    ]
    assert.equal(detectCells(points), 6)
  })

  it('skips an earlier low-voltage (zero/unplugged) sample', () => {
    const points = [point({ current: 0, voltage: 0 }), point({ current: 0, voltage: 24.6 })]
    assert.equal(detectCells(points), 6)
  })

  it('falls back to the first positive voltage when no sample is low-current', () => {
    const points = [point({ current: 42, voltage: 22.1 }), point({ current: 44, voltage: 21.8 })]
    // 22.1 / 4.1 = 5.39 -> 5
    assert.equal(detectCells(points), 5)
  })

  it('rounds to the nearest cell count', () => {
    assert.equal(detectCells([point({ current: 0, voltage: 24.6 })]), 6) // 6 * 4.1
    assert.equal(detectCells([point({ current: 0, voltage: 12.3 })]), 3) // 3 * 4.1
    assert.equal(detectCells([point({ current: 0, voltage: 14.3 })]), 3) // 3.49 V/cell
    assert.equal(detectCells([point({ current: 0, voltage: 14.4 })]), 4) // 3.51 V/cell
  })

  it('returns null when there are no usable voltage samples', () => {
    assert.equal(detectCells([]), null)
    assert.equal(detectCells([point({ current: 0, voltage: 0 })]), null)
  })
})
