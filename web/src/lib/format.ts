const num = new Intl.NumberFormat();
const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });
const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

export const n = (x: number) => num.format(x);

/** An ISO time from the server (UTC). */
export const when = (iso: string | null) => (iso ? dateTime.format(new Date(iso)) : 'never');

/** A game date "YYYY-MM-DD HH:MM": the game's own clock, shown as it is. */
export function gameDate(s: string): string {
  const [d] = s.split(' ');
  const [y, m, day] = (d ?? '').split('-').map(Number);
  return y && m && day ? date.format(new Date(y, m - 1, day)) : s;
}

/**
 * The target in an objective line or description: "Use Black Mist 100 times" → 100, "Catch 750
 * fish … with 5 stacks" → 750, "Reach 1,500 accumulated login days" → 1500, "Mount the Red
 * Ladybug" → 1 (once). None where the counter isn't a count (PvP ranks) or codex lost the number
 * ("Level 3 or higher  time(s)").
 */
export function target(text: string): number | null {
  if (/\bin PvP\b/.test(text)) return null;
  const times = text.match(/(\d[\d,]*)\s+times?\b/);
  if (times) return Number(times[1]!.replace(/,/g, ''));
  if (/\s{2,}times?\b/.test(text)) return null;
  const first = text.match(/\d[\d,]*(?!\d|,\d|st|nd|rd|th)/);
  return first ? Number(first[0].replace(/,/g, '')) : 1;
}

/**
 * Codex's texts lose names the game inserts by reference ("Use Valkyrie's  skill",
 * "Enter 's space"). Show the gap as "…" instead of a confusing double space.
 */
export function tidy(text: string): string {
  return text
    .replace(/\s{2,}/g, ' … ')
    .replace(/(^|\s)'s\b/g, '$1…\'s')
    .trim();
}

/** Achievement points by grade (normal, uncommon, rare). Legacy achievements give none. */
const POINTS = [20, 30, 50];
export function points(grade: number | null | undefined, category: string | undefined): number {
  return category === 'Legacy' || grade == null ? 0 : (POINTS[grade] ?? 0);
}

/** The game's achievement ranks: name, colour, and the points each takes (as seen in game). */
export const RANKS = [
  { name: 'Seeing is Believing', color: '#d9dbe0', size: 15000 },
  { name: 'Master of Knowledge', color: '#8fd14f', size: 15000 },
  { name: "Seeker's Path", color: '#3fa9f5', size: 10000 },
  { name: 'All There Is', color: '#c45ae6', size: 10000 },
  { name: 'All-Seeing Eye', color: '#f0962e', size: 10000 }
];

/** The rank being worked on (1-based) and the points into it; past the last rank it stays full. */
export function rank(total: number): { rank: number; into: number; size: number; name: string; color: string } {
  let left = total;
  let r = 0;
  for (const { size, name, color } of RANKS) {
    r++;
    if (left < size || r === RANKS.length) return { rank: r, into: Math.min(left, size), size, name, color };
    left -= size;
  }
  throw new Error('no ranks');
}
