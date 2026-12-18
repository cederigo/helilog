import { Battery, BatteryWithUsage } from './battery.types'

export interface BatteryRepository {
  findById(id: number): Promise<Battery | null>
  findAllWithUsage(): Promise<BatteryWithUsage[]>
}
