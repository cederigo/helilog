import type { Flight, PrismaClient } from '@prisma/client'
import type { FlightRepository } from './flight.repository'
import type { FlightWithModel } from './flight.types'
import { FlightNotFoundError, FlightMergeError } from './flight.errors'
import {
  countSpinSeconds,
  isContinuationFlight,
  summarizeTelemetry,
} from '../shared/telemetry-metrics'

const AGGREGATE_FIELDS = ['minVoltage', 'maxCurrent', 'maxPower', 'maxRPM', 'chargeUsed'] as const

// Recompute duration + aggregates for a set of telemetry points, keeping a field
// null when the parent flight(s) never had it (e.g. a log with no RPM channel).
function recomputeMetrics(
  points: Parameters<typeof summarizeTelemetry>[0],
  hadField: (field: (typeof AGGREGATE_FIELDS)[number]) => boolean,
): Pick<Flight, 'duration' | (typeof AGGREGATE_FIELDS)[number]> {
  const summary = summarizeTelemetry(points)
  return {
    duration: countSpinSeconds(points),
    minVoltage: hadField('minVoltage') ? summary.minVoltage : null,
    maxCurrent: hadField('maxCurrent') ? summary.maxCurrent : null,
    maxPower: hadField('maxPower') ? summary.maxPower : null,
    maxRPM: hadField('maxRPM') ? summary.maxRPM : null,
    chargeUsed: hadField('chargeUsed') ? summary.chargeUsed : null,
  }
}

interface MergeableFlight {
  id: number
  modelId: number
  date: Date
}

/** Earliest flight is the survivor; the rest are folded into it. */
export function pickMergeSurvivor<T extends MergeableFlight>(
  flights: T[],
): { survivor: T; losers: T[] } {
  if (flights.length < 2) throw new FlightMergeError('Select at least two flights to merge')
  if (new Set(flights.map((f) => f.modelId)).size > 1) {
    throw new FlightMergeError('Flights must belong to the same model to merge')
  }
  const ordered = [...flights].sort((a, b) => a.date.getTime() - b.date.getTime())
  return { survivor: ordered[0], losers: ordered.slice(1) }
}

function firstNonNull<T>(values: (T | null | undefined)[]): T | null {
  for (const v of values) if (v !== null && v !== undefined) return v
  return null
}

export class FlightEditService {
  constructor(
    private readonly prisma: PrismaClient,
    private readonly flights: FlightRepository,
  ) {}

  /**
   * Whether the immediately-preceding same-model flight looks like the first half
   * of this one (same battery, brief motor-off pause). Drives the "Merge with
   * previous" affordance on the frontend — it is only offered when this is set.
   */
  async mergeSuggestion(id: number): Promise<{ previousFlightId: number | null }> {
    const flight = await this.prisma.flight.findUnique({ where: { id } })
    if (!flight) throw new FlightNotFoundError(id)

    const prev = await this.prisma.flight.findFirst({
      where: { modelId: flight.modelId, date: { lt: flight.date } },
      orderBy: { date: 'desc' },
    })
    if (!prev) return { previousFlightId: null }

    const [prevLast] = await this.prisma.flightTelemetryPoint.findMany({
      where: { flightId: prev.id },
      orderBy: { timestamp: 'desc' },
      take: 1,
    })
    const [nextFirst] = await this.prisma.flightTelemetryPoint.findMany({
      where: { flightId: flight.id },
      orderBy: { timestamp: 'asc' },
      take: 1,
    })
    if (!prevLast || !nextFirst) return { previousFlightId: null }

    // Use the previous flight's stored aggregate rather than its raw last sample:
    // a log can end with dead rows or a reconnected pack's reset counter.
    const isContinuation = isContinuationFlight(
      { endMs: prevLast.timestamp.getTime(), chargeUsed: prev.chargeUsed },
      { startMs: nextFirst.timestamp.getTime(), chargeUsed: nextFirst.chargeUsed },
    )
    return { previousFlightId: isContinuation ? prev.id : null }
  }

  /** Fold two or more flights of the same model into the earliest one. */
  async merge(ids: number[]): Promise<FlightWithModel> {
    const uniqueIds = [...new Set(ids)]
    const rows = await this.prisma.flight.findMany({ where: { id: { in: uniqueIds } } })
    const missing = uniqueIds.find((id) => !rows.some((r) => r.id === id))
    if (missing !== undefined) throw new FlightNotFoundError(missing)

    const { survivor, losers } = pickMergeSurvivor(rows)
    const loserIds = losers.map((l) => l.id)
    const batteryId = firstNonNull([survivor, ...losers].map((f) => f.batteryId))
    const hadField = (field: (typeof AGGREGATE_FIELDS)[number]) =>
      rows.some((r) => r[field] !== null)

    await this.prisma.$transaction(async (tx) => {
      await tx.flightTelemetryPoint.updateMany({
        where: { flightId: { in: loserIds } },
        data: { flightId: survivor.id },
      })
      await tx.flight.deleteMany({ where: { id: { in: loserIds } } })

      const points = await tx.flightTelemetryPoint.findMany({
        where: { flightId: survivor.id },
        orderBy: { timestamp: 'asc' },
      })
      await tx.flight.update({
        where: { id: survivor.id },
        data: { batteryId, ...recomputeMetrics(points, hadField) },
      })
    })

    return this.getById(survivor.id)
  }

  private async getById(id: number): Promise<FlightWithModel> {
    const flight = await this.flights.findById(id)
    if (!flight) throw new FlightNotFoundError(id)
    return flight
  }
}
