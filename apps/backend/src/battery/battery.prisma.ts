import { PrismaClient } from '@prisma/client'
import { BatteryRepository } from './battery.repository'
import { Battery, BatteryUsage, BatteryWithUsage } from './battery.types'

export class PrismaBatteryRepository implements BatteryRepository {
  constructor(private readonly prisma: PrismaClient) {}

  async findById(id: number): Promise<Battery | null> {
    return this.prisma.battery.findUnique({ where: { id } })
  }

  async findAllWithUsage(): Promise<BatteryWithUsage[]> {
    const [batteries, usageRows] = await Promise.all([
      this.prisma.battery.findMany({ orderBy: { name: 'asc' } }),
      this.prisma.flight.groupBy({
        by: ['batteryId'],
        where: { batteryId: { not: null } },
        _count: { _all: true },
        _sum: { duration: true, chargeUsed: true },
        _min: { date: true },
        _max: { date: true },
      }),
    ])

    // The where-filter guarantees a non-null batteryId and dates, but Prisma
    // types the group aggregates as nullable — guard instead of asserting.
    const usageByBatteryId = new Map<number, BatteryUsage>()
    for (const row of usageRows) {
      const firstFlightDate = row._min.date
      const lastFlightDate = row._max.date ?? firstFlightDate
      if (row.batteryId == null || firstFlightDate == null || lastFlightDate == null) continue
      usageByBatteryId.set(row.batteryId, {
        flightCount: row._count._all,
        totalDuration: row._sum.duration ?? 0,
        totalChargeUsed: row._sum.chargeUsed,
        firstFlightDate,
        lastFlightDate,
      })
    }

    // Most-used packs first; name breaks ties so the order is stable.
    return batteries
      .map((battery) => ({ ...battery, usage: usageByBatteryId.get(battery.id) ?? null }))
      .sort(
        (a, b) =>
          (b.usage?.flightCount ?? 0) - (a.usage?.flightCount ?? 0) ||
          a.name.localeCompare(b.name),
      )
  }
}
