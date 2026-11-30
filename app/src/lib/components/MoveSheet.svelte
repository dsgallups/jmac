<!-- The start-up sheet of a translocated copy (ARCHITECTURE §24): "Drag jmac to Applications",
     [Not Now] and, when the original's place is known, [Show in Finder]. jmac never moves itself. -->
<script lang="ts">
  import type { AppLocation } from '#lib/bindings.ts';
  import { strings } from '#lib/strings/index.ts';
  import { move } from '#lib/move.svelte.ts';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';

  let { prompt, route }: { prompt: AppLocation['prompt']; route: string } = $props();

  const t = strings.move;
</script>

{#if prompt.kind === 'dragInFinder'}
  {@const original = prompt.original}
  <div class="sheet" role="dialog" aria-modal="false" data-testid="move-sheet" data-kind={prompt.kind}>
    <strong data-testid="move-title">{t.dragTitle}</strong>
    <p data-testid="move-body">{t.dragBody}</p>
    <div class="actions">
      <button data-testid="move-later" onclick={() => move.later()}>{t.later}</button>
      {#if original}<button class="primary" data-testid="move-reveal" onclick={() => void move.reveal(original)}>{t.dragReveal}</button>{/if}
    </div>
    {#if move.error}<ErrorNotice error={move.error} {route} />{/if}
  </div>
{/if}

<style>
  .sheet {
    margin: 0 0 0.75rem;
    padding: 0.75rem 1rem;
    border-radius: 10px;
    background: var(--chip-bg);
  }
  p {
    margin: 0.3rem 0 0.6rem;
    color: var(--text-2);
  }
  .actions {
    display: flex;
    gap: 0.5rem;
    justify-content: flex-end;
  }
</style>
