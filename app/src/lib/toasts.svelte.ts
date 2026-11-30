// Toasts (ARCHITECTURE §10.5, §16.2; MILESTONES WP-4.8 task 3): short messages raised by core
// events, shown over the content and dismissed after a while. Today one kind: the self-healing loop
// moved to the next renderer (`fallbackAdvanced`), which says what failed, what runs now, and that
// a renderer that plays well is learned and used first next time. The body names the game: from the
// reduced state when the snapshot named the session, else from the core (`game_get`), because a
// session that came by event carries no title. The core's own sentence (its `reason`) goes under the
// copy. `toastFor` is pure; the store keeps the list and looks the name up.
import { commands, type CoreEvent, type GameId, type SessionId } from '#lib/bindings.ts';
import type { UiState } from '#lib/reduce.ts';
import { rendererLabel } from '#lib/renderer.ts';
import { fmt, strings } from '#lib/strings/index.ts';

export type Toast = {
  id: number;
  kind: 'fallback';
  session: SessionId;
  game: GameId | null;
  title: string;
  body: string;
  /** The core's sentence (`reason`). */
  detail: string;
  /** "Try 2" when the loop numbered the attempt (0-based `attempt` + 1). */
  attempt: string | null;
};

/** How long a toast stays (ms). */
export const TOAST_MS = 9000;
/** Toasts kept at once (the oldest goes first). */
export const MAX_TOASTS = 3;

/** The game's name for a toast whose session has none (a live session's events carry no title). */
export type TitleOf = (game: GameId) => Promise<string | null>;

/** `game_get`'s title for `game`, or `null` if the core cannot answer. */
export const gameTitle: TitleOf = async (game) => {
  const r = await commands.gameGet(game).catch(() => null);
  return r && r.status === 'ok' ? r.data.summary.title : null;
};

/**
 * The toast an event raises, or `null`. Reads the session's title from the reduced state, or `name`
 * when the caller looked it up.
 */
export function toastFor(ev: CoreEvent, ui: UiState, name?: string | null): Omit<Toast, 'id'> | null {
  if (ev.type !== 'session' || ev.kind !== 'fallbackAdvanced') return null;
  const T = strings.toast.fallback;
  const s = ui.sessions[ev.session];
  const to = rendererLabel(ev.to);
  return {
    kind: 'fallback',
    session: ev.session,
    game: s?.game ?? null,
    title: fmt(T.title, { to }),
    body: fmt(T.body, { from: rendererLabel(ev.from), to, title: name || s?.title || T.game }),
    detail: ev.reason,
    attempt: ev.attempt === null || ev.attempt === undefined ? null : fmt(T.attempt, { n: ev.attempt + 1 })
  };
}

export class Toasts {
  items = $state<Toast[]>([]);
  #next = 1;
  #timers = new Map<number, ReturnType<typeof setTimeout>>();
  #titleOf: TitleOf;
  /** Bumped by `clear()`: a lookup started before it shows nothing. */
  #gen = 0;
  /** Deferred toasts show in the order their events came (one lookup at a time). */
  #chain: Promise<void> = Promise.resolve();
  /** Toasts taken but not shown yet (their lookup or an earlier one is pending). */
  #waiting = new Set<number>();
  /** Names the core gave, by game (cleared with `clear()`). */
  #titles = new Map<GameId, string>();

  constructor(titleOf: TitleOf = gameTitle) {
    this.#titleOf = titleOf;
  }

  /**
   * Shows a toast for `ev` if it raises one; returns its id. A session the snapshot did not name (any
   * session started since) gets its game's title from the core first, then shows; toasts still show
   * in the order their events came. The returned id may refer to a toast that is not shown yet;
   * dismissing it then keeps it from showing.
   */
  take(ev: CoreEvent, ui: UiState): number | null {
    const t = toastFor(ev, ui);
    if (!t) return null;
    const game = t.game;
    const named = !!ui.sessions[t.session]?.title;
    const known = game === null ? undefined : this.#titles.get(game);
    const ready = named || game === null ? t : known !== undefined ? (toastFor(ev, ui, known) ?? t) : null;
    if (ready && this.#waiting.size === 0) return this.push(ready);
    const id = this.#next++;
    const gen = this.#gen;
    this.#waiting.add(id);
    this.#chain = this.#chain
      .then(async () => {
        if (ready || game === null) return ready ?? t;
        const name = await this.#titleOf(game).catch(() => null);
        if (name && gen === this.#gen) this.#titles.set(game, name);
        return (name && toastFor(ev, ui, name)) || t;
      })
      .catch(() => t)
      .then((shown) => {
        if (gen === this.#gen && this.#waiting.delete(id)) this.#show(id, shown);
      });
    return id;
  }

  push(t: Omit<Toast, 'id'>): number {
    const id = this.#next++;
    this.#show(id, t);
    return id;
  }

  #show(id: number, t: Omit<Toast, 'id'>): void {
    this.items = [...this.items, { ...t, id }].slice(-MAX_TOASTS);
    this.#timers.set(
      id,
      setTimeout(() => this.dismiss(id), TOAST_MS)
    );
  }

  dismiss(id: number): void {
    this.#waiting.delete(id);
    const timer = this.#timers.get(id);
    if (timer !== undefined) clearTimeout(timer);
    this.#timers.delete(id);
    this.items = this.items.filter((t) => t.id !== id);
  }

  clear(): void {
    this.#gen += 1;
    this.#chain = Promise.resolve();
    this.#waiting.clear();
    this.#titles.clear();
    for (const t of this.#timers.values()) clearTimeout(t);
    this.#timers.clear();
    this.items = [];
  }
}

export const toasts = new Toasts();
