import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { pickMergeSurvivor } from './flight-edit.service'
import { FlightMergeError } from './flight.errors'

const d = (iso: string) => new Date(iso)

describe('pickMergeSurvivor', () => {
  it('picks the earliest flight as the survivor', () => {
    const a = { id: 1, modelId: 7, date: d('2026-09-05T11:05:00Z') }
    const b = { id: 2, modelId: 7, date: d('2026-09-05T10:59:00Z') }
    const c = { id: 3, modelId: 7, date: d('2026-09-05T11:20:00Z') }
    const { survivor, losers } = pickMergeSurvivor([a, b, c])
    assert.equal(survivor.id, 2)
    assert.deepEqual(
      losers.map((l) => l.id),
      [1, 3],
    )
  })

  it('rejects fewer than two flights', () => {
    assert.throws(
      () => pickMergeSurvivor([{ id: 1, modelId: 7, date: d('2026-09-05T10:00:00Z') }]),
      FlightMergeError,
    )
  })

  it('rejects flights from different models', () => {
    assert.throws(
      () =>
        pickMergeSurvivor([
          { id: 1, modelId: 7, date: d('2026-09-05T10:00:00Z') },
          { id: 2, modelId: 8, date: d('2026-09-05T10:10:00Z') },
        ]),
      FlightMergeError,
    )
  })
})
