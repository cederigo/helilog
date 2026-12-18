import { useParams, useNavigate } from 'react-router-dom'
import { useQueries } from '@tanstack/react-query'
import { batteryApi, batteryKeys, flightApi, flightKeys } from '../lib/api'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import FlightTable from './FlightTable'

export default function BatteryDetail() {
  const { id } = useParams()
  const navigate = useNavigate()
  const batteryId = Number(id)

  const [batteryQuery, flightsQuery] = useQueries({
    queries: [
      { queryKey: batteryKeys.detail(batteryId), queryFn: () => batteryApi.getById(batteryId) },
      {
        queryKey: flightKeys.all({ batteryId: String(batteryId), sortOrder: 'asc', limit: '1000' }),
        queryFn: () =>
          flightApi.getAll({ batteryId: String(batteryId), sortOrder: 'asc', limit: '1000' }),
      },
    ],
  })

  const isPending = [batteryQuery, flightsQuery].some((q) => q.isPending)
  const error = [batteryQuery, flightsQuery].find((q) => q.error)?.error
  const battery = batteryQuery.data
  const flightsData = flightsQuery.data

  if (isPending) return <p className="py-12 text-center text-muted-foreground">Loading…</p>
  if (error) return <p className="py-12 text-center text-brand-punch">Error: {error.message}</p>
  if (!battery) return null

  const rows: { label: string; value: string }[] = [
    { label: 'Name', value: battery.name },
    { label: 'Capacity', value: `${battery.capacity} mAh` },
    { label: 'Cells', value: `${battery.cells}S` },
  ]

  const flights = flightsData?.flights ?? []

  return (
    <div>
      <div className="flex items-center gap-4 mb-6">
        <Button variant="ghost" size="sm" onClick={() => navigate(-1)}>
          ← Back
        </Button>
        <h1 className="text-2xl font-black tracking-tight">{battery.name}</h1>
      </div>

      <Card className="mb-4">
        <CardHeader className="pb-2 pt-4">
          <CardTitle className="text-xs font-semibold uppercase tracking-widest text-muted-foreground">
            Battery Details
          </CardTitle>
        </CardHeader>
        <CardContent>
          <dl className="grid grid-cols-2 gap-x-8 gap-y-3">
            {rows.map(({ label, value }) => (
              <div key={label}>
                <dt className="text-xs uppercase tracking-widest text-muted-foreground mb-0.5">
                  {label}
                </dt>
                <dd className="text-sm font-medium">{value}</dd>
              </div>
            ))}
          </dl>
        </CardContent>
      </Card>

      <Card className="overflow-hidden">
        <CardHeader className="pb-2 pt-4">
          <CardTitle className="text-xs font-semibold uppercase tracking-widest text-muted-foreground">
            Flights
          </CardTitle>
        </CardHeader>
        <CardContent className="p-0">
          {flights.length === 0 ? (
            <p className="text-center text-muted-foreground text-sm py-8">No flights logged</p>
          ) : (
            <FlightTable flights={[...flights].reverse()} />
          )}
        </CardContent>
      </Card>
    </div>
  )
}
