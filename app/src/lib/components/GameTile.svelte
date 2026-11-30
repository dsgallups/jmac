<!-- One library tile (ARCHITECTURE §16.2 `/library`): the portrait art over `wtm://art/…`, the
     title, and state chips (the live Play phase while something happens, else the game's state;
     the anti-cheat, "Needs <launcher>" and stale-rating badges; the rating; the renderer the next
     launch starts with; Steam, Mac and Linux badges, or the Mac app that plays it).
     Focusable; Return plays an installed game, Space or a click opens its page (§16.1 "Keys").
     No Wine vocabulary on this surface (§16.1). -->
<script lang="ts">
  import type { GameSummary } from '#lib/bindings.ts';
  import { tileBadges } from '#lib/gamefacts.ts';
  import { busy, type PlayPhase } from '#lib/play.ts';
  import { phaseLabel } from '#lib/playcontrol.svelte.ts';
  import { rendererLabel } from '#lib/renderer.ts';
  import { strings } from '#lib/strings/index.ts';
  import ArtImage from './ArtImage.svelte';

  let {
    game,
    phase = null,
    artRev = 0,
    onplay,
    ondetails,
    onwarm
  }: {
    game: GameSummary;
    /** The live Play phase (`play.ts`), when the library knows it. */
    phase?: PlayPhase | null;
    artRev?: number;
    onplay?: (g: GameSummary) => void;
    ondetails?: (g: GameSummary) => void;
    /** Focus or hover: a speculative warm may start (§11.5). */
    onwarm?: (g: GameSummary) => void;
  } = $props();

  let playable = $derived(phase ? phase.kind === 'play' : game.state === 'installed');
  let live = $derived(phase && busy(phase) ? (phase.kind === 'running' ? strings.play.running : phaseLabel(phase)) : null);
  let badges = $derived(tileBadges(game));
  let handedOff = $derived(!!game.handler?.available);

  function onkeydown(e: KeyboardEvent) {
    if (e.metaKey || e.altKey || e.ctrlKey) return;
    if (e.key === 'Enter' && playable && onplay) {
      e.preventDefault();
      onplay(game);
    } else if ((e.key === ' ' || e.key === 'Spacebar') && ondetails) {
      e.preventDefault();
      ondetails(game);
    }
  }
</script>

<div
  class="tile"
  role="button"
  tabindex="0"
  aria-label={game.title}
  title={strings.library.tileHint}
  data-testid="game-tile"
  data-game={game.id}
  data-state={game.state}
  data-phase={phase?.kind ?? ''}
  {onkeydown}
  onclick={() => ondetails?.(game)}
  onfocus={() => onwarm?.(game)}
  onpointerenter={() => onwarm?.(game)}
>
  <ArtImage game={game.id} title={game.title} kind="capsule" rev={artRev} />
  <h2>{game.title}</h2>
  <ul class="chips">
    {#if live}
      <li class="chip live" data-testid="tile-phase">{live}</li>
    {:else}
      <li class="chip state-{game.state}" data-testid="tile-state">{strings.library.state[game.state]}</li>
    {/if}
    {#each badges as b (b.id)}
      <li class="chip" class:warn={b.warn} data-testid="tile-badge" data-badge={b.id}>{b.text}</li>
    {/each}
    <li class="chip">{strings.library.rating[game.rating]}</li>
    {#if game.renderer && game.state !== 'notInstalled'}<li class="chip" data-testid="tile-renderer">{rendererLabel(game.renderer)}</li>{/if}
    {#if game.updateAvailable}<li class="chip" data-testid="tile-update">{strings.library.updateAvailable}</li>{/if}
    {#if game.needsSteamClient}<li class="chip">{strings.library.steamClient}</li>{/if}
    {#if game.macNative && !handedOff}<li class="chip">{strings.library.macNative}</li>{/if}
    {#if game.linuxOnly && !handedOff}<li class="chip">{strings.library.linuxOnly}</li>{/if}
  </ul>
</div>

<style>
  .tile {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    border-radius: 10px;
    outline: none;
    cursor: default;
    min-width: 0;
  }
  .tile :global(.art) {
    aspect-ratio: 2 / 3;
    border-radius: 8px;
    box-shadow: 0 1px 3px rgb(0 0 0 / 0.18);
  }
  .tile:focus-visible :global(.art),
  .tile:focus :global(.art) {
    box-shadow: 0 0 0 3px var(--accent);
  }
  h2 {
    font-size: 0.95rem;
    font-weight: 600;
    margin: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem;
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 2.6rem;
    overflow: hidden;
  }
  .chip {
    font-size: 0.72rem;
    padding: 0.05rem 0.45rem;
    border-radius: 999px;
    background: var(--chip-bg);
    color: var(--text-2);
    white-space: nowrap;
  }
  .live {
    color: var(--accent);
  }
  .chip.warn {
    color: var(--warn);
  }
  .state-installed,
  .state-running {
    color: var(--ok);
  }
  .state-needsAttention,
  .state-unavailable {
    color: var(--warn);
  }
</style>
