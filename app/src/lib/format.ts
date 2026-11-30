// Display helpers. Sizes use decimal units, as Finder does (1 GB = 10^9 bytes).

const UNITS = ['bytes', 'KB', 'MB', 'GB', 'TB'] as const;

/** `490 MB`, `1.2 GB`, `812 KB`; `—` when unknown. */
export function bytes(n: number | null | undefined): string {
  if (n === null || n === undefined || !Number.isFinite(n) || n < 0) return '—';
  if (n < 1000) return n === 1 ? '1 byte' : `${Math.round(n)} bytes`;
  let v = n;
  let i = 0;
  while (v >= 1000 && i < UNITS.length - 1) {
    v /= 1000;
    i += 1;
  }
  const digits = v < 10 ? 1 : 0;
  return `${v.toFixed(digits)} ${UNITS[i]}`;
}

/** Whole percent of `done/total`, clamped to 0–100; `null` without a total. */
export function percent(done: number, total: number | null): number | null {
  if (total === null || !(total > 0)) return null;
  return Math.max(0, Math.min(100, Math.floor((done / total) * 100)));
}

/** `1.2 s`, `850 ms`, `2 min 5 s`. */
export function duration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms) || ms < 0) return '—';
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(s < 10 ? 1 : 0)} s`;
  const m = Math.floor(s / 60);
  return `${m} min ${Math.round(s - m * 60)} s`;
}

/** The artifact's name without its family (`renderer/dxmt-0.80` → `dxmt-0.80`). */
export function artifactName(id: string): string {
  const slash = id.indexOf('/');
  return slash >= 0 ? id.slice(slash + 1) : id;
}

/**
 * A time the core sends (RFC 3339, usually UTC: `2026-11-09T10:00:41Z`) as this Mac's local
 * time of day (`11:00`); the text as it came when it does not parse.
 */
export function localTime(at: string): string {
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? at : d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
}

/** Like `localTime`, with the date (`9 Nov 2026, 11:00`). */
export function localDateTime(at: string): string {
  const d = new Date(at);
  return Number.isNaN(d.getTime())
    ? at
    : d.toLocaleString(undefined, { year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
}

/** Like `localTime`, the date only (`9 Nov 2026`). */
export function localDate(at: string): string {
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? at : d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
}
