import { useCallback, useEffect, useState } from 'react'
import { useNavigate, useSearchParams } from 'react-router-dom'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { flightApi, flightKeys, modelApi, modelKeys, type FlightQueryInput } from '../lib/api'
import { Card, CardContent } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import FlightTable, { type FlightSortColumn } from './FlightTable'

const PAGE_SIZE = 25
const SEARCH_DEBOUNCE_MS = 300

export default function FlightList() {
  const navigate = useNavigate()
  const [searchParams, setSearchParams] = useSearchParams()

  const search = searchParams.get('q') ?? ''
  const modelId = searchParams.get('modelId') ?? ''
  const sortBy: FlightSortColumn = searchParams.get('sortBy') === 'duration' ? 'duration' : 'date'
  const sortOrder = searchParams.get('sortOrder') === 'asc' ? 'asc' : 'desc'
  const page = Math.max(1, Number.parseInt(searchParams.get('page') ?? '1', 10) || 1)

  // Local mirror of the search input; debounced into the URL.
  // Re-synced from the URL during render when it changes externally (e.g. back button).
  const [searchInput, setSearchInput] = useState(search)
  const [prevSearch, setPrevSearch] = useState(search)
  if (search !== prevSearch) {
    setPrevSearch(search)
    setSearchInput(search)
  }

  const updateParams = useCallback(
    (updates: Record<string, string | undefined>) => {
      const next = new URLSearchParams(searchParams)
      for (const [key, value] of Object.entries(updates)) {
        if (value === undefined || value === '') next.delete(key)
        else next.set(key, value)
      }
      setSearchParams(next)
    },
    [searchParams, setSearchParams],
  )

  // Filter changes reset pagination back to the first page
  const applyFilter = (updates: Record<string, string | undefined>) =>
    updateParams({ ...updates, page: undefined })

  useEffect(() => {
    if (searchInput === search) return
    const timer = setTimeout(() => {
      updateParams({ q: searchInput, page: undefined })
    }, SEARCH_DEBOUNCE_MS)
    return () => clearTimeout(timer)
  }, [searchInput, search, updateParams])

  const handleSortChange = (column: FlightSortColumn) => {
    if (column === sortBy) {
      applyFilter({ sortBy: column, sortOrder: sortOrder === 'asc' ? 'desc' : 'asc' })
    } else {
      applyFilter({ sortBy: column, sortOrder: 'desc' })
    }
  }

  const query: FlightQueryInput = {
    page: String(page),
    limit: String(PAGE_SIZE),
    sortBy,
    sortOrder,
    ...(search && { search }),
    ...(modelId && { modelId }),
  }

  const modelsQuery = useQuery({ queryKey: modelKeys.all, queryFn: modelApi.getAll })

  const flightsQuery = useQuery({
    queryKey: flightKeys.all(query),
    queryFn: () => flightApi.getAll(query),
    placeholderData: keepPreviousData,
  })

  if (flightsQuery.isPending)
    return <p className="py-12 text-center text-muted-foreground">Loading flights…</p>
  if (flightsQuery.error)
    return <p className="py-12 text-center text-brand-punch">Error: {flightsQuery.error.message}</p>

  const { flights, pagination } = flightsQuery.data
  const hasFilters = Boolean(search || modelId)

  return (
    <div>
      {/* Header */}
      <div className="flex items-baseline justify-between mb-6">
        <h1 className="text-2xl font-black tracking-tight">Flights</h1>
        <span className="text-sm text-muted-foreground">
          {pagination.total} {pagination.total === 1 ? 'flight' : 'flights'}
        </span>
      </div>

      {/* Filters */}
      <div className="flex flex-wrap items-center gap-2 mb-4">
        <Input
          value={searchInput}
          onChange={(e) => setSearchInput(e.target.value)}
          placeholder="Search by model…"
          className="w-full sm:w-64"
          aria-label="Search flights by model name"
        />
        <select
          value={modelId}
          onChange={(e) => applyFilter({ modelId: e.target.value })}
          className="h-10 rounded-md border border-input bg-background px-3 text-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 ring-offset-background cursor-pointer"
          aria-label="Filter by model"
        >
          <option value="">All models</option>
          {(modelsQuery.data ?? []).map((model) => (
            <option key={model.id} value={String(model.id)}>
              {model.name}
            </option>
          ))}
        </select>
        {(hasFilters || page > 1) && (
          <Button
            variant="ghost"
            size="sm"
            onClick={() => updateParams({ q: undefined, modelId: undefined, page: undefined })}
          >
            Clear
          </Button>
        )}
      </div>

      <Card className="overflow-hidden">
        <CardContent className="p-0">
          {flights.length === 0 ? (
            <div className="text-center text-muted-foreground text-sm py-8">
              {hasFilters ? (
                <p>No flights match your filters</p>
              ) : (
                <div className="flex flex-col items-center gap-3">
                  <p>No flights logged yet</p>
                  <Button size="sm" onClick={() => navigate('/import')}>
                    Log flight
                  </Button>
                </div>
              )}
            </div>
          ) : (
            <FlightTable
              flights={flights}
              sortBy={sortBy}
              sortOrder={sortOrder}
              onSortChange={handleSortChange}
            />
          )}
        </CardContent>

        {/* Pagination */}
        {pagination.totalPages > 1 && (
          <div className="flex items-center justify-between border-t px-4 py-3">
            <span className="text-xs text-muted-foreground">
              Page {pagination.page} of {pagination.totalPages}
            </span>
            <div className="flex gap-2">
              <Button
                variant="outline"
                size="sm"
                disabled={pagination.page <= 1}
                onClick={() => updateParams({ page: String(pagination.page - 1) })}
              >
                Previous
              </Button>
              <Button
                variant="outline"
                size="sm"
                disabled={pagination.page >= pagination.totalPages}
                onClick={() => updateParams({ page: String(pagination.page + 1) })}
              >
                Next
              </Button>
            </div>
          </div>
        )}
      </Card>
    </div>
  )
}