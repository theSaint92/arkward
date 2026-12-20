import { invoke, isTauri } from '@tauri-apps/api/core';

/** Mirrors `SyncState` in src-tauri/src/lib.rs (serialized as snake_case). */
export type SyncState = 'waiting_for_loa_logs';

/** Mirrors `Status` in src-tauri/src/lib.rs. */
export interface Status {
  state: SyncState;
  label: string;
  app_version: string;
  nineveh_port: number;
}

/** Asks the Rust side for the current status. Returns null when running in a plain browser (vite dev). */
export async function getStatus(): Promise<Status | null> {
  if (!isTauri()) return null;
  return invoke<Status>('get_status');
}
