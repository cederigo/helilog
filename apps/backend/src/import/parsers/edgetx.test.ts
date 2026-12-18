import assert from 'node:assert/strict'
import * as path from 'node:path'
import { describe, it } from 'node:test'
import * as url from 'node:url'
import { mergeContinuationLogs, parseEdgetxDir, parseEdgetxFile, parseModelName } from './edgetx'
import type { ParsedFlight, ParsedTelemetryPoint } from '../import.types'

const __dirname = path.dirname(url.fileURLToPath(import.meta.url))
const testdataPath = path.join(__dirname, 'testdata', 'edgetx')

// Format a Date as local "YYYY-MM-DDTHH:MM:SS" for timezone-safe comparisons
function localISOString(d: Date): string {
  const p = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

// testdata/edgetx/ holds five real logs:
//   GOOSKY S2-2026-08-18-113158.csv   — a normal flight (Hspd + Capa + Tesc)
//   Oxy5-2026-08-15-142457.csv        — a normal flight, high current
//   Logo700-2026-08-29-152349.csv     — flew with the ESC telemetry link down:
//                                       no Hspd/Curr/Vbat, but a 6+ min session →
//                                       imported via the span fallback, no telemetry
//   GOOSKY S2-2026-08-14-173130.csv   — a 43 s idle session → skipped (under the span floor)
//   GOOSKY F405-2026-08-14-172308.csv — a one-row link test → skipped
// plus two synthetic "Merge Heli" logs 90 s apart with a continuous ESC capacity
// counter — a motor restart on the same battery, merged into one flight.
const EXPECTED_FLIGHTS = [
  {
    modelName: 'Merge Heli',
    date: '2026-09-05T10:59:41',
    duration: 19, // 12 s spinning in the first log + 7 s in the second
    minVoltage: 48.6,
    maxCurrent: 47,
    maxPower: 2284.2,
    maxRPM: 1550,
    chargeUsed: 412, // last cumulative reading from the second log
    telemetryLength: 23, // 14 + 9 samples concatenated
  },
  {
    modelName: 'GOOSKY S2',
    date: '2026-08-18T11:31:58',
    duration: 205,
    minVoltage: 10.2,
    maxCurrent: 26.4,
    maxPower: 269.28,
    maxRPM: 5812,
    chargeUsed: 546,
    telemetryLength: 206,
  },
  {
    modelName: 'Logo700',
    date: '2026-08-29T15:23:49',
    duration: 370,
    minVoltage: undefined,
    maxCurrent: undefined,
    maxPower: undefined,
    maxRPM: undefined,
    chargeUsed: undefined,
    telemetryLength: 0,
  },
  {
    modelName: 'Oxy5',
    date: '2026-08-15T14:24:57',
    duration: 335,
    minVoltage: 24.4,
    maxCurrent: 88.4,
    maxPower: 2245.36,
    maxRPM: 2225,
    chargeUsed: 3617,
    telemetryLength: 346,
  },
]

describe('parseModelName', () => {
  it('extracts the model name from an EdgeTX filename', () => {
    assert.equal(parseModelName('GOOSKY S2-2026-08-18-113158.csv'), 'GOOSKY S2')
    assert.equal(parseModelName('Logo700-2026-07-21-174534.csv'), 'Logo700')
  })

  it('returns null for a filename that does not match the pattern', () => {
    assert.equal(parseModelName('random.csv'), null)
    assert.equal(parseModelName('summary.txt'), null)
  })
})

describe('parseEdgetxDir', () => {
  const result = parseEdgetxDir(testdataPath)

  it('parses real flights (incl. the ESC-telemetry-down fallback) and skips short sessions', () => {
    const actual = result.flights
      .map((f) => ({
        modelName: f.modelName,
        date: localISOString(f.date),
        duration: f.duration,
        minVoltage: f.minVoltage,
        maxCurrent: f.maxCurrent,
        maxPower: f.maxPower,
        maxRPM: f.maxRPM,
        chargeUsed: f.chargeUsed,
        telemetryLength: f.telemetry.length,
      }))
      .sort((a, b) => a.date.localeCompare(b.date))
    assert.deepEqual(
      actual,
      [...EXPECTED_FLIGHTS].sort((a, b) => a.date.localeCompare(b.date)),
    )
  })

  it('returns one deduped model entry per flown model, no batteries', () => {
    assert.deepEqual(result.models.map((m) => m.name).sort(), [
      'GOOSKY S2',
      'Logo700',
      'Merge Heli',
      'Oxy5',
    ])
    assert.deepEqual(result.batteries, [])
  })

  it('produces per-second telemetry points with the mapped fields', () => {
    const flight = result.flights.find((f) => f.modelName === 'GOOSKY S2')!
    const first = flight.telemetry[0]
    assert.equal(first.pwm, 0) // EdgeTX has no PWM channel
    assert.ok(first.voltage > 0)
    assert.equal(flight.chargeUsed, flight.telemetry[flight.telemetry.length - 1].chargeUsed)
  })

  it('merges the two continuation logs into a single flight', () => {
    const mergeHeli = result.flights.filter((f) => f.modelName === 'Merge Heli')
    assert.equal(mergeHeli.length, 1)
  })
})

describe('parseEdgetxFile — post-flight log tails', () => {
  const header = 'Date,Time,Hspd(rpm),Vbat(V),Curr(A),Capa(mAh)'
  const row = (time: string, hspd: number, vbat: number, curr: number, capa: number) =>
    `2026-08-15,${time},${hspd},${vbat},${curr},${capa}`
  // Five spinning samples so the file parses as an ESC-telemetry flight.
  const flightRows = [
    row('10:00:00.000', 0, 12.4, 0.3, 0),
    row('10:00:01.000', 1800, 11.9, 30, 400),
    row('10:00:02.000', 1750, 11.6, 28, 480),
    row('10:00:03.000', 1700, 11.4, 26, 540),
    row('10:00:04.000', 1720, 11.3, 25, 570),
    row('10:00:05.000', 1700, 11.2, 25, 590),
  ]

  it('takes the peak charge counter when dead rows trail the flight', () => {
    // The pack was unplugged after landing; the radio kept logging dead rows.
    const content = [
      header,
      ...flightRows,
      row('10:00:06.000', 0, 0, 0, 0),
      row('10:00:07.000', 0, 0, 0, 0),
    ].join('\n')
    const flight = parseEdgetxFile('GOOSKY S2-2026-08-15-100000.csv', content)
    assert.equal(flight?.chargeUsed, 590)
  })

  it('takes the peak charge counter when a reconnected pack resets it', () => {
    // The log ends with a fresh pack plugged in: live voltage, counter back at 0.
    const content = [
      header,
      ...flightRows,
      row('10:00:30.000', 0, 12.39, 0.13, 0),
      row('10:00:31.000', 0, 12.39, 0.13, 0),
    ].join('\n')
    const flight = parseEdgetxFile('GOOSKY S2-2026-08-15-100000.csv', content)
    assert.equal(flight?.chargeUsed, 590)
  })
})

describe('mergeContinuationLogs', () => {
  function point(offsetSec: number, charge: number): ParsedTelemetryPoint {
    return {
      timestamp: new Date(Date.parse('2026-09-05T11:00:00Z') + offsetSec * 1000),
      current: 40,
      voltage: 48,
      chargeUsed: charge,
      headspeed: 1500,
      pwm: 0,
      temp: 40,
    }
  }

  function flight(modelName: string, points: ParsedTelemetryPoint[]): ParsedFlight {
    return {
      date: points[0].timestamp,
      duration: points.length,
      modelName,
      telemetry: points,
      chargeUsed: points[points.length - 1].chargeUsed,
    }
  }

  it('merges consecutive logs when the ESC capacity counter carries over', () => {
    const a = flight('Heli', [point(0, 100), point(1, 150), point(2, 200)])
    const b = flight('Heli', [point(90, 205), point(91, 260), point(92, 300)])
    const { flights, mergedCount } = mergeContinuationLogs([a, b])
    assert.equal(mergedCount, 1)
    assert.equal(flights.length, 1)
    assert.equal(flights[0].telemetry.length, 6)
    assert.equal(flights[0].chargeUsed, 300)
  })

  it('does not merge when the capacity counter reset (pack was unplugged)', () => {
    const a = flight('Heli', [point(0, 100), point(1, 150), point(2, 200)])
    const b = flight('Heli', [point(90, 0), point(91, 40), point(92, 90)])
    const { mergedCount } = mergeContinuationLogs([a, b])
    assert.equal(mergedCount, 0)
  })

  it('does not merge across a long gap', () => {
    const a = flight('Heli', [point(0, 100), point(1, 150), point(2, 200)])
    const b = flight('Heli', [point(600, 205), point(601, 260)])
    const { mergedCount } = mergeContinuationLogs([a, b])
    assert.equal(mergedCount, 0)
  })

  it('does not merge different models', () => {
    const a = flight('Heli A', [point(0, 100), point(1, 150), point(2, 200)])
    const b = flight('Heli B', [point(90, 205), point(91, 260)])
    const { mergedCount } = mergeContinuationLogs([a, b])
    assert.equal(mergedCount, 0)
  })
})
