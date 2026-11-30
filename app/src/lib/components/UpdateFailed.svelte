<!-- "Couldn't check for updates." (WP-4.5.2, G32): why, in plain words, and Try Again, which
     checks for updates again. /settings (Check Now) and /welcome (Check for Updates) show it. -->
<script lang="ts">
  import type { IpcError } from '#lib/bindings.ts';
  import { strings } from '#lib/strings/index.ts';

  let { error, busy = false, onretry }: { error: IpcError; busy?: boolean; onretry: () => void } = $props();
  const r = strings.recovery.update;
  let reason = $derived(error.kind === 'notFound' ? r.notFound : error.kind === 'network' || error.kind === 'timeout' ? r.network : r.other);
</script>

<div class="error-notice" role="alert" data-testid="update-failed" data-kind={error.kind}>
  <strong>{r.failed}</strong>
  <span class="grow">{reason}</span>
  <button disabled={busy} onclick={onretry}>{r.retry}</button>
</div>

<style>
  .error-notice {
    display: flex;
    gap: 0.75rem;
    align-items: center;
    flex-wrap: wrap;
    padding: 0.75rem 1rem;
    border-radius: 8px;
    background: var(--warn-bg);
  }
</style>
