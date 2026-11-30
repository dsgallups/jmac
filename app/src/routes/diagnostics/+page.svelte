<!-- /diagnostics (ARCHITECTURE §16.2; MILESTONES WP-4.8 task 2): the system check (doctor), the
     graphics checks on this macOS build and engine set (`canary_reports`), the sessions the core
     reports with how each ended, its graphics, its frame-time chart (`session_frames`, SVG
     attributes only) and its live log, "Create diagnostics bundle", the graphics check, and the
     Rosetta FAQ (research 09 §5).
     WP-4.5.2 (G12): every check that warns or fails shows plain copy and its one action
     (`doctoractions.ts`), never a CLI command; "Stop Leftover Programs" (`doctor_kill_leaks`) and
     "Rebuild Index" (`doctor_reindex`) ask first; "Install Rosetta" asks macOS (`rosetta_install`)
     and checks again when the app is active again, with the Terminal steps as the fallback. -->
<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { page } from '$app/state';
  import {
    commands,
    type CanaryRowView,
    type DoctorReport,
    type FrameSeries,
    type IpcError,
    type JobId,
    type SessionId
  } from '#lib/bindings.ts';
  import { RECHECK_POLL_MS, recheckUntil } from '#lib/activation.ts';
  import { core } from '#lib/core.svelte.ts';
  import { PAGE_OF, doctorFix, type DoctorAction } from '#lib/doctoractions.ts';
  import { plainWords, sentence } from '#lib/errorwords.ts';
  import { artifactName, localDateTime } from '#lib/format.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { isActive, type SessionUi } from '#lib/reduce.ts';
  import { rendererLabel } from '#lib/renderer.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';
  import FrameChart from '#lib/components/FrameChart.svelte';
  import JobRow from '#lib/components/JobRow.svelte';
  import LogTail from '#lib/components/LogTail.svelte';
  import RosettaFaq from '#lib/components/RosettaFaq.svelte';
  import RosettaHelp from '#lib/components/RosettaHelp.svelte';

  const t = strings.diagnostics;
  const r = strings.recovery;
  /** Points asked of `session_frames`: about one per two pixels of the chart. */
  const FRAME_POINTS = 320;

  let report = $state<DoctorReport | null>(null);
  let canaries = $state<CanaryRowView[] | null>(null);
  let error = $state<IpcError | null>(null);
  let started = $state<JobId[]>([]);
  let frames = $state<Record<SessionId, FrameSeries>>({});
  let logOf = $state<SessionId | null>(null);
  /** What the last repair did ("Stopped 2 programs…"). */
  let fixNote = $state<string | null>(null);
  /**
   * Why the core refused a repair, in its own plain words: Stop Leftover Programs while another
   * run holds the Wine lock is `busy`, but the generic busy copy (and its Show Downloads link)
   * would point at the wrong place.
   */
  let refusal = $state<string | null>(null);
  let fixing = $state(false);
  /** "Install Rosetta" was pressed: the Terminal steps show until the check passes. */
  let rosettaHelp = $state(false);
  let stopWatch: (() => void) | null = null;

  async function act(fn: () => Promise<void>) {
    error = null;
    try {
      await fn();
    } catch (e) {
      error = normalizeError(e);
    }
  }

  const doctor = () =>
    act(async () => {
      report = await call(commands.doctor());
      if (!report.checks.some((c) => c.id === 'rosetta' && c.status === 'fail')) {
        rosettaHelp = false;
        stopWatch?.();
        stopWatch = null;
      }
    });

  /**
   * A repair that asks first, then (when it ran) the full check again; a failure stays shown. `run`
   * answers `false` when the core refused it (nothing changed, so no check over the refusal).
   */
  async function repair(prompt: { title: string; message: string; confirm: string }, run: () => Promise<boolean | void>) {
    fixNote = null;
    refusal = null;
    fixing = true;
    let ran = false;
    try {
      await act(async () => {
        if (!(await call(commands.confirmDestructive(prompt)))) return;
        ran = (await run()) !== false;
      });
      if (ran) await doctor();
    } finally {
      fixing = false;
    }
  }
  const stopLeftovers = () =>
    repair({ title: r.diagnostics.stopTitle, message: r.diagnostics.stopBody, confirm: r.diagnostics.stopConfirm }, async () => {
      let done: DoctorReport;
      try {
        done = await call(commands.doctorKillLeaks());
      } catch (e) {
        const err = normalizeError(e);
        // Another run holds the Wine lock: the core says so plainly; anything else is a notice.
        if (err.kind !== 'busy' || !plainWords(err.message)) throw e;
        refusal = sentence(err.message);
        return false;
      }
      const n = done.killed ?? 0;
      fixNote = n > 0 ? fmt(r.diagnostics.stopped, { n }) : r.diagnostics.nothingStopped;
    });
  const rebuildIndex = () =>
    repair({ title: r.diagnostics.rebuildTitle, message: r.diagnostics.rebuildBody, confirm: r.diagnostics.rebuildConfirm }, async () => {
      const done = await call(commands.doctorReindex());
      fixNote = fmt(r.diagnostics.rebuilt, { n: done.reindexed ?? 0 });
    });
  const rosettaPassed = () => !!report && !report.checks.some((c) => c.id === 'rosetta' && c.status === 'fail');
  /**
   * macOS's own Rosetta window; checked again whenever the app is active again (and, after macOS
   * was asked, every few seconds for a few minutes), until it passes, the watch's time is up or
   * the page goes away.
   */
  async function installRosetta() {
    fixNote = null;
    rosettaHelp = true;
    let asked = false;
    try {
      await call(commands.rosettaInstall());
      fixNote = r.rosetta.asked;
      asked = true;
    } catch (e) {
      console.warn('rosetta_install failed; showing the Terminal steps', normalizeError(e));
      fixNote = r.rosetta.noWindow;
    }
    stopWatch?.();
    stopWatch = recheckUntil(
      async () => {
        await doctor();
        return rosettaPassed();
      },
      { pollMs: asked ? RECHECK_POLL_MS : 0 }
    );
  }
  function fix(a: DoctorAction) {
    switch (a) {
      case 'checkAgain':
        return doctor();
      case 'installRosetta':
        return installRosetta();
      case 'stopLeftovers':
        return stopLeftovers();
      case 'rebuildIndex':
        return rebuildIndex();
      case 'graphicsCheck':
        return graphics();
    }
  }
  onDestroy(() => stopWatch?.());
  const loadCanaries = () =>
    act(async () => {
      canaries = await call(commands.canaryReports());
    });
  const bundle = () =>
    act(async () => {
      started = [...started, (await call(commands.diagBundle({ kind: 'all' }))).job];
    });
  const graphics = () =>
    act(async () => {
      started = [
        ...started,
        (await call(commands.canariesRun({ kind: 'matrix', runtime: null, renderer: null, fullscreen: false, full: false }))).job
      ];
    });
  const stop = (id: SessionId) =>
    act(async () => {
      await call(commands.sessionStop(id, 'graceful'));
    });
  const showFrames = (id: SessionId) =>
    act(async () => {
      frames = { ...frames, [id]: await call(commands.sessionFrames(id, FRAME_POINTS)) };
    });

  onMount(() => {
    void doctor();
    void loadCanaries();
  });

  let sessions = $derived(Object.values(core.ui.sessions).reverse());
  /** A job is queued or running: Rebuild Index waits for it (the core refuses it as busy too). */
  let jobRunning = $derived(Object.values(core.ui.jobs).some(isActive));
  let jobs = $derived(started.map((id) => core.ui.jobs[id]).filter((j) => j !== undefined).reverse());
  let checksEnded = $derived(jobs.filter((j) => j.kind === 'runCanaries' && !isActive(j)).length);

  // A graphics check this page started that ended changes the matrix.
  $effect(() => {
    if (checksEnded > 0) void loadCanaries();
  });

  const ms = (milli: number | null) => (milli === null ? '—' : (milli / 1000).toFixed(1));
  const live = (s: SessionUi) => s.state.state === 'running' || s.state.state === 'starting' || s.state.state === 'waitingWindow';
  const outcome = (s: SessionUi) =>
    s.state.state === 'exited'
      ? fmt(t.ended, { outcome: (strings.game.outcome as Record<string, string>)[s.state.outcome.kind] ?? s.state.outcome.kind })
      : null;
</script>

<section class="page diagnostics" data-testid="page-diagnostics">
  <h1>{t.title}</h1>
  <p class="intro">{t.intro}</p>
  {#if error}<ErrorNotice {error} info={core.info} route={page.url.pathname} onretry={doctor} />{/if}

  <h2 class="section">{t.checksTitle}</h2>
  <div class="card">
    {#if report}
      <ul class="checks">
        {#each report.checks as c (c.id)}
          {@const f = doctorFix(c)}
          <li data-testid="diag-check" data-id={c.id} data-status={c.status}>
            <span class="chip" class:ok={c.status === 'ok'} class:warn={c.status !== 'ok'}>{c.status}</span>
            {c.message}
            {#if f}
              <div class="fix row" data-testid="diag-fix" data-action={f.action}>
                <span class="hint grow">{f.copy}</span>
                {#if PAGE_OF[f.action]}
                  <a class="button" href={PAGE_OF[f.action]} data-testid="diag-fix-action">{r.actions[f.action as keyof typeof r.actions]}</a>
                {:else if f.action !== 'none'}
                  <button data-testid="diag-fix-action" disabled={fixing || (f.action === 'rebuildIndex' && jobRunning)} onclick={() => fix(f.action)}>{r.actions[f.action as keyof typeof r.actions]}</button>
                {/if}
              </div>
            {/if}
          </li>
        {/each}
      </ul>
      <p class="hint">{fmt(t.leaks, { n: report.leaks.length })} · {fmt(t.staging, { n: report.stagingLeftovers })}</p>
    {/if}
    <div class="row">
      <button onclick={doctor}>{t.runDoctor}</button>
      <button data-testid="diag-stop-leftovers" disabled={fixing} onclick={stopLeftovers}>{r.diagnostics.stopLeftovers}</button>
      <button data-testid="diag-rebuild" disabled={fixing || jobRunning} title={jobRunning ? r.diagnostics.rebuildWait : undefined} onclick={rebuildIndex}>{r.diagnostics.rebuild}</button>
    </div>
    {#if fixNote}<p class="hint" role="status" data-testid="diag-fix-note">{fixNote}</p>{/if}
    {#if refusal}<p class="refusal" role="alert" data-testid="diag-fix-refused">{refusal}</p>{/if}
    {#if rosettaHelp}<RosettaHelp busy={fixing} oncheck={() => void doctor()} />{/if}
  </div>

  <h2 class="section">{t.canaryTitle}</h2>
  {#if canaries && canaries.length > 0}
    <table class="matrix card" data-testid="canary-matrix">
      <thead>
        <tr>
          <th>{t.canaryHead.case}</th>
          <th>{t.canaryHead.renderer}</th>
          <th>{t.canaryHead.runtime}</th>
          <th>{t.canaryHead.verdict}</th>
          <th>{t.canaryHead.at}</th>
        </tr>
      </thead>
      <tbody>
        {#each canaries as r, i (i)}
          <tr data-testid="canary-row" data-case={r.case} data-verdict={r.verdict}>
            <td>{r.case}</td>
            <td>{r.renderer ? rendererLabel(r.renderer) : '—'}</td>
            <td>{artifactName(r.runtime)}</td>
            <td class:ok={r.verdict === 'pass'} class:warn-text={r.verdict === 'fail'}>{t.verdict[r.verdict]}</td>
            <td class="hint">{localDateTime(r.at)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else if canaries}
    <p class="hint" data-testid="canary-empty">{t.canaryEmpty}</p>
  {/if}

  <h2 class="section">{t.sessionsTitle}</h2>
  {#if sessions.length === 0}
    <p class="hint" data-testid="no-sessions">{t.noSessions}</p>
  {:else}
    <ul class="list">
      {#each sessions as s (s.id)}
        {@const ended = outcome(s)}
        {@const series = frames[s.id]}
        <li class="card session" data-testid="diag-session" data-session={s.id} data-state={s.state.state}>
          <div class="row">
            <strong class="grow">{s.title || s.id}</strong>
            <span class="chip">{t.session[s.state.state]}</span>
            {#if s.p50Milli !== null}<span class="hint">{fmt(t.frames, { p50: ms(s.p50Milli), p99: ms(s.p99Milli) })}</span>{/if}
            <button data-testid="diag-frames" onclick={() => showFrames(s.id)}>{t.framesShow}</button>
            <button data-testid="diag-log" aria-pressed={logOf === s.id} onclick={() => (logOf = logOf === s.id ? null : s.id)}>{t.log}</button>
            {#if live(s)}
              <button onclick={() => stop(s.id)}>{t.stop}</button>
            {/if}
          </div>
          {#if ended || s.fallback}
            <p class="hint small" data-testid="diag-outcome">
              {ended ?? ''}{#if s.fallback}{ended ? ' · ' : ''}{fmt(strings.game.fallback, {
                  from: rendererLabel(s.fallback.from),
                  to: rendererLabel(s.fallback.to)
                })}{/if}
            </p>
          {/if}
          {#if series}
            <FrameChart {series} label={fmt(t.framesTitle, { title: s.title || s.id })} />
          {/if}
          {#if logOf === s.id}<LogTail session={s.id} open />{/if}
        </li>
      {/each}
    </ul>
  {/if}

  <h2 class="section">{t.bundle}</h2>
  <p class="hint">{t.bundleHint}</p>
  <div class="row">
    <button data-testid="diag-bundle" disabled={jobs.some((j) => isActive(j))} onclick={bundle}>{t.bundle}</button>
    <button data-testid="diag-graphics" disabled={jobs.some((j) => isActive(j))} onclick={graphics}>{t.graphics}</button>
  </div>
  {#if jobs.length > 0}
    <ul class="list jobs">
      {#each jobs as job (job.id)}<JobRow {job} info={core.info} route={page.url.pathname} />{/each}
    </ul>
  {/if}

  <h2 class="section">{t.rosetta}</h2>
  <div class="card"><RosettaFaq /></div>
</section>

<style>
  .checks {
    list-style: none;
    margin: 0 0 0.5rem;
    padding: 0;
    display: grid;
    gap: 0.25rem;
  }
  .jobs {
    margin-top: 0.75rem;
  }
  .refusal {
    padding: 0.5rem 0.75rem;
    border-radius: 8px;
    background: var(--warn-bg);
  }
  .fix {
    margin: 0.15rem 0 0.35rem 0.5rem;
    gap: 0.5rem;
    font-size: 0.9em;
  }
  .button {
    padding: 0.25rem 0.75rem;
    border-radius: 6px;
    background: var(--chip-bg);
    color: var(--text);
    text-decoration: none;
  }
  .matrix {
    width: 100%;
    border-collapse: collapse;
  }
  .matrix th {
    text-align: left;
    font-weight: 500;
    color: var(--text-2);
  }
  .matrix td,
  .matrix th {
    padding: 0.2rem 0.5rem 0.2rem 0;
    border-bottom: 1px solid var(--line);
  }
  .ok {
    color: var(--ok);
  }
  .warn-text {
    color: var(--warn);
  }
  .session {
    display: grid;
    gap: 0.3rem;
  }
  .small {
    margin: 0;
    font-size: 0.85em;
  }
</style>
