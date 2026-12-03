import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Project, SyncStatus } from './types';

type Values = Record<string, unknown>;

/** Thin typed wrapper over the generic CRUD commands in src-tauri/src/commands.rs. */
export const db = {
  list: <T>(table: string, filter?: Values, order?: string[]) => invoke<T[]>('db_list', { table, filter, order }),
  insert: <T>(table: string, values: Values) => invoke<T>('db_insert', { table, values }),
  update: <T>(table: string, id: number, values: Values) => invoke<T>('db_update', { table, id, values }),
  remove: (table: string, id: number) => invoke<void>('db_delete', { table, id }),
};

export const api = {
  listProjects: () => invoke<Project[]>('list_projects'),
  createProject: (values: Values, useTemplate: boolean) => invoke<Project>('create_project', { values, useTemplate }),
  applyTemplate: (projectId: number) => invoke<void>('apply_template', { projectId }),
  touchProject: (id: number) => invoke<void>('touch_project', { id }),
  getSetting: (key: string) => invoke<string | null>('get_setting', { key }),
  setSetting: (key: string, value: string) => invoke<void>('set_setting', { key, value }),
  projectSummary: (id: number) => invoke<string>('project_summary', { id }),
  writeProjectContext: (id: number, folder: string) => invoke<string>('write_project_context', { id, folder }),
  dataLocation: () => invoke<string>('data_location'),
  /** Opens in the system browser. Adds https:// when the scheme is missing. */
  openUrl: (url: string) => invoke<void>('open_url', { url: normalizeUrl(url) }),
};

export const syncApi = {
  status: () => invoke<SyncStatus>('sync_status'),
  /** `replaceLocal`: go ahead even though this device has its own data (it is backed up first). */
  connect: (url: string, token: string, replaceLocal = false) =>
    invoke<{ action: 'uploaded' | 'downloaded' | 'needs_confirm'; backup: string | null }>('sync_connect', { url, token, replaceLocal }),
  disconnect: () => invoke<void>('sync_disconnect'),
  now: () => invoke<void>('sync_now'),
  onStatus: (f: (s: SyncStatus) => void) => listen<SyncStatus>('dd://sync-status', (e) => f(e.payload)),
  /** Fires when a sync brought in changes from another device. */
  onChanged: (f: () => void) => listen('dd://changed', () => f()),
};

export function normalizeUrl(url: string): string {
  const u = url.trim();
  return /^[a-z][a-z0-9+.-]*:/i.test(u) ? u : `https://${u}`;
}
