import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

/** Mirrors `SyncState` in src-tauri/src/lib.rs (serialized as snake_case). */
export type SyncState = 'npcap_missing' | 'capture_failed' | 'waiting_for_loa_logs' | 'connected';

/** Mirrors `SyncSummary` in src-tauri/src/lib.rs. */
export interface SyncSummary {
  completed_steps: number;
  achievements: number;
  in_progress: number;
  /** Unix milliseconds. */
  at_ms: number;
}

/** Mirrors `Status` in src-tauri/src/lib.rs. */
export interface Status {
  state: SyncState;
  label: string;
  detail: string;
  /** The game is running (LOA Logs' traffic shows game packets). */
  game_active: boolean;
  last_sync: SyncSummary | null;
  /** Version of a downloaded update waiting to be installed (it installs once the game is closed). */
  update_ready: string | null;
  app_version: string;
  nineveh_port: number;
}

/** Asks the Rust side for the current status. Returns null when running in a plain browser (vite dev). */
export async function getStatus(): Promise<Status | null> {
  if (!isTauri()) return null;
  return invoke<Status>('get_status');
}

/** Calls `handler` on every status change. Returns a function that stops listening. */
export async function onStatus(handler: (s: Status) => void): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<Status>('status', (e) => handler(e.payload));
}

/** Opens a fixed page in the default browser: Npcap's download page or arkward.lol. */
export async function openLink(link: 'npcap' | 'site'): Promise<void> {
  if (isTauri()) await invoke('open_link', { link });
}

/** The panel's More menu: check for updates (or install a ready one), or quit. */
export async function panelAction(action: 'update' | 'quit' | 'hide' | 'logs'): Promise<void> {
  if (isTauri()) await invoke('panel_action', { action });
}
