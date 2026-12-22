/** Calls to the Arkward server (same origin). */

export interface Me {
  name: string;
  avatar: string | null;
}

export interface CatalogEntry {
  id: number;
  name: string;
  category: string;
  subcategory: string | null;
  icon: string | null;
  description: string | null;
  objectives: string[];
  xp: number | null;
  /** 0 normal (grey), 1 uncommon (green), 2 rare (blue); null if codex doesn't say. */
  grade: number | null;
  /** Each step's goals; null until codex's page has been read for them. */
  steps: string[][] | null;
  /** Codex lists it but the game doesn't (removed content, never released): why. */
  not_in_game: string | null;
  /** The game has it, but nobody can earn it right now (disabled content, …): why. */
  unobtainable: string | null;
}

/** [achievement id, step, "YYYY-MM-DD HH:MM" in the game's clock] */
export type StepRow = [number, number, string];
/** [achievement id, step, counter values] */
export type ProgressRow = [number, number, number[]];

export interface Roster {
  id: number;
  characters: string[];
  updated_at: string | null;
  steps: StepRow[];
  progress: ProgressRow[];
}

export interface MyRoster {
  id: number;
  characters: string[];
  completed_steps: number;
  last_upload_at: string | null;
  /** The main character: picked by the owner (`main_chosen`) or by uploads. */
  main: string | null;
  main_chosen: boolean;
  /** Shown on the leaderboard. */
  listed: boolean;
}

export interface LeaderRow {
  id: number;
  main: string | null;
  characters: number;
  points: number;
  /** Fully completed achievements. */
  complete: number;
  updated_at: string | null;
}

export interface Device {
  id: number;
  name: string;
  paired_at: string;
  last_seen_at: string | null;
}

export class HttpError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(path, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body)
  });
  if (!res.ok) {
    let msg = res.statusText;
    try {
      msg = (await res.json()).error ?? msg;
    } catch {
      /* not JSON */
    }
    throw new HttpError(res.status, msg);
  }
  return res.status === 204 ? (undefined as T) : ((await res.json()) as T);
}

/** The logged-in player, or null when nobody is logged in. */
export async function me(): Promise<Me | null> {
  try {
    return await call<Me>('GET', '/api/me');
  } catch (e) {
    if (e instanceof HttpError && e.status === 401) return null;
    throw e;
  }
}

let catalogCache: Promise<Map<number, CatalogEntry>> | null = null;

export function catalog(): Promise<Map<number, CatalogEntry>> {
  catalogCache ??= call<{ achievements: CatalogEntry[] }>('GET', '/api/catalog').then(
    (c) => new Map(c.achievements.map((a) => [a.id, a]))
  );
  return catalogCache;
}

/** A roster by its number or any of its characters' names. */
export const roster = (key: string) => call<Roster>('GET', `/api/rosters/${encodeURIComponent(key)}`);
/** The roster's address: one of its characters (any of them opens it), else its number. */
export const rosterPath = (r: { id: number; characters: string[] }) =>
  `/roster/${encodeURIComponent(r.characters[0] ?? String(r.id))}`;
export const myRosters = () => call<{ rosters: MyRoster[] }>('GET', '/api/me/rosters').then((r) => r.rosters);
/** Takes a character off one of the player's rosters (uploads only ever add characters). */
export const removeCharacter = (id: number, name: string) =>
  call<void>('POST', `/api/me/rosters/${id}/characters/remove`, { name });
export const leaderboard = () => call<{ rosters: LeaderRow[]; achievements: number }>('GET', '/api/leaderboard');
/** The owner's choices for a roster: its main character (null: picked by uploads again), and
 *  whether it is on the leaderboard. Fields left out stay as they are. */
export const rosterSettings = (id: number, s: { main?: string | null; listed?: boolean }) =>
  call<void>('POST', `/api/me/rosters/${id}/settings`, s);
export const deleteRoster = (id: number) => call<void>('POST', `/api/me/rosters/${id}/delete`, { confirm: id });
export const devices = () => call<{ devices: Device[] }>('GET', '/api/devices').then((r) => r.devices);
export const removeDevice = (id: number) => call<void>('DELETE', `/api/devices/${id}`);
export const logout = () => call<void>('POST', '/api/auth/logout');
export const pairInfo = (code: string) =>
  call<{ code: string; device_name: string; approved: boolean }>('GET', `/api/pair/info?code=${encodeURIComponent(code)}`);
export const approvePair = (code: string) => call<void>('POST', '/api/pair/approve', { code });

/** Where "Log in with Discord" goes, returning to `next` afterwards. */
export function loginUrl(next: string = location.pathname + location.search): string {
  return `/api/auth/discord/login?next=${encodeURIComponent(next)}`;
}
