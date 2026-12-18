import { useParams, useNavigate, Link } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { flightApi, flightKeys } from '../lib/api'
import { formatDateTime, formatDuration, formatOptional } from '../lib/format'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import TelemetryChart from './TelemetryChart'

export default function FlightDetail() {
  const { id } = useParams()
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const flightId = Number(id)

  const {
    data: flight,
    isPending,
    error,
  } = useQuery({
    queryKey: flightKeys.detail(flightId),
    queryFn: () => flightApi.getById(flightId),
  })

  // Only offered when the immediately-preceding same-model flight looks like the
  // first half of this one (same battery, brief motor-off pause).
  const { data: mergeSuggestion } = useQuery({
    queryKey: [...flightKeys.detail(flightId), 'merge-suggestion'],
    queryFn: () => flightApi.mergeSuggestion(flightId),
  })
  const mergeIntoId = mergeSuggestion?.previousFlightId ?? null

  const mergeMut = useMutation({
    mutationFn: () => flightApi.merge([mergeIntoId!, flightId]),
    onSuccess: (survivor) => {
      queryClient.invalidateQueries({ queryKey: ['flights'] })
      navigate(`/flights/${survivor.id}`)
    },
  })

  if (isPending) return <p className="py-12 text-center text-muted-foreground">Loading flight…</p>
  if (error) return <p className="py-12 text-center text-brand-punch">Error: {error.message}</p>

  const rows: { label: string; value: string }[] = [
    { label: 'Date', value: formatDateTime(flight.date) },
    { label: 'Duration', value: formatDuration(flight.duration) },
    { label: 'Model', value: flight.model?.name ?? `Model #${flight.modelId}` },
    {
      label: 'Cells (detected)',
      value: formatOptional(flight.cellsDetected, (v) => `${v}S`),
    },
    { label: 'Max RPM', value: formatOptional(flight.maxRPM, (v) => `${v.toLocaleString()} rpm`) },
    { label: 'Max Power', value: formatOptional(flight.maxPower, (v) => `${v.toFixed(1)} W`) },
    { label: 'Max Current', value: formatOptional(flight.maxCurrent, (v) => `${v.toFixed(1)} A`) },
    { label: 'Min Voltage', value: formatOptional(flight.minVoltage, (v) => `${v.toFixed(2)} V`) },
    {
      label: 'Charge Used',
      value: formatOptional(flight.chargeUsed, (v) => `${Math.round(v)} mAh`),
    },
  ]

  return (
    <div className="flex flex-col gap-6">
      <div className="flex items-center gap-4">
        <Button variant="ghost" size="sm" onClick={() => navigate(-1)}>
          ← Back
        </Button>
        <h1 className="text-2xl font-black tracking-tight">
          Flight{' '}
          <span className="text-lg font-normal text-muted-foreground pl-4">
            @ {formatDateTime(flight.date)}
          </span>
        </h1>
        {mergeIntoId && (
          <div className="ml-auto">
            <Button
              variant="outline"
              size="sm"
              disabled={mergeMut.isPending}
              onClick={() => {
                if (
                  window.confirm(
                    'This looks like the second half of the previous flight (same battery, brief motor-off pause). Merge them into one flight?',
                  )
                ) {
                  mergeMut.mutate()
                }
              }}
            >
              Merge with previous
            </Button>
          </div>
        )}
      </div>
      {mergeMut.error && <p className="text-sm text-brand-punch">{mergeMut.error.message}</p>}

      <Card>
        <CardHeader className="pb-8">
          <CardTitle className="text-xs font-semibold uppercase tracking-widest text-muted-foreground">
            Flight Details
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
            <div>
              <dt className="text-xs uppercase tracking-widest text-muted-foreground mb-0.5">
                Battery
              </dt>
              <dd className="text-sm font-medium">
                {flight.battery ? (
                  <Link
                    to={`/batteries/${flight.battery.id}`}
                    className="text-brand-sky hover:underline"
                  >
                    {flight.battery.name} ({flight.battery.capacity} mAh · {flight.battery.cells}
                    S)
                  </Link>
                ) : (
                  '—'
                )}
              </dd>
            </div>
          </dl>
        </CardContent>
      </Card>
      <TelemetryChart flightId={flightId} />
    </div>
  )
}
