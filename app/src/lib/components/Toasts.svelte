<!-- The toast stack (toasts.svelte.ts): bottom right, over the content, each dismissible; a toast
     about a game links to its page. Polite live region, so VoiceOver reads a new one. -->
<script lang="ts">
  import { gameHref } from '#lib/routes.ts';
  import { strings } from '#lib/strings/index.ts';
  import { toasts as defaultToasts, type Toasts } from '#lib/toasts.svelte.ts';

  let { store = defaultToasts }: { store?: Toasts } = $props();
</script>

<ul class="toasts" aria-live="polite" aria-label={strings.toast.region} data-testid="toasts">
  {#each store.items as t (t.id)}
    <li class="toast card" data-testid="toast" data-kind={t.kind} data-session={t.session}>
      <div class="row">
        <strong class="grow" data-testid="toast-title">
          {#if t.game}<a href={gameHref(t.game)}>{t.title}</a>{:else}{t.title}{/if}
        </strong>
        {#if t.attempt}<span class="chip">{t.attempt}</span>{/if}
        <button data-testid="toast-dismiss" aria-label={strings.toast.dismiss} onclick={() => store.dismiss(t.id)}>✕</button>
      </div>
      <p data-testid="toast-body">{t.body}</p>
      {#if t.detail}<p class="hint" data-testid="toast-detail">{t.detail}</p>{/if}
    </li>
  {/each}
</ul>

<style>
  .toasts {
    position: fixed;
    right: 1rem;
    bottom: 1rem;
    z-index: 40;
    display: grid;
    gap: 0.5rem;
    width: min(24rem, calc(100vw - 2rem));
    margin: 0;
    padding: 0;
    list-style: none;
    pointer-events: none;
  }
  .toast {
    pointer-events: auto;
    display: grid;
    gap: 0.3rem;
    box-shadow: 0 4px 16px rgb(0 0 0 / 0.18);
    background: var(--content-bg);
  }
  .toast p {
    margin: 0;
  }
  a {
    color: inherit;
  }
  button {
    padding: 0 0.4rem;
  }
</style>
