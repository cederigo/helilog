import { useNavigate } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { batteryApi, batteryKeys } from '../lib/api'
import { formatAge, formatDateTime, formatOptional, formatTotalDuration } from '../lib/format'
import { Card, CardContent } from '@/components/ui/card'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'

export default function BatteryList() {
  const navigate = useNavigate()

  const { data: batteries, isPending, error } = useQuery({
    queryKey: batteryKeys.all,
    queryFn: batteryApi.getAll,
  })

  if (isPending)
    return <p className="py-12 text-center text-muted-foreground">Loading batteries…</p>
  if (error) return <p className="py-12 text-center text-brand-punch">Error: {error.message}</p>

  const rows = batteries ?? []

  return (
    <div>
      {/* Header */}
      <div className="flex items-baseline justify-between mb-6">
        <h1 className="text-2xl font-black tracking-tight">Batteries</h1>
        <span className="text-sm text-muted-foreground">
          {rows.length} {rows.length === 1 ? 'pack' : 'packs'}
        </span>
      </div>

      <Card className="overflow-hidden">
        <CardContent className="p-0">
          {rows.length === 0 ? (
            <p className="text-center text-muted-foreground text-sm py-8">
              No batteries imported yet
            </p>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead className="text-xs uppercase tracking-widest">Name</TableHead>
                  <TableHead className="text-xs uppercase tracking-widest">Capacity</TableHead>
                  <TableHead className="text-xs uppercase tracking-widest">Cells</TableHead>
                  <TableHead className="text-xs uppercase tracking-widest">Age</TableHead>
                  <TableHead className="text-xs uppercase tracking-widest">Flights</TableHead>
                  <TableHead className="text-xs uppercase tracking-widest">Total Time</TableHead>
                  <TableHead className="text-xs uppercase tracking-widest">Charge Used</TableHead>
                  <TableHead className="text-xs uppercase tracking-widest">Last Flight</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {rows.map((battery) => (
                  <TableRow
                    key={battery.id}
                    className="cursor-pointer"
                    onClick={() => navigate(`/batteries/${battery.id}`)}
                  >
                    <TableCell className="text-sm font-medium text-brand-sky hover:underline">
                      {battery.name}
                    </TableCell>
                    <TableCell className="text-sm tabular-nums">
                      {battery.capacity} mAh
                    </TableCell>
                    <TableCell className="text-sm tabular-nums">{battery.cells}S</TableCell>
                    <TableCell className="text-sm tabular-nums text-muted-foreground">
                      {formatOptional(battery.usage?.firstFlightDate, formatAge)}
                    </TableCell>
                    <TableCell className="text-sm tabular-nums">
                      {battery.usage?.flightCount ?? 0}
                    </TableCell>
                    <TableCell className="text-sm tabular-nums text-muted-foreground">
                      {formatOptional(battery.usage?.totalDuration, formatTotalDuration)}
                    </TableCell>
                    <TableCell className="text-sm tabular-nums text-muted-foreground">
                      {formatOptional(battery.usage?.totalChargeUsed, (v) => `${Math.round(v)} mAh`)}
                    </TableCell>
                    <TableCell className="text-sm tabular-nums text-muted-foreground">
                      {formatOptional(battery.usage?.lastFlightDate, formatDateTime)}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>
    </div>
  )
}
