export function formatDateTime(date: string | Date): string {
  return new Date(date).toLocaleString('de-CH', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  })
}

export function formatDuration(seconds: number): string {
  const m = Math.floor(seconds / 60)
  const s = seconds % 60
  return `${m}m ${s}s`
}

export function formatOptional<T>(val: T | null | undefined, fmt: (v: T) => string): string {
  return val == null ? '—' : fmt(val)
}

// Total duration across many flights — hour-scale, unlike formatDuration's m/s.
export function formatTotalDuration(seconds: number): string {
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  if (hours > 0) return `${hours}h ${String(minutes).padStart(2, '0')}m`
  return formatDuration(seconds)
}

// How long ago something started, coarsest readable unit: days → months → years.
export function formatAge(since: string | Date): string {
  const ms = Date.now() - new Date(since).getTime()
  if (ms <= 0) return '—'
  const days = Math.floor(ms / 86_400_000)
  // Below ~6 weeks a month figure would always read "1 mo" — show days instead.
  if (days < 45) return `${days}d`
  const months = Math.floor(days / 30.44) // average Gregorian month
  if (months < 24) return `${months} mo`
  const years = Math.floor(months / 12)
  return `${years}y ${months % 12}mo`
}
