// What the M4 game page and tiles say about a game besides Play (ARCHITECTURE §16.2, M4 contracts
// D2–D4, D7): the launcher it needs, its anti-cheat, the flags that block or warn, the draft fixes
// that change nothing (U4), ProtonDB's summary, the learned winner, and the hand-off of a Mac-native
// or Linux-only title to the Mac app that plays it. Pure functions over the core's DTOs.
import type {
  AttentionView,
  FlagView,
  GameDetail,
  GameSummary,
  HandOffView,
  HandlerKind,
  HandlerView,
  ProtonDbHint
} from '#lib/bindings.ts';
import { rendererLabel } from '#lib/renderer.ts';
import { fmt, strings } from '#lib/strings/index.ts';

const T = strings.game;

/** A `catalog/launchers.toml` id as its name (`ubisoft-connect` → "Ubisoft Connect"). */
export function launcherName(id: string): string {
  const named = (strings.launchers as Record<string, string>)[id];
  if (named) return named;
  return id
    .split(/[-_]/)
    .filter((w) => w !== '')
    .map((w) => w[0]?.toUpperCase() + w.slice(1))
    .join(' ');
}

/** The launcher a game needs: the summary's (D2), else the scan's or a `needs-launcher:` flag. */
export function gameLauncher(g: GameSummary, detail: GameDetail | null = null): string | null {
  const flag = detail?.flags.find((f) => f.startsWith('needs-launcher:'))?.slice('needs-launcher:'.length) || null;
  return g.launcher ?? detail?.scan?.launcher ?? flag;
}

/** The flag that replaces the Play button (`severity = blocks`), if any. */
export function blockingFlag(views: readonly FlagView[] | undefined): FlagView | null {
  return views?.find((v) => v.severity === 'blocks') ?? null;
}

/**
 * Imported fixes that apply nothing until the game is tested with them (U4: umu-protonfixes
 * drafts). WP-4.3 reports one as an `info` flag view from the protonfixes source.
 */
export function isDraftFlag(v: FlagView): boolean {
  return v.flag === 'draft-recipe' || v.source === 'protonfixes' || v.source.startsWith('protonfixes');
}

/** The flag views shown as lines: everything but the blocking one (it replaces Play). */
export function listedFlags(views: readonly FlagView[] | undefined): FlagView[] {
  return (views ?? []).filter((v) => v.severity !== 'blocks');
}

/** A rating word for ProtonDB's tiers. */
const tier = (r: ProtonDbHint['tier']) => strings.library.rating[r];

/** ProtonDB's summary as lines: the headline, then what else the hint carries. Never a promise. */
export function protondbLines(h: ProtonDbHint): { headline: string; details: string[]; source: string } {
  const headline = h.pending ? fmt(T.protondbPending, { reports: h.reports }) : fmt(T.protondb, { tier: tier(h.tier), reports: h.reports });
  const details: string[] = [];
  if (h.trendingTier && h.trendingTier !== h.tier) details.push(fmt(T.protondbTrending, { tier: tier(h.trendingTier) }));
  if (h.bestTier && h.bestTier !== h.tier) details.push(fmt(T.protondbBest, { tier: tier(h.bestTier) }));
  if (h.oobRateMilli !== null && h.oobRateMilli !== undefined) {
    details.push(fmt(T.protondbOob, { percent: Math.round(h.oobRateMilli / 10) }));
  }
  if (h.confidence) details.push(fmt(T.protondbConfidence, { confidence: h.confidence }));
  const source =
    h.source === 'live'
      ? fmt(T.protondbLive, { date: (h.fetchedAt ?? '').slice(0, 10) })
      : fmt(T.protondbSidecar, { snapshot: h.snapshot });
  return { headline, details, source };
}

/** "Learned on this Mac: Vulkan: DXVK works best here." */
export function learnedLine(d: GameDetail): string | null {
  return d.learned ? fmt(T.learned, { renderer: rendererLabel(d.learned.renderer) }) : null;
}

/** The hand-off button's label for a Mac-native or Linux-only title (D2, D7). */
export function handOffLabel(h: HandlerView): string {
  if (h.kind === 'steamac') return h.available ? T.handOff.steamac : T.handOff.getSteamac;
  return h.available ? T.handOff.nativeSteam : T.handOff.getNativeSteam;
}

/** The line under the hand-off button. */
export function handOffHint(h: HandlerView): string {
  if (h.kind === 'steamac') return h.available ? T.handOff.linux : T.handOff.linuxMissing;
  return T.handOff.mac;
}

export function handlerApp(k: HandlerKind): string {
  return T.handOff.apps[k];
}

/** What the core did after "Open in steamac" / "Play in Steam". */
export function handOffDone(v: HandOffView): string {
  return fmt(T.handOff.done[v.action], { app: handlerApp(v.handler) });
}

/** The tile badges of D2, in the order they show. */
export type Badge = { id: 'anticheat' | 'launcher' | 'stale' | 'handler'; text: string; warn: boolean };

export function tileBadges(g: GameSummary): Badge[] {
  const out: Badge[] = [];
  const B = strings.library.badges;
  if (g.anticheatSupport === 'notSupported') out.push({ id: 'anticheat', text: B.anticheatBlocked, warn: true });
  else if (g.anticheatSupport === 'wineProton') out.push({ id: 'anticheat', text: B.anticheatOk, warn: false });
  if (g.launcher) out.push({ id: 'launcher', text: fmt(B.launcher, { name: launcherName(g.launcher) }), warn: true });
  if (g.stale) out.push({ id: 'stale', text: B.stale, warn: false });
  if (g.handler?.available) out.push({ id: 'handler', text: g.handler.kind === 'steamac' ? B.steamac : B.nativeSteam, warn: false });
  return out;
}

/** "Copy Details" of a game that needs attention: plain text for a report. */
export function attentionText(title: string, a: AttentionView, outcome: (kind: string) => string): string {
  const lines = [`${title}: ${T.attention.title}`];
  for (const at of a.attempts) lines.push(`- ${rendererLabel(at.renderer)} (${at.renderer}): ${outcome(at.outcome.kind)} at ${at.at}`);
  for (const r of a.rejections) lines.push(`- ${T.attention.skipped}: ${r}`);
  return lines.join('\n');
}
