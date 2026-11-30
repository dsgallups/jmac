// Speculative warm (ARCHITECTURE §11.5): when the user selects an installed game (a tile gets focus
// or the pointer, or its page opens), the core may start its server early so the next Play starts
// fast. Only when Settings ▸ "Get a game ready when you select it" is on, at most once a minute per
// game, and never in the way: every failure is ignored (Play works the same, only slower).
//
// Not for a game that needs the Windows Steam app while that app is known to wait for the user's
// sign-in: the warm would start it without its window, Valve's sign-in window would show anyway and
// the start would stop it again (2026-11-29: "the login page briefly appears and then disappears").
// Play is not held back by this, and neither is the next warm once the app is signed in.
import { commands, type GameSummary, type SteamClientState } from '#lib/bindings.ts';

/** How long one warm counts for a game. */
export const WARM_EVERY_MS = 60_000;

export class Warmer {
  /** Off for a run that must not start anything (the `smoke-real` self-test starts no Wine). */
  enabled = true;
  #last = new Map<string, number>();
  #now: () => number;

  constructor(now: () => number = () => Date.now()) {
    this.#now = now;
  }

  /**
   * Warms `game` if it is installed, the setting is on, and it was not warmed recently. `client`
   * is the Windows Steam app's state as the UI knows it (`core.ui.steam?.clientState`): a game that
   * needs that app is not warmed while it waits for the sign-in, and this does not count as a warm.
   */
  async warm(game: GameSummary, client: SteamClientState | null = null): Promise<boolean> {
    if (!this.enabled || game.state !== 'installed') return false;
    if (client === 'needsLogin' && game.needsSteamClient) return false;
    const t = this.#now();
    const last = this.#last.get(game.id);
    if (last !== undefined && t - last < WARM_EVERY_MS) return false;
    this.#last.set(game.id, t);
    try {
      const s = await commands.settingsGet();
      if (s.status !== 'ok' || !s.data.speculativeWarm) return false;
      const r = await commands.gameWarm(game.id);
      return r.status === 'ok';
    } catch {
      return false;
    }
  }
}

export const warmer = new Warmer();
