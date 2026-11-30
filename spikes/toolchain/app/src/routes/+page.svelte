<script lang="ts">
  import { onMount } from 'svelte';
  import { commands, type AppInfo } from '#lib/bindings.ts';
  import { jobs, startJob, cancelJob } from '#lib/jobs.svelte.ts';
  import { runSelftest } from '#lib/selftest.ts';

  let info = $state<AppInfo | null>(null);
  let error = $state('');
  let steps = $state(50);
  let stepMs = $state(40);

  onMount(async () => {
    const r = await commands.appInfo();
    if (r.status === 'ok') info = r.data;
    else error = r.error.message;
    const st = await commands.selftestConfig();
    if (st.status === 'ok' && st.data) await commands.selftestReport(await runSelftest(st.data));
  });

  async function start() {
    error = '';
    try {
      await startJob({ label: 'fake install', steps, stepMs, failAt: null });
    } catch (e) {
      error = String(e);
    }
  }
</script>

<header data-tauri-drag-region style="height: 40px"></header>
<main style="font-family: system-ui; padding: 0 24px">
  <h1>wintomac toolchain spike</h1>
  {#if info}
    <p data-testid="info">app {info.appVersion} · core {info.coreVersion} · tauri {info.tauriVersion}</p>
  {/if}
  <label>steps <input type="number" bind:value={steps} min="0" /></label>
  <label>ms/step <input type="number" bind:value={stepMs} min="0" /></label>
  <button onclick={start}>Start fake job</button>
  {#if error}<p role="alert">{error}</p>{/if}
  <ul>
    {#each Object.values(jobs) as job (job.id)}
      <li data-testid="job">
        #{job.id} {job.label}: <progress max={job.total} value={job.done}></progress>
        {job.done}/{job.total} {job.status} ({job.events} events) {job.message}
        {#if job.status === 'running'}<button onclick={() => cancelJob(job.id)}>Cancel</button>{/if}
      </li>
    {/each}
  </ul>
</main>
