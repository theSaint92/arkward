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

/** The target in an objective line like "Use Black Mist 100 times", if it has one. */
export function target(objective: string): number | null {
  const all = objective.match(/\d[\d,]*/g);
  const last = all?.at(-1);
  return last ? Number(last.replace(/,/g, '')) : null;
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
