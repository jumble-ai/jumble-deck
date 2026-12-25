import type { AddSubscriptionReq } from './bindings/AddSubscriptionReq';
import type { ApiError } from './bindings/ApiError';
import type { AppSnapshot } from './bindings/AppSnapshot';
import type { LogEntry } from './bindings/LogEntry';
import type { SseMessage } from './bindings/SseMessage';
import type { SubscriptionView } from './bindings/SubscriptionView';
import type { UpdateSettingsReq } from './bindings/UpdateSettingsReq';
import type { UpdateSubscriptionReq } from './bindings/UpdateSubscriptionReq';

export type {
  AddSubscriptionReq,
  AppSnapshot,
  LogEntry,
  SseMessage,
  SubscriptionView,
  UpdateSettingsReq,
  UpdateSubscriptionReq,
};

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    headers: { 'Content-Type': 'application/json', ...(init?.headers ?? {}) },
    ...init,
  });
  if (!res.ok) {
    let msg = `HTTP ${res.status}`;
    try {
      const body = (await res.json()) as ApiError;
      if (body?.error) msg = body.error;
    } catch {
      // ignore non-json body
    }
    throw new Error(msg);
  }
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  if (!text) return undefined as T;
  return JSON.parse(text) as T;
}

export const api = {
  getState: () => req<AppSnapshot>('/api/state'),
  connect: (id: string) => req<AppSnapshot>(`/api/connect/${id}`, { method: 'POST' }),
  disconnect: () => req<AppSnapshot>('/api/disconnect', { method: 'POST' }),
  reconnect: () => req<AppSnapshot>('/api/reconnect', { method: 'POST' }),
  addSubscription: (body: AddSubscriptionReq) =>
    req<SubscriptionView>('/api/subscriptions', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  refreshSubscription: (id: string) =>
    req<{ imported: number }>(`/api/subscriptions/${id}/refresh`, { method: 'POST' }),
  updateSubscription: (id: string, body: UpdateSubscriptionReq) =>
    req<SubscriptionView>(`/api/subscriptions/${id}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  deleteSubscription: (id: string) =>
    req<void>(`/api/subscriptions/${id}`, { method: 'DELETE' }),
  pingProfile: (id: string) =>
    req<{ profile_id: string; ms: number | null }>(`/api/ping/${id}`, { method: 'POST' }),
  pingAll: () => req<void>('/api/ping-all', { method: 'POST' }),
  updateSettings: (body: UpdateSettingsReq) =>
    req<AppSnapshot>('/api/settings', {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  getLogs: () => req<LogEntry[]>('/api/logs'),
  clearLogs: () => req<void>('/api/logs', { method: 'DELETE' }),
};

export function subscribeEvents(onMessage: (msg: SseMessage) => void): () => void {
  const es = new EventSource('/api/events');
  es.onmessage = (ev) => {
    try {
      const parsed = JSON.parse(ev.data) as SseMessage;
      onMessage(parsed);
    } catch {
      // ignore keepalive/malformed
    }
  };
  return () => es.close();
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  const exp = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const val = bytes / Math.pow(1024, exp);
  return `${val >= 100 ? val.toFixed(0) : val.toFixed(1)} ${units[exp]}`;
}

export function formatRate(bps: number): string {
  return `${formatBytes(bps)}/s`;
}

export function formatUptime(sinceUnix: number | null, nowSec: number): string {
  if (!sinceUnix) return '00:00:00';
  const diff = Math.max(0, nowSec - sinceUnix);
  const h = Math.floor(diff / 3600);
  const m = Math.floor((diff % 3600) / 60);
  const s = diff % 60;
  return [h, m, s].map((v) => String(v).padStart(2, '0')).join(':');
}
