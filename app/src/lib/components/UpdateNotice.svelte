<!-- "jmac <ver> is available" (ARCHITECTURE §24): the version, its date and notes, "Open
     Download Page" (the browser; jmac never downloads a release itself) and "Later". -->
<script lang="ts">
  import type { ReleaseInfo } from '#lib/bindings.ts';
  import { fmt, strings } from '#lib/strings/index.ts';

  let {
    release,
    onopen,
    onlater
  }: { release: ReleaseInfo; onopen: () => void; onlater?: () => void } = $props();

  const t = strings.update;
</script>

<div class="update" role="status" data-testid="update-notice" data-version={release.version}>
  <div class="text">
    <strong data-testid="update-title">{fmt(t.available, { version: release.version })}</strong>
    <span class="date">{fmt(t.published, { date: release.published })}</span>
    {#if release.notes}<p class="notes" data-testid="update-notes">{release.notes}</p>{/if}
  </div>
  <div class="actions">
    {#if onlater}<button data-testid="update-later" onclick={onlater}>{t.later}</button>{/if}
    <button class="primary" data-testid="update-open" onclick={onopen}>{t.open}</button>
  </div>
</div>

<style>
  .update {
    display: flex;
    gap: 1rem;
    align-items: center;
    padding: 0.75rem 1rem;
    border-radius: 10px;
    background: var(--chip-bg);
  }
  .text {
    flex: 1;
    min-width: 0;
  }
  .date {
    margin-left: 0.5rem;
    color: var(--text-2);
  }
  .notes {
    margin: 0.3rem 0 0;
    color: var(--text-2);
    max-height: 4.2em;
    overflow: hidden;
    white-space: pre-line;
  }
  .actions {
    display: flex;
    gap: 0.5rem;
  }
</style>
