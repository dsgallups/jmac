<!-- One picture of a game over `wtm://art/<game>/<kind>` (ARCHITECTURE §16.4), with a placeholder
     (initials on a colour from the game id) while it loads or when there is none: the real core
     answers 404 until the art cache has the picture, and `LibraryEvent::ArtReady` bumps `rev`. -->
<script lang="ts">
  import type { GameId } from '#lib/bindings.ts';
  import { cssVars } from '#lib/actions.ts';
  import { artUrl, initials, placeholderHue, type ArtKind } from '#lib/art.ts';
  import { fmt, strings } from '#lib/strings/index.ts';

  let {
    game,
    title,
    kind,
    rev = 0,
    decorative = false
  }: { game: GameId; title: string; kind: ArtKind; rev?: number; decorative?: boolean } = $props();

  let src = $derived(artUrl(game, kind, rev));
  // Which URL loaded or failed: a new URL (another game, or new art) starts over by itself.
  let loadedFor = $state<string | null>(null);
  let failedFor = $state<string | null>(null);
  let artState = $derived<'loading' | 'loaded' | 'missing'>(failedFor === src ? 'missing' : loadedFor === src ? 'loaded' : 'loading');

  const srcOf = (e: Event) => (e.currentTarget as HTMLImageElement).getAttribute('src');
</script>

<div
  class="art kind-{kind}"
  class:loaded={artState === 'loaded'}
  use:cssVars={{ '--hue': String(placeholderHue(game)) }}
  data-testid="art"
  data-kind={kind}
  data-state={artState}
>
  {#if artState !== 'missing'}
    <img
      {src}
      alt={decorative ? '' : fmt(strings.library.artAlt, { title })}
      draggable="false"
      onload={(e) => (loadedFor = srcOf(e))}
      onerror={(e) => (failedFor = srcOf(e))}
    />
  {/if}
  {#if artState !== 'loaded' && kind !== 'logo'}
    <span class="initials" aria-hidden="true">{initials(title)}</span>
  {/if}
</div>

<style>
  .art {
    position: relative;
    overflow: hidden;
    background: linear-gradient(135deg, hsl(var(--hue) 45% 42%), hsl(calc(var(--hue) + 50) 50% 22%));
  }
  .kind-logo {
    background: none;
  }
  .art.loaded {
    background: var(--tile-bg);
  }
  img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    opacity: 0;
    transition: opacity 0.15s ease-out;
  }
  .kind-logo img {
    object-fit: contain;
  }
  .loaded img {
    opacity: 1;
  }
  .initials {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    font-size: 2.2rem;
    font-weight: 700;
    color: rgb(255 255 255 / 0.85);
    letter-spacing: 0.02em;
  }
</style>
