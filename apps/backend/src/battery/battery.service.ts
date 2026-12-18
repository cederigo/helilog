import { BatteryRepository } from './battery.repository'
import { Battery, BatteryWithUsage } from './battery.types'
import { BatteryNotFoundError } from './battery.errors'

export class BatteryService {
  constructor(private readonly batteries: BatteryRepository) {}

  async getById(id: number): Promise<Battery> {
    const battery = await this.batteries.findById(id)
    if (!battery) throw new BatteryNotFoundError(id)
    return battery
  }

  async list(): Promise<BatteryWithUsage[]> {
    return this.batteries.findAllWithUsage()
  }
}
