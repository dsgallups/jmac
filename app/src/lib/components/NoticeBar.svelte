<!-- The newest notices with their catalog copy (strings/en.json "notice"). -->
<script lang="ts">
  import type { Notice } from '#lib/bindings.ts';
  import { noticeCopy, strings } from '#lib/strings/index.ts';

  let { notices, ondismiss }: { notices: Notice[]; ondismiss: (i: number) => void } = $props();
</script>

{#if notices.length > 0}
  <ul class="notices" aria-live="polite">
    {#each notices.slice(-3) as notice, i (i)}
      <li class="notice level-{notice.level}" data-testid="notice" data-code={notice.code}>
        <strong>{noticeCopy[notice.code].title}</strong>
        <span>{noticeCopy[notice.code].body}</span>
        <button onclick={() => ondismiss(notices.length - Math.min(notices.length, 3) + i)}>
          {strings.errorScreen.dismiss}
        </button>
      </li>
    {/each}
  </ul>
{/if}

<style>
  .notices {
    list-style: none;
    margin: 0;
    padding: 0.5rem 1.5rem 0;
    display: grid;
    gap: 0.4rem;
  }
  .notice {
    display: flex;
    gap: 0.75rem;
    align-items: center;
    padding: 0.5rem 0.75rem;
    border-radius: 8px;
    background: var(--chip-bg);
  }
  .level-warning,
  .level-error {
    background: var(--warn-bg);
  }
  span {
    flex: 1;
    color: var(--text-2);
  }
</style>
