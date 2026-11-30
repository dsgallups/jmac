<!-- One failure path (ARCHITECTURE §16.2): catalog copy and exactly one action. `/welcome` uses the
     onboarding copy; `/downloads` passes its own for a job's failure (`copy`). -->
<script lang="ts">
  import { bytes } from '#lib/format.ts';
  import { failureCopy, fmt, type Copy } from '#lib/strings/index.ts';
  import type { Failure } from '#lib/welcome.ts';

  let {
    failure,
    busy = false,
    copy: override = null,
    onaction
  }: { failure: Failure; busy?: boolean; copy?: Copy | null; onaction: () => void } = $props();

  let copy = $derived(override ?? failureCopy[failure.kind]);
  let body = $derived(fmt(copy.body, { required: bytes(failure.required), available: bytes(failure.available) }));
</script>

<div class="failure" role="alert" data-testid="failure" data-kind={failure.kind}>
  <div class="text">
    <strong data-testid="failure-title">{copy.title}</strong>
    <p data-testid="failure-body">{body}</p>
    {#if failure.detail}<p class="detail">{failure.detail}</p>{/if}
  </div>
  <button class="primary" data-testid="failure-action" disabled={busy} onclick={onaction}>{copy.action}</button>
</div>

<style>
  .failure {
    display: flex;
    gap: 1rem;
    align-items: center;
    padding: 0.85rem 1rem;
    border-radius: 10px;
    background: var(--warn-bg);
  }
  .text {
    flex: 1;
  }
  p {
    margin: 0.25rem 0 0;
    color: var(--text-2);
    line-height: 1.4;
  }
  .detail {
    font-size: 0.85em;
  }
</style>
