import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

/** Mirrors `SyncState` in src-tauri/src/lib.rs (serialized as snake_case). */
export type SyncState = 'npcap_missing' | 'capture_failed' | 'waiting_for_loa_logs' | 'connected';

/** Mirrors `SyncSummary` in src-tauri/src/lib.rs. */
export interface SyncSummary {
  character: string | null;
  completed_steps: number;
  achievements: number;
  in_progress: number;
  /** Unix milliseconds. */
  at_ms: number;
}

/** Mirrors `RosterView` in src-tauri/src/cloud.rs. `key` is only an id between window and app. */
export interface RosterView {
  key: string;
  completed_steps: number;
  character: string | null;
  choice: 'connected' | 'declined' | null;
  last_upload_ms: number | null;
  /** A login is held for it: waiting for a yes/no, or for the network. */
  waiting: boolean;
  /** The roster's main character on arkward.lol, once an upload told us. */
  main: string | null;
  /** What the last upload changed on arkward.lol, in words. */
  note: string | null;
  /** arkward.lol knows this roster, so its page can be opened. */
  on_site: boolean;
}

/** Mirrors `View` in src-tauri/src/cloud.rs. */
export interface CloudView {
  paired: boolean;
  account: string | null;
  pairing_code: string | null;
  ask: RosterView | null;
  rosters: RosterView[];
  problem: string | null;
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
  cloud: CloudView;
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
export async function openLink(link: 'npcap' | 'site' | `roster:${string}`): Promise<void> {
  if (isTauri()) await invoke('open_link', { link });
}

/** The panel's More menu: check for updates (or install a ready one), or quit. */
export async function panelAction(action: 'update' | 'quit' | 'hide' | 'logs'): Promise<void> {
  if (isTauri()) await invoke('panel_action', { action });
}

export type CloudAction = 'pair' | 'cancel' | 'unpair' | 'connect' | 'decline';

/** arkward.lol buttons. Roster actions need the roster's key. */
export async function cloudAction(action: CloudAction, key?: string): Promise<void> {
  if (isTauri()) await invoke('cloud_action', { action, key: key ?? null });
}
