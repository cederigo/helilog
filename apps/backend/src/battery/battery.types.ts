import type { Battery } from '@prisma/client'

export type { Battery }

// Flight-derived usage stats for a battery, attached to list views.
export interface BatteryUsage {
  flightCount: number
  totalDuration: number // seconds
  totalChargeUsed: number | null // mAh
  firstFlightDate: Date
  lastFlightDate: Date
}

export type BatteryWithUsage = Battery & { usage: BatteryUsage | null }
