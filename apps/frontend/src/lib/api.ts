import { hc } from 'hono/client'
import type { AppType } from '@helilog/backend'
import type { FlightQueryInput } from '@helilog/shared'

export type { FlightQueryInput }

// VITE_API_URL is the server root (e.g. http://localhost:3000)
export const API_BASE_URL = import.meta.env.VITE_API_URL || 'http://localhost:3000'

const client = hc<AppType>(API_BASE_URL)

// Model API
export const modelApi = {
  getAll: async () => {
    const res = await client.api.models.$get()
    return res.json()
  },
  getById: async (id: number) => {
    const res = await client.api.models[':id'].$get({ param: { id: String(id) } })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  create: async (data: Parameters<typeof client.api.models.$post>[0]['json']) => {
    const res = await client.api.models.$post({ json: data })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  update: async (
    id: number,
    data: Parameters<(typeof client.api.models)[':id']['$put']>[0]['json'],
  ) => {
    const res = await client.api.models[':id'].$put({ param: { id: String(id) }, json: data })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  delete: async (id: number) => {
    const res = await client.api.models[':id'].$delete({ param: { id: String(id) } })
    return res.json()
  },
}

// Flight API
export const flightApi = {
  getAll: async (query: FlightQueryInput) => {
    const res = await client.api.flights.$get({ query })
    return res.json()
  },
  getById: async (id: number) => {
    const res = await client.api.flights[':id'].$get({ param: { id: String(id) } })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  create: async (data: Parameters<typeof client.api.flights.$post>[0]['json']) => {
    const res = await client.api.flights.$post({ json: data })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  update: async (
    id: number,
    data: Parameters<(typeof client.api.flights)[':id']['$put']>[0]['json'],
  ) => {
    const res = await client.api.flights[':id'].$put({ param: { id: String(id) }, json: data })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  delete: async (id: number) => {
    const res = await client.api.flights[':id'].$delete({ param: { id: String(id) } })
    return res.json()
  },
  merge: async (ids: number[]) => {
    const res = await client.api.flights.merge.$post({ json: { ids } })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  mergeSuggestion: async (id: number) => {
    const res = await client.api.flights[':id']['merge-suggestion'].$get({
      param: { id: String(id) },
    })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  getTelemetry: async (id: number) => {
    const res = await client.api.flights[':id'].telemetry.$get({ param: { id: String(id) } })
    const body = await res.json()
    if ('error' in body) throw new Error((body as { error: string }).error)
    return body
  },
}

// Battery API
export const batteryApi = {
  getAll: async () => {
    const res = await client.api.batteries.$get()
    return res.json()
  },
  getById: async (id: number) => {
    const res = await client.api.batteries[':id'].$get({ param: { id: String(id) } })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
}

export type BatteryRow = Awaited<ReturnType<typeof batteryApi.getAll>>[number]

// Stats API
export const statsApi = {
  getStats: async () => {
    const res = await client.api.stats.$get()
    return res.json()
  },
  getRecent: async () => {
    const res = await client.api.stats.recent.$get()
    return res.json()
  },
  getWeeklyTrends: async () => {
    const res = await client.api.stats.trends.weekly.$get()
    return res.json()
  },
  getMonthlyTrends: async () => {
    const res = await client.api.stats.trends.monthly.$get()
    return res.json()
  },
}

// Maintenance API
export const maintenanceApi = {
  create: async (data: Parameters<typeof client.api.maintenance.$post>[0]['json']) => {
    const res = await client.api.maintenance.$post({ json: data })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  getForModel: async (id: number) => {
    const res = await client.api.maintenance.models[':id'].maintenance.$get({
      param: { id: String(id) },
    })
    return res.json()
  },
  getAlerts: async () => {
    const res = await client.api.maintenance.alerts.$get()
    return res.json()
  },
}

// Import API
export const importApi = {
  list: async () => {
    const res = await client.api.imports.$get()
    return res.json()
  },
  getById: async (id: number) => {
    const res = await client.api.imports[':id'].$get({ param: { id: String(id) } })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  // POST /api/imports takes multipart/form-data (files[], format, options, description),
  // which the Hono RPC client does not type — send a real FormData. Uses XHR (not
  // fetch) so the caller can show upload progress; onUploadProgress gets 0–100.
  create: (form: FormData, onUploadProgress?: (percent: number) => void) =>
    new Promise<Awaited<ReturnType<typeof importApi.getById>>>((resolve, reject) => {
      const xhr = new XMLHttpRequest()
      xhr.open('POST', `${API_BASE_URL}/api/imports`)
      xhr.responseType = 'text'
      xhr.upload.addEventListener('progress', (e) => {
        if (e.lengthComputable && onUploadProgress) {
          onUploadProgress(Math.round((e.loaded / e.total) * 100))
        }
      })
      xhr.addEventListener('load', () => {
        let body: { error?: string } | Awaited<ReturnType<typeof importApi.getById>>
        try {
          body = JSON.parse(xhr.responseText)
        } catch {
          reject(new Error('Import failed: invalid server response'))
          return
        }
        if (xhr.status >= 200 && xhr.status < 300) {
          resolve(body as Awaited<ReturnType<typeof importApi.getById>>)
        } else {
          reject(new Error((body as { error?: string }).error ?? 'Import failed'))
        }
      })
      xhr.addEventListener('error', () => reject(new Error('Network error during upload')))
      xhr.addEventListener('abort', () => reject(new Error('Upload cancelled')))
      xhr.send(form)
    }),
  remove: async (id: number) => {
    const res = await client.api.imports[':id'].$delete({ param: { id: String(id) } })
    const body = await res.json()
    if ('error' in body) throw new Error(body.error)
    return body
  },
  // POST /api/imports/:id/reimport takes an untyped JSON body ({ options }) —
  // the Hono RPC client does not model it, so use fetch directly.
  reimport: async (id: number, options?: Record<string, string>) => {
    const res = await fetch(`${API_BASE_URL}/api/imports/${id}/reimport`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(options ? { options } : {}),
    })
    const body = await res.json()
    if (!res.ok) throw new Error((body as { error?: string }).error ?? 'Re-import failed')
    return body as Awaited<ReturnType<typeof importApi.getById>>
  },
}

export type ImportRecord = Awaited<ReturnType<typeof importApi.list>>[number]

// Query key factories
export const modelKeys = {
  all: ['models'] as const,
  detail: (id: number) => ['models', id] as const,
}

export const flightKeys = {
  all: (params?: FlightQueryInput) => ['flights', params ?? {}] as const,
  detail: (id: number) => ['flights', id] as const,
  telemetry: (id: number) => ['flights', id, 'telemetry'] as const,
}

export const batteryKeys = {
  all: ['batteries'] as const,
  detail: (id: number) => ['batteries', id] as const,
}

export const statsKeys = {
  overview: ['stats', 'overview'] as const,
  recent: ['stats', 'recent'] as const,
  weeklyTrends: ['stats', 'trends', 'weekly'] as const,
  monthlyTrends: ['stats', 'trends', 'monthly'] as const,
}

export const maintenanceKeys = {
  forModel: (id: number) => ['maintenance', 'model', id] as const,
  alerts: ['maintenance', 'alerts'] as const,
}

export const importKeys = {
  all: ['imports'] as const,
  detail: (id: number) => ['imports', id] as const,
}
