// URLs of the app's own pages.
import type { GameId } from '#lib/bindings.ts';

/** `/game/steam%3A588430`: a game's page (the id is one path segment). */
export function gameHref(id: GameId): string {
  return `/game/${encodeURIComponent(id)}`;
}
