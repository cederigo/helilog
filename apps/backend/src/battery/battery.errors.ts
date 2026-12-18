import { AppError } from '../shared/errors'

export class BatteryNotFoundError extends AppError {
  constructor(id: number) {
    super(`Battery with id ${id} not found`)
  }
}
