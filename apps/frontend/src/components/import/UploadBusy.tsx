import { Loader2 } from 'lucide-react'

export interface UploadState {
  phase: 'reading' | 'uploading'
  /** 0–100 */
  percent: number
  /** files read so far / total, for the reading phase */
  read?: number
  total?: number
}

interface UploadBusyProps {
  state: UploadState | null
}

export default function UploadBusy({ state }: UploadBusyProps) {
  const label =
    state?.phase === 'reading'
      ? `Reading files… ${state.read ?? 0} / ${state.total ?? 0}`
      : state?.phase === 'uploading'
        ? `Uploading… ${state.percent}%`
        : 'Preparing…'

  return (
    <div className="flex flex-col gap-3 py-16">
      <div className="flex items-center gap-3">
        <Loader2 className="size-5 animate-spin text-brand-sky" />
        <p className="text-sm font-semibold">{label}</p>
      </div>
      <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
        <div
          className="h-full rounded-full bg-brand-sky transition-all"
          style={{ width: `${state?.percent ?? 0}%` }}
        />
      </div>
    </div>
  )
}
