import { useNavigate } from 'react-router-dom'
import type { flightApi } from '../lib/api'
import { formatDateTime, formatDuration, formatOptional } from '../lib/format'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'

export type FlightRow = Awaited<ReturnType<typeof flightApi.getAll>>['flights'][number]
export type FlightSortColumn = 'date' | 'duration'
export type FlightSortOrder = 'asc' | 'desc'

interface FlightTableProps {
  flights: FlightRow[]
  hideModel?: boolean
  sortBy?: FlightSortColumn
  sortOrder?: FlightSortOrder
  onSortChange?: (column: FlightSortColumn) => void
}

export default function FlightTable({
  flights,
  hideModel = false,
  sortBy,
  sortOrder,
  onSortChange,
}: FlightTableProps) {
  const navigate = useNavigate()

  const sortableHead = (column: FlightSortColumn, label: string) => {
    if (!onSortChange)
      return <TableHead className="text-xs uppercase tracking-widest">{label}</TableHead>

    const isActive = sortBy === column
    return (
      <TableHead className="p-0">
        <button
          type="button"
          onClick={() => onSortChange(column)}
          className="flex h-12 w-full items-center gap-1 px-4 text-left text-xs uppercase tracking-widest text-muted-foreground hover:text-foreground cursor-pointer"
        >
          {label}
          {isActive && <span aria-hidden="true">{sortOrder === 'asc' ? '↑' : '↓'}</span>}
        </button>
      </TableHead>
    )
  }

  return (
    <Table>
      <TableHeader>
        <TableRow>
          {sortableHead('date', 'Date')}
          {!hideModel && <TableHead className="text-xs uppercase tracking-widest">Model</TableHead>}
          {sortableHead('duration', 'Duration')}
          <TableHead className="text-xs uppercase tracking-widest">Max RPM</TableHead>
          <TableHead className="text-xs uppercase tracking-widest">Max Power</TableHead>
          <TableHead className="text-xs uppercase tracking-widest">Charge Used</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {flights.map((flight) => (
          <TableRow
            key={flight.id}
            className="cursor-pointer"
            onClick={() => navigate(`/flights/${flight.id}`)}
          >
            <TableCell className="text-sm tabular-nums">{formatDateTime(flight.date)}</TableCell>
            {!hideModel && (
              <TableCell
                className="text-sm text-brand-sky hover:underline"
                onClick={(e) => {
                  e.stopPropagation()
                  navigate(`/models/${flight.modelId}`)
                }}
              >
                {flight.model?.name ?? `Model #${flight.modelId}`}
              </TableCell>
            )}
            <TableCell className="text-sm tabular-nums">
              {formatDuration(flight.duration)}
            </TableCell>
            <TableCell className="text-sm tabular-nums text-muted-foreground">
              {formatOptional(flight.maxRPM, (v) => `${v.toLocaleString()} rpm`)}
            </TableCell>
            <TableCell className="text-sm tabular-nums text-muted-foreground">
              {formatOptional(flight.maxPower, (v) => `${v.toFixed(1)} W`)}
            </TableCell>
            <TableCell className="text-sm tabular-nums text-muted-foreground">
              {formatOptional(flight.chargeUsed, (v) => `${Math.round(v)} mAh`)}
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )
}
