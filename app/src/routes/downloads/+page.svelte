<!-- /downloads (ARCHITECTURE §16.2): every job as the core reports it, grouped: in progress (with
     Cancel), needing attention (Interrupted → Resume; failures with their failure path and its one
     action: Open Storage, Retry or Resume, Check for Updates; other errors with their copy; a
     download paused for a running game reads "Paused while you play" with "Resume now"),
     finished. A graphics check says that small test windows will flash. Pause stops a download
     keeping what it fetched; Resume continues it, also after a restart. -->
<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { commands, type IpcError, type JobId } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { GRAPHICS_CHECK_KINDS, PAUSABLE_KINDS, jobFailurePath, type JobFailurePath } from '#lib/downloads.ts';
  import { call, normalizeError, type CommandResult } from '#lib/ipc.ts';
  import { jobOrigins } from '#lib/joborigins.svelte.ts';
  import { isActive, jobList, type JobUi } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import { updates } from '#lib/update.svelte.ts';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';
  import FailurePanel from '#lib/components/FailurePanel.svelte';
  import JobRow from '#lib/components/JobRow.svelte';

  const t = strings.downloads;
  let error = $state<IpcError | null>(null);
  let message = $state<string | null>(null);
  let busy = $state(false);

  let all = $derived(jobList(core.ui).reverse());
  let groups = $derived([
    { id: 'active', label: t.groups.active, jobs: all.filter(isActive) },
    { id: 'attention', label: t.groups.attention, jobs: all.filter((j) => j.status === 'failed' || j.status === 'interrupted') },
    { id: 'finished', label: t.groups.finished, jobs: all.filter((j) => j.status === 'succeeded' || j.status === 'cancelled') }
  ].filter((g) => g.jobs.length > 0));

  const path = (j: JobUi) => jobFailurePath(j, (id) => jobOrigins.canRestart(id));

  async function run(p: Promise<CommandResult<null>>) {
    error = null;
    try {
      await call(p);
    } catch (e) {
      error = normalizeError(e);
    }
  }
  const cancel = (id: JobId) => run(commands.jobCancel(id));
  const resume = (id: JobId) => run(commands.jobResume(id));
  const pause = (id: JobId) => run(commands.jobPause(id));

  async function act(job: JobUi, p: JobFailurePath) {
    error = null;
    message = null;
    busy = true;
    try {
      switch (p.action) {
        case 'openStorage':
          await goto('/storage');
          return;
        case 'resume':
          await call(commands.jobResume(job.id));
          return;
        case 'restart':
          await jobOrigins.restart(job.id);
          return;
        case 'checkForUpdates': {
          const r = await updates.check();
          // No answer is never "up to date" (WP-4.5.2, G32).
          message = r
            ? fmt(strings.update.available, { version: r.version })
            : updates.error
              ? strings.recovery.update.failed
              : t.upToDate;
          return;
        }
      }
    } catch (e) {
      error = normalizeError(e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="page downloads" data-testid="page-downloads">
  <h1>{t.title}</h1>
  <p class="intro">{t.intro}</p>
  {#if error}<ErrorNotice {error} info={core.info} route={page.url.pathname} />{/if}
  {#if message}<p class="hint" role="status" data-testid="downloads-message">{message}</p>{/if}
  {#if all.length === 0}
    <p class="hint" data-testid="downloads-empty">{t.empty}</p>
  {/if}
  {#each groups as g (g.id)}
    <h2 class="section" data-testid="downloads-group" data-group={g.id}>{g.label}</h2>
    <ul class="list">
      {#each g.jobs as job (job.id)}
        {@const p = path(job)}
        <JobRow
          {job}
          info={core.info}
          route={page.url.pathname}
          oncancel={() => cancel(job.id)}
          onresume={() => resume(job.id)}
          onpause={job.kind && PAUSABLE_KINDS.has(job.kind) ? () => pause(job.id) : undefined}
          note={job.kind && GRAPHICS_CHECK_KINDS.has(job.kind) ? t.graphicsNote : null}
          showError={!p}
        />
        {#if p}
          <li class="path" data-testid="job-failure" data-job={job.id} data-action={p.action} data-held={p.held || undefined}>
            <FailurePanel failure={p.failure} copy={p.copy} {busy} onaction={() => act(job, p)} />
          </li>
        {/if}
      {/each}
    </ul>
  {/each}
</section>

<style>
  .path {
    list-style: none;
    margin-top: -0.3rem;
  }
</style>
