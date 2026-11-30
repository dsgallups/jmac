<!-- One job as the core reports it (/downloads, /welcome): its title (in its finished wording once
     done), status, step in plain words (while it runs or where it was interrupted), progress, the
     error's catalog copy, and the actions its state allows. The core's label, with its ids and
     paths, is never shown (contract-changes "M4.5: polish" item 1). -->
<script lang="ts">
  import type { AppInfo } from '#lib/bindings.ts';
  import { jobStatusText, jobTitle, jobWhere } from '#lib/downloads.ts';
  import { bytes, percent } from '#lib/format.ts';
  import { jobPercent, type JobUi } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let {
    job,
    info = null,
    route = '/downloads',
    oncancel,
    onresume,
    onpause,
    note = null,
    showError = true
  }: {
    job: JobUi;
    info?: AppInfo | null;
    route?: string;
    oncancel?: () => void;
    onresume?: () => void;
    /** Present only for a job the core can pause (`PAUSABLE_KINDS`). */
    onpause?: () => void;
    /** A line under the progress ("a few small test windows will flash"). */
    note?: string | null;
    /** Off when the page shows the error as a failure path instead. */
    showError?: boolean;
  } = $props();

  let pct = $derived(jobPercent(job));
  let active = $derived(job.status === 'running' || job.status === 'queued');
  let amount = $derived(
    job.unit === 'bytes' && job.total !== null && active
      ? fmt(strings.downloads.amount, { done: bytes(job.done), total: bytes(job.total) })
      : null
  );
  // Where the job is: while it runs, or where an interrupted one stopped. A job that ended has no
  // current step ("Step 3 of 4 · first client start" under a Done job, block 7 of the M3 sitting).
  let detail = $derived(
    active || job.status === 'interrupted'
      ? [job.of > 1 ? fmt(strings.downloads.step, { step: job.step, of: job.of }) : null, jobWhere(job) || null, amount]
          .filter((x) => x)
          .join(' · ')
      : ''
  );
  let error = $derived(job.error ? { ...job.error, notImplemented: false } : null);
  // A Done row says what was done ("Installed the game engine"), not "Installing…".
  let title = $derived(jobTitle(job));
</script>

<li class="job" data-testid="job-row" data-job={job.id} data-status={job.status} data-kind={job.kind} data-held={job.held || undefined}>
  <div class="line">
    <strong class="label" data-testid="job-title">{title}</strong>
    <span class="status" data-testid="job-status">{jobStatusText(job)}{#if active && pct !== null}&nbsp;· {pct}%{/if}</span>
  </div>
  {#if active || job.status === 'succeeded'}
    <progress max="100" value={pct ?? undefined} aria-label={title}></progress>
  {:else if job.status === 'interrupted' && job.total}
    <progress max="100" value={percent(job.done, job.total) ?? undefined} aria-label={title}></progress>
  {/if}
  <div class="line">
    <span class="detail">{detail}</span>
    <span class="actions">
      {#if active && onpause}
        <button data-testid="job-pause" onclick={onpause}>{strings.downloads.pause}</button>
      {/if}
      {#if (active || job.status === 'interrupted') && oncancel}
        <button data-testid="job-cancel" onclick={oncancel}>{strings.downloads.cancel}</button>
      {/if}
      {#if job.status === 'interrupted' && onresume}
        <button class="primary" data-testid="job-resume" onclick={onresume}>{strings.downloads.resume}</button>
      {/if}
    </span>
  </div>
  {#if note && active}
    <p class="note" data-testid="job-note">{note}</p>
  {/if}
  {#if showError && error && (job.status === 'failed' || job.status === 'interrupted')}
    <ErrorNotice {error} {info} {route} />
  {/if}
</li>

<style>
  .job {
    display: grid;
    gap: 0.35rem;
    padding: 0.6rem 0.8rem;
    border: 1px solid var(--line);
    border-radius: 8px;
    list-style: none;
  }
  .line {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
    min-height: 1.6rem;
  }
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .status,
  .detail {
    color: var(--text-2);
    white-space: nowrap;
  }
  .detail {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .actions {
    display: flex;
    gap: 0.4rem;
  }
  progress {
    width: 100%;
  }
  .note {
    margin: 0;
    color: var(--text-2);
  }
</style>
