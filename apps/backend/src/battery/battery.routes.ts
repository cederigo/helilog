import { Hono } from 'hono'
import { batteryService } from '../container'
import { BatteryNotFoundError } from './battery.errors'

const batteries = new Hono()
  .get('/', async (c) => {
    const list = await batteryService.list()
    return c.json(list)
  })
  .get('/:id', async (c) => {
    try {
      const id = parseInt(c.req.param('id'))
      const battery = await batteryService.getById(id)
      return c.json(battery)
    } catch (e) {
      if (e instanceof BatteryNotFoundError) return c.json({ error: e.message }, 404)
      throw e
    }
  })

export default batteries
