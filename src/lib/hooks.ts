import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { db, syncApi } from './api';
import type { SyncStatus } from './types';

// Bumped whenever a sync brings in changes from another device, so every view reloads.
let dataVersion = 0;
const subscribers = new Set<() => void>();
export function dataChanged() {
  dataVersion++;
  subscribers.forEach((f) => f());
}
/** Changes when another device's edits arrive: add it to a data-loading effect's dependencies. */
export function useDataVersion() {
  return useSyncExternalStore(
    (f) => { subscribers.add(f); return () => { subscribers.delete(f); }; },
    () => dataVersion,
  );
}

/** Loads rows from a table; `reload()` refetches after a mutation. Reloads after a sync. */
export function useRows<T>(table: string, filter?: Record<string, unknown>, order?: string[]) {
  const [rows, setRows] = useState<T[] | null>(null);
  const version = useDataVersion();
  const key = JSON.stringify([table, filter, order]);
  const reload = useCallback(async () => {
    setRows(await db.list<T>(table, filter, order));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  useEffect(() => { void reload(); }, [reload, version]);
  return { rows, setRows, reload };
}

/**
 * Debounced autosave. Saves ~700ms after the last change, on blur (call flush),
 * and when the component unmounts, so nothing typed is ever lost.
 *
 * `adopt` handles `saved` changing from elsewhere (an edit synced from another device):
 * when there are no unsaved edits here it is called with the new value, and should return
 * true if it took it (false to leave the field alone, e.g. while it has focus).
 */
export function useAutosave<T>(value: T, saved: T, save: (v: T) => void | Promise<void>, delay = 700, adopt?: (v: T) => boolean) {
  const latest = useRef({ value, saved, save });
  latest.current = { value, saved, save };
  const lastSaved = useRef(saved);

  const flush = useCallback(() => {
    const { value, save } = latest.current;
    if (JSON.stringify(value) !== JSON.stringify(lastSaved.current)) {
      lastSaved.current = value;
      void save(value);
    }
  }, []);

  useEffect(() => {
    const t = setTimeout(flush, delay);
    return () => clearTimeout(t);
  }, [value, delay, flush]);

  useEffect(() => () => flush(), [flush]);

  const savedKey = JSON.stringify(saved);
  useEffect(() => {
    if (!adopt) return;
    const last = JSON.stringify(lastSaved.current);
    const unsaved = JSON.stringify(latest.current.value) !== last;
    if (savedKey !== last && !unsaved && adopt(latest.current.saved)) lastSaved.current = latest.current.saved;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [savedKey]);

  return flush;
}

/** Live sync status. Also re-renders every 30s so "synced N min ago" stays true. */
export function useSyncStatus() {
  const [status, setStatus] = useState<SyncStatus | null>(null);
  const [, tick] = useState(0);
  useEffect(() => {
    void syncApi.status().then(setStatus);
    const off = syncApi.onStatus(setStatus);
    const t = setInterval(() => tick((n) => n + 1), 30_000);
    return () => { void off.then((f) => f()); clearInterval(t); };
  }, []);
  return status;
}

export function syncSummary(s: SyncStatus | null): string {
  if (!s || s.state === 'off') return 'Not syncing';
  const waiting = s.pending ? ` · ${s.pending} change${s.pending === 1 ? '' : 's'} waiting` : '';
  if (s.state === 'offline') return `Offline${waiting}`;
  if (s.state === 'error') return 'Sync problem';
  if (s.state === 'syncing') return 'Syncing…';
  if (!s.last_synced) return `Not synced yet${waiting}`;
  const mins = Math.floor((Date.now() / 1000 - Number(s.last_synced)) / 60);
  const ago = mins < 1 ? 'just now' : mins < 60 ? `${mins} min ago` : mins < 1440 ? `${Math.floor(mins / 60)} h ago` : `${Math.floor(mins / 1440)} d ago`;
  return `Synced ${ago}${waiting}`;
}
