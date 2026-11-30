// Game art over the `wtm://art/<game>/<kind>` scheme (ARCHITECTURE §16.4 "Art"; served by
// app/src-tauri/src/art.rs from the art cache, or generated for FakeCore). The page never sees a
// path, only these URLs; the CSP's img-src allows `wtm:`.
import type { GameId } from '#lib/bindings.ts';

/** Steam's library assets: the portrait tile, the header, the page's banner, the logo, the icon. */
export type ArtKind = 'capsule' | 'header' | 'hero' | 'logo' | 'icon';

export const ART_KINDS: readonly ArtKind[] = ['capsule', 'header', 'hero', 'logo', 'icon'];

/**
 * The URL of one picture. `rev` is the core's art revision (`UiState.artRev`, bumped on
 * `LibraryEvent::ArtReady`): a new value makes the WebView fetch the picture again.
 */
export function artUrl(game: GameId, kind: ArtKind, rev = 0): string {
  const q = rev > 0 ? `?v=${rev}` : '';
  return `wtm://art/${encodeURIComponent(game)}/${kind}${q}`;
}

/** A placeholder's hue, stable per game (the art failed to load or does not exist yet). */
export function placeholderHue(game: GameId): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < game.length; i++) {
    h ^= game.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h % 360;
}

/** One or two capital letters for a placeholder ("Red Eclipse 2" → "RE"). */
export function initials(title: string): string {
  const words = title.split(/\s+/).filter((w) => /[\p{L}\p{N}]/u.test(w));
  const letters = words.slice(0, 2).map((w) => [...w.replace(/[^\p{L}\p{N}]/gu, '')][0] ?? '');
  return letters.join('').toUpperCase() || '?';
}
