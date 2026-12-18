import prisma from '../db'

export interface ImportProgress {
  phase: string
  message: string
  processed: number
  total: number
}

// Minimum gap between progress DB writes. Loops call report() once per item;
// this caps the write rate while still updating often enough for a poll (~0.5s)
// to catch movement.
const MIN_WRITE_INTERVAL_MS = 300

export interface ProgressReporter {
  /** Merge progress fields onto the Import row. Throttled, except on a phase change. */
  report(patch: Partial<ImportProgress>): Promise<void>
  /** Append a non-fatal warning to the row's warnings array (always flushed). */
  warn(message: string): Promise<void>
}

export function createProgressReporter(importId: number): ProgressReporter {
  const state: Partial<ImportProgress> = {}
  const warnings: string[] = []
  let lastWriteAt = 0
  let currentPhase: string | undefined

  async function flush(): Promise<void> {
    lastWriteAt = Date.now()
    await prisma.import.update({
      where: { id: importId },
      data: {
        phase: state.phase ?? null,
        message: state.message ?? null,
        processed: state.processed ?? null,
        total: state.total ?? null,
        warnings: warnings.length > 0 ? JSON.stringify(warnings) : null,
      },
    })
  }

  return {
    async report(patch) {
      Object.assign(state, patch)
      const phaseChanged = patch.phase !== undefined && patch.phase !== currentPhase
      if (phaseChanged) currentPhase = patch.phase
      if (phaseChanged || Date.now() - lastWriteAt >= MIN_WRITE_INTERVAL_MS) {
        await flush()
      }
    },
    async warn(message) {
      warnings.push(message)
      await flush()
    },
  }
}
