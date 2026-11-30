<!-- The first-launch question for a title whose saves are not synced with Steam Cloud (ARCHITECTURE
     §12.3: "The first launch asks before local saves can diverge from Cloud saves"). In the window,
     not a native alert: nothing is destroyed, the user only chooses whether to start. -->
<script lang="ts">
  import { playControl } from '#lib/playcontrol.svelte.ts';
  import { strings } from '#lib/strings/index.ts';

  const t = strings.play.cloudAsk;
  let game = $derived(playControl.ask);
  let playEl = $state<HTMLButtonElement | null>(null);

  $effect(() => {
    if (game && playEl) playEl.focus();
  });

  function onkeydown(e: KeyboardEvent) {
    if (game && e.key === 'Escape') {
      e.preventDefault();
      void playControl.answer(game, false);
    }
  }
</script>

<svelte:window {onkeydown} />

{#if game}
  <div class="scrim" data-testid="cloud-ask" data-game={game.id}>
    <div class="sheet" role="alertdialog" aria-modal="true" aria-labelledby="cloud-ask-title" aria-describedby="cloud-ask-body">
      <h2 id="cloud-ask-title">{t.title}</h2>
      <p id="cloud-ask-body">{t.body}</p>
      <div class="actions">
        <button data-testid="cloud-ask-cancel" onclick={() => game && playControl.answer(game, false)}>{t.cancel}</button>
        <button class="primary" data-testid="cloud-ask-play" bind:this={playEl} onclick={() => game && playControl.answer(game, true)}>{t.action}</button>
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
    margin: 0;
    color: var(--text-2);
    line-height: 1.4;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
    margin-top: 1rem;
  }
</style>
