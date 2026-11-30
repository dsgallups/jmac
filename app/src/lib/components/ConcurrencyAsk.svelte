<!-- "Stop X and start Y?" (ARCHITECTURE §7.5 "Concurrency"): a Play beyond Settings' "max GUI
     sessions" raises this instead of an error. In the window, not a native alert: Cancel leaves
     everything as it is, and the stop is the same ladder as the Stop button. -->
<script lang="ts">
  import { core } from '#lib/core.svelte.ts';
  import { playControl } from '#lib/playcontrol.svelte.ts';
  import { fmt, strings } from '#lib/strings/index.ts';

  const t = strings.play.concurrencyAsk;
  let ask = $derived(core.ui.concurrency);
  let go = $state<HTMLButtonElement | null>(null);

  $effect(() => {
    if (ask && go) go.focus();
  });

  function onkeydown(e: KeyboardEvent) {
    if (ask && e.key === 'Escape') {
      e.preventDefault();
      playControl.keepRunning();
    }
  }
</script>

<svelte:window {onkeydown} />

{#if ask}
  {@const a = ask}
  <div class="scrim" data-testid="concurrency-ask" data-wanted={a.wanted}>
    <div class="sheet" role="alertdialog" aria-modal="true" aria-labelledby="concurrency-title" aria-describedby="concurrency-body">
      <h2 id="concurrency-title">{fmt(t.title, { running: a.runningTitles.join(', '), wanted: a.wantedTitle })}</h2>
      <p id="concurrency-body">{t.body}</p>
      <div class="actions">
        <button data-testid="concurrency-cancel" onclick={() => playControl.keepRunning()}>{t.cancel}</button>
        <button class="primary" data-testid="concurrency-go" bind:this={go} disabled={a.wanted === null} onclick={() => void playControl.stopAndStart(a)}>{t.action}</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: grid;
    place-items: start center;
    padding-top: 18vh;
    background: rgb(0 0 0 / 0.25);
  }
  .sheet {
    width: min(26rem, 90vw);
    padding: 1.1rem 1.25rem;
    border-radius: 12px;
    background: var(--content-bg);
    box-shadow: 0 12px 40px rgb(0 0 0 / 0.3);
  }
  h2 {
    margin: 0 0 0.4rem;
    font-size: 1.05rem;
  }
  p {
    margin: 0 0 0.9rem;
    color: var(--text-2);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
  }
</style>
