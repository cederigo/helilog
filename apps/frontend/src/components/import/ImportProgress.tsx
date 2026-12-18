import { useEffect, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Loader2 } from 'lucide-react'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { importApi, importKeys } from '../../lib/api'
import type { ImportRecord } from '../../lib/api'
import { parseWarnings } from './warnings'

interface ImportProgressProps {
  importId: number
  /** Called once when the import finishes successfully, with the refreshed record. */
  onComplete: (record: ImportRecord) => void
  /** Called when the user chooses to start over after a failure. */
  onRetry: () => void
}

const PHASE_LABELS: Record<string, string> = {
  login: 'Connecting',
  flights: 'Downloading flights',
  batteries: 'Downloading batteries',
  parse: 'Reading logs',
  persist: 'Saving',
}

export default function ImportProgress({ importId, onComplete, onRetry }: ImportProgressProps) {
  const query = useQuery({
    queryKey: importKeys.detail(importId),
    queryFn: () => importApi.getById(importId),
    refetchInterval: (q) => (q.state.data?.status === 'running' ? 500 : false),
  })

  const record = query.data
  const status = record?.status

  useEffect(() => {
    if (record && status === 'complete') onComplete(record)
  }, [record, status, onComplete])

  if (query.error) {
    return (
      <Alert variant="destructive">
        <AlertDescription>{query.error.message}</AlertDescription>
      </Alert>
    )
  }

  if (!record || status === 'complete') {
    return <Centered>Finishing up…</Centered>
  }

  if (status === 'error') {
    const warnings = parseWarnings(record.warnings)
    return (
      <div className="flex flex-col gap-4">
        <Alert variant="destructive">
          <AlertTitle>Import failed</AlertTitle>
          <AlertDescription>
            {record.errorMessage ?? 'Something went wrong during import.'}
          </AlertDescription>
        </Alert>
        {warnings.length > 0 && <WarningList warnings={warnings} />}
        <div>
          <Button size="sm" onClick={onRetry}>
            Try again
          </Button>
        </div>
      </div>
    )
  }

  // status === 'running'
  const phaseLabel = record.phase ? (PHASE_LABELS[record.phase] ?? record.phase) : 'Working'
  const hasBar = typeof record.total === 'number' && record.total > 0
  const processed = record.processed ?? 0
  const pct = hasBar ? Math.round((processed / (record.total ?? 1)) * 100) : 0
  const warnings = parseWarnings(record.warnings)

  return (
    <div className="flex flex-col gap-4 py-8">
      <div className="flex items-center gap-3">
        <Loader2 className="size-5 animate-spin text-brand-sky" />
        <div>
          <p className="text-sm font-semibold">{phaseLabel}</p>
          <p className="text-sm text-muted-foreground">
            {record.message ?? 'Please keep this page open…'}
          </p>
        </div>
      </div>

      {hasBar && (
        <div className="flex flex-col gap-1">
          <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
            <div
              className="h-full rounded-full bg-brand-sky transition-all"
              style={{ width: `${pct}%` }}
            />
          </div>
          <p className="text-xs tabular-nums text-muted-foreground">
            {processed} / {record.total}
          </p>
        </div>
      )}

      {warnings.length > 0 && <WarningList warnings={warnings} />}
    </div>
  )
}

function Centered({ children }: { children: ReactNode }) {
  return (
    <div className="flex flex-col items-center gap-4 py-16 text-center">
      <Loader2 className="size-8 animate-spin text-brand-sky" />
      <p className="text-sm text-muted-foreground">{children}</p>
    </div>
  )
}

function WarningList({ warnings }: { warnings: string[] }) {
  return (
    <Alert>
      <AlertTitle>
        {warnings.length} warning{warnings.length === 1 ? '' : 's'}
      </AlertTitle>
      <AlertDescription>
        <ul className="list-disc pl-4">
          {warnings.map((w) => (
            <li key={w}>{w}</li>
          ))}
        </ul>
      </AlertDescription>
    </Alert>
  )
}
