import assert from 'node:assert/strict'
import { beforeEach, describe, it } from 'node:test'
import { BatteryService } from './battery.service'
import { BatteryRepository } from './battery.repository'
import { Battery, BatteryWithUsage } from './battery.types'
import { BatteryNotFoundError } from './battery.errors'

function makeBattery(id: number, name: string): Battery {
  return {
    id,
    name,
    capacity: 1300,
    cells: 6,
    importId: null,
    createdAt: new Date(),
    updatedAt: new Date(),
  }
}

class FakeBatteryRepository implements BatteryRepository {
  batteries = new Map<number, Battery>()
  usageList: BatteryWithUsage[] = []

  async findById(id: number) {
    return this.batteries.get(id) ?? null
  }

  async findAllWithUsage() {
    return this.usageList
  }
}

describe('BatteryService.getById', () => {
  let repo: FakeBatteryRepository
  let service: BatteryService

  beforeEach(() => {
    repo = new FakeBatteryRepository()
    repo.batteries.set(1, makeBattery(1, 'Pack A'))
    service = new BatteryService(repo)
  })

  it('returns the battery when found', async () => {
    const result = await service.getById(1)
    assert.equal(result.name, 'Pack A')
  })

  it('throws when the battery does not exist', async () => {
    await assert.rejects(() => service.getById(99), BatteryNotFoundError)
  })
})

describe('BatteryService.list', () => {
  let repo: FakeBatteryRepository
  let service: BatteryService

  beforeEach(() => {
    repo = new FakeBatteryRepository()
    service = new BatteryService(repo)
  })

  it('returns batteries with their usage data', async () => {
    repo.usageList = [
      {
        ...makeBattery(1, 'Pack A'),
        usage: {
          flightCount: 3,
          totalDuration: 900,
          totalChargeUsed: 2500,
          firstFlightDate: new Date('2026-01-01T00:00:00Z'),
          lastFlightDate: new Date('2026-06-01T00:00:00Z'),
        },
      },
      { ...makeBattery(2, 'Pack B'), usage: null },
    ]

    const result = await service.list()

    assert.equal(result.length, 2)
    assert.equal(result[0].name, 'Pack A')
    assert.equal(result[0].usage?.flightCount, 3)
    assert.equal(result[1].usage, null)
  })

  it('returns an empty list when there are no batteries', async () => {
    const result = await service.list()

    assert.deepEqual(result, [])
  })
})
