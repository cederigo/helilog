import * as fs from 'node:fs'
import * as path from 'node:path'
import prisma from '../db'
import { parsers } from './parsers'
import { normalizeModelName } from '../model/model.name'
import type { ParsedImport } from './import.types'
import { createProgressReporter, type ProgressReporter } from './import.progress'

const BASE_DATA_DIR = process.env.IMPORT_DATA_DIR ?? 'data/imports'

export class ImportNotFoundError extends Error {
  constructor(id: number) {
    super(`Import ${id} not found`)
  }
}

export class UnknownFormatError extends Error {
  constructor(format: string) {
    super(`Unknown import format: ${format}. Available: ${Object.keys(parsers).join(', ')}`)
  }
}

function importDir(importId: number, format: string): string {
  return path.join(BASE_DATA_DIR, `${importId}_${format}`)
}

async function saveFiles(dir: string, files: File[]): Promise<void> {
  fs.mkdirSync(dir, { recursive: true })
  for (const file of files) {
    const buf = Buffer.from(await file.arrayBuffer())
    fs.writeFileSync(path.join(dir, file.name), buf)
  }
}

async function persistParsedImport(
  importId: number,
  parsed: ParsedImport,
  reporter: ProgressReporter,
): Promise<void> {
  // Models + batteries first: few rows, kept atomic in a short transaction.
  const { modelIdMap, batteryIdMap } = await prisma.$transaction(async (tx) => {
    // Create models. Match against every existing model by a normalized name so
    // that "Logo 700", "Logo-700" and "logo700" resolve to one model instead of
    // spawning duplicates. The first-seen spelling stays as the stored name.
    const existingModels = await tx.model.findMany()
    const modelByKey = new Map(existingModels.map((m) => [normalizeModelName(m.name), m]))
    const modelIdMap = new Map<string, number>()
    for (const m of parsed.models) {
      const key = normalizeModelName(m.name)
      let model = modelByKey.get(key)
      if (!model) {
        model = await tx.model.create({ data: { name: m.name, importId } })
        modelByKey.set(key, model)
      }
      modelIdMap.set(m.name, model.id)
    }

    // Create batteries, keeping a name → id map for flight linking below.
    const batteryIdMap = new Map<string, number>()
    for (const battery of parsed.batteries) {
      const row = await tx.battery.upsert({
        where: { name: battery.name },
        update: {},
        create: {
          name: battery.name,
          capacity: battery.capacity,
          cells: battery.cells ?? 0,
          importId,
        },
      })
      batteryIdMap.set(battery.name, row.id)
    }

    return { modelIdMap, batteryIdMap }
  })

  // Flights + telemetry: potentially thousands of rows. Done outside a
  // transaction so progress is reportable per flight and a long import never
  // holds the SQLite write lock open. A mid-way failure leaves partial flights
  // tagged with importId — cleared on reimport or when the failed import is
  // deleted; the findFirst check keeps a retry idempotent.
  const total = parsed.flights.length
  await reporter.report({
    phase: 'persist',
    processed: 0,
    total,
    message: `Saving ${total} flight${total === 1 ? '' : 's'}…`,
  })

  let skipped = 0
  for (let i = 0; i < parsed.flights.length; i++) {
    const flight = parsed.flights[i]
    await reporter.report({
      phase: 'persist',
      processed: i + 1,
      total,
      message: `Saving flight ${i + 1} of ${total}…`,
    })

    const modelId = modelIdMap.get(flight.modelName)
    if (!modelId) continue

    const batteryId = flight.batteryName ? (batteryIdMap.get(flight.batteryName) ?? null) : null

    // Idempotency: skip a flight that already exists for this model at the same
    // start time (e.g. re-uploading the same EdgeTX logs). Backfill the battery
    // link when a prior import created the flight without one.
    const existing = await prisma.flight.findFirst({ where: { modelId, date: flight.date } })
    if (existing) {
      if (batteryId && existing.batteryId == null) {
        await prisma.flight.update({ where: { id: existing.id }, data: { batteryId } })
      }
      skipped++
      continue
    }

    const created = await prisma.flight.create({
      data: {
        modelId,
        importId,
        batteryId,
        date: flight.date,
        duration: flight.duration,
        minVoltage: flight.minVoltage,
        maxCurrent: flight.maxCurrent,
        maxPower: flight.maxPower,
        maxRPM: flight.maxRPM,
        chargeUsed: flight.chargeUsed,
      },
    })

    if (flight.telemetry.length > 0) {
      await prisma.flightTelemetryPoint.createMany({
        data: flight.telemetry.map((t) => ({
          flightId: created.id,
          timestamp: t.timestamp,
          current: t.current,
          voltage: t.voltage,
          chargeUsed: t.chargeUsed,
          headspeed: t.headspeed,
          pwm: t.pwm,
          temp: t.temp,
        })),
      })
    }
  }

  if (skipped > 0) {
    await reporter.warn(
      `${skipped} flight${skipped === 1 ? '' : 's'} already imported — skipped (matched by model and start time)`,
    )
  }
}

// Runs the parse → persist pipeline in the background after create()
// or reimport() has returned. All progress and any failure is written to the
// Import row; the frontend polls it.
async function runImport(
  importId: number,
  format: string,
  dir: string,
  options: Record<string, string>,
): Promise<void> {
  const reporter = createProgressReporter(importId)
  try {
    const parser = parsers[format as keyof typeof parsers] as unknown as {
      parse(
        rawDataPath: string,
        options: Record<string, string>,
        onProgress?: ProgressReporter,
      ): Promise<ParsedImport>
    }
    const parsed = await parser.parse(dir, options, reporter)
    await persistParsedImport(importId, parsed, reporter)

    await prisma.import.update({
      where: { id: importId },
      data: {
        status: 'complete',
        phase: null,
        message: null,
        processed: null,
        total: null,
        finishedAt: new Date(),
      },
    })
  } catch (err) {
    console.error(`import ${importId} failed`, err)
    await prisma.import.update({
      where: { id: importId },
      data: {
        status: 'error',
        phase: null,
        errorMessage: err instanceof Error ? err.message : String(err),
        finishedAt: new Date(),
      },
    })
  }
}

async function deleteLinkedEntities(importId: number): Promise<void> {
  // Flights go before batteries so this import's own flights never block the
  // battery delete. A battery may still be referenced by flights from *other*
  // imports (batteries are upserted by name across imports) — the Flight.batteryId
  // FK is onDelete: SetNull, so those links are cleared rather than cascaded.
  await prisma.$transaction([
    prisma.flightTelemetryPoint.deleteMany({
      where: { flight: { importId } },
    }),
    prisma.flight.deleteMany({ where: { importId } }),
    prisma.battery.deleteMany({ where: { importId } }),
    prisma.model.deleteMany({ where: { importId } }),
  ])
}

export const importService = {
  async create(
    files: File[],
    format: string,
    options: Record<string, string>,
    description?: string,
  ) {
    if (!parsers[format as keyof typeof parsers]) throw new UnknownFormatError(format)

    const record = await prisma.import.create({
      data: { format, description: description ?? null, rawDataPath: '' },
    })

    const dir = importDir(record.id, format)
    await saveFiles(dir, files)

    await prisma.import.update({
      where: { id: record.id },
      data: { rawDataPath: dir },
    })

    // Run the pipeline in the background; the row is returned in "running" state
    // and the frontend polls it until status leaves "running".
    void runImport(record.id, format, dir, options)

    return importService.getById(record.id)
  },

  async list() {
    const imports = await prisma.import.findMany({
      orderBy: { createdAt: 'desc' },
      include: {
        _count: {
          select: { models: true, flights: true, batteries: true },
        },
      },
    })
    return imports.map(({ _count, ...imp }) => ({
      ...imp,
      counts: _count,
    }))
  },

  async getById(id: number) {
    const record = await prisma.import.findUnique({
      where: { id },
      include: {
        _count: {
          select: { models: true, flights: true, batteries: true },
        },
      },
    })
    if (!record) throw new ImportNotFoundError(id)
    const { _count, ...imp } = record
    return { ...imp, counts: _count }
  },

  async delete(id: number) {
    const record = await prisma.import.findUnique({ where: { id } })
    if (!record) throw new ImportNotFoundError(id)

    await prisma.import.delete({ where: { id } })

    if (record.rawDataPath && fs.existsSync(record.rawDataPath)) {
      fs.rmSync(record.rawDataPath, { recursive: true, force: true })
    }
  },

  async reimport(id: number, options: Record<string, string> = {}) {
    const record = await prisma.import.findUnique({ where: { id } })
    if (!record) throw new ImportNotFoundError(id)
    if (!parsers[record.format as keyof typeof parsers]) throw new UnknownFormatError(record.format)

    await deleteLinkedEntities(id)

    // Reset progress fields and re-run the pipeline in the background.
    await prisma.import.update({
      where: { id },
      data: {
        status: 'running',
        phase: null,
        message: null,
        processed: null,
        total: null,
        errorMessage: null,
        warnings: null,
        finishedAt: null,
      },
    })

    void runImport(id, record.format, record.rawDataPath, options)

    return importService.getById(id)
  },
}

// Any Import still "running" at startup belonged to a process that is now gone
// (single-process server) — mark it failed so the UI stops polling it forever.
export async function markStaleImportsFailed(): Promise<void> {
  const { count } = await prisma.import.updateMany({
    where: { status: 'running' },
    data: {
      status: 'error',
      phase: null,
      errorMessage: 'Interrupted by a server restart',
      finishedAt: new Date(),
    },
  })
  if (count > 0) console.log(`marked ${count} stale import(s) as failed`)
}
