<!-- /engines (ARCHITECTURE §16.2): runtimes, renderers (MoltenVK among them), components and
     imports, with state, size, licence and referents; Install / Verify / Repair / Uninstall (with a
     referents preview and a native confirmation); the experimental toggle; the graphics-check
     reports per template; the D3DMetal wizard (MILESTONES WP-4.8 task 2; `D3dMetalWizard`, shared
     with /welcome since M4.5): open Apple's Game Porting Toolkit page (`open_known_page`, a fixed
     URL; jmac never downloads D3DMetal, hard rule 2), look for the disk image in Downloads only
     when asked (G10: macOS may ask for that folder), import it, and the imports with what uses
     each. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { page } from '$app/state';
  import {
    commands,
    type ArtifactId,
    type ArtifactKind,
    type ArtifactView,
    type IpcError,
    type JobId,
    type UninstallPreview
  } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { jobTitle } from '#lib/downloads.ts';
  import { artifactName, bytes, duration } from '#lib/format.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { isActive, jobPercent } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import { isInstalled } from '#lib/welcome.ts';
  import D3dMetalWizard from '#lib/components/D3dMetalWizard.svelte';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';

  const t = strings.engines;
  const w = strings.engines.d3dmetalWizard;
  const KINDS: ArtifactKind[] = ['runtime', 'renderer', 'component', 'imported', 'derived'];

  let list = $state<ArtifactView[] | null>(null);
  let experimental = $state(false);
  let error = $state<IpcError | null>(null);
  /** The job each row started (install, verify, repair, uninstall). */
  let jobs = $state<Record<ArtifactId, JobId>>({});
  let preview = $state<{ id: ArtifactId; data: UninstallPreview } | null>(null);
  let graphicsJob = $state<JobId | null>(null);

  async function load() {
    try {
      const [artifacts, settings] = await Promise.all([call(commands.artifactsList()), call(commands.settingsGet())]);
      list = artifacts;
      experimental = settings.experimentalRenderers;
      error = null;
    } catch (e) {
      error = normalizeError(e);
    }
  }

  $effect(() => {
    void core.ui.artifactsRev;
    untrack(() => void load());
  });

  async function act(fn: () => Promise<void>) {
    error = null;
    try {
      await fn();
    } catch (e) {
      error = normalizeError(e);
    }
  }

  const install = (a: ArtifactView, refetch = false) =>
    act(async () => {
      jobs[a.id] = (await call(commands.artifactInstall(a.id, refetch))).job;
    });

  const verify = (a: ArtifactView) =>
    act(async () => {
      jobs[a.id] = (await call(commands.artifactVerify(a.id))).job;
    });

  const showPreview = (a: ArtifactView) =>
    act(async () => {
      preview = { id: a.id, data: await call(commands.artifactUninstallPreview(a.id)) };
    });

  const uninstall = (a: ArtifactView, p: UninstallPreview) =>
    act(async () => {
      const ok = await call(
        commands.confirmDestructive({
          title: fmt(t.previewTitle, { name: artifactName(a.id) }),
          message: fmt(t.previewBody, { size: bytes(p.total) }),
          confirm: t.confirm
        })
      );
      if (!ok) return;
      preview = null;
      jobs[a.id] = (await call(commands.artifactUninstall(a.id))).job;
    });

  const setExperimental = (on: boolean) =>
    act(async () => {
      await call(commands.experimentalSet(on));
      experimental = on;
    });

  const runCheck = () =>
    act(async () => {
      graphicsJob = (
        await call(commands.canariesRun({ kind: 'matrix', runtime: null, renderer: null, fullscreen: false, full: false }))
      ).job;
    });

  let visible = $derived((list ?? []).filter((a) => experimental || a.tier !== 'experimental'));
  let groups = $derived(KINDS.map((k) => ({ kind: k, items: visible.filter((a) => a.kind === k) })).filter((g) => g.items.length > 0));
  let reports = $derived(Object.values(core.ui.validations));
  let check = $derived(graphicsJob === null ? undefined : core.ui.jobs[graphicsJob]);
  let imports = $derived((list ?? []).filter((a) => a.kind === 'imported'));
</script>

<section class="page engines" data-testid="page-engines">
  <h1>{t.title}</h1>
  <p class="intro">{t.intro}</p>
  {#if error}<ErrorNotice {error} info={core.info} route={page.url.pathname} onretry={load} />{/if}

  <label class="row toggle">
    <input
      type="checkbox"
      data-testid="experimental-toggle"
      checked={experimental}
      onchange={(e) => setExperimental(e.currentTarget.checked)}
    />
    <span>{t.showExperimental}</span>
    <span class="hint">{t.experimentalHint}</span>
  </label>

  {#if list && groups.length === 0}
    <p class="hint">{t.empty}</p>
  {/if}
  {#each groups as group (group.kind)}
    <h2 class="section">{t.groups[group.kind]}</h2>
    <ul class="list">
      {#each group.items as a (a.id)}
        {@const job = jobs[a.id] === undefined ? undefined : core.ui.jobs[jobs[a.id] as JobId]}
        {@const busy = !!job && isActive(job)}
        <li class="card" data-testid="artifact-row" data-id={a.id} data-state={a.state}>
          <div class="row">
            <strong>{artifactName(a.id)}</strong>
            <span class="hint">{a.version}</span>
            <span class="chip" class:ok={isInstalled(a)} class:warn={a.state === 'broken'} data-testid="artifact-state">{t.state[a.state]}</span>
            {#if a.onboarding}<span class="chip">{t.setupItem}</span>{/if}
            {#if a.tier === 'experimental'}<span class="chip warn">{t.experimentalTier}</span>{/if}
            <span class="grow"></span>
            <span class="hint">{bytes(a.size)}</span>
          </div>
          <div class="row hint small">
            <span>{fmt(t.licence, { licence: a.licence })}</span>
            {#if !a.redistributable}<span>· {t.notRedistributable}</span>{/if}
            {#if a.referents > 0}<span>· {fmt(t.usedBy, { n: a.referents })}</span>{/if}
          </div>
          {#if core.ui.integrity[a.id]}
            <p class="warn-text">{fmt(t.integrity, { detail: core.ui.integrity[a.id] ?? '' })}</p>
          {/if}
          {#if busy && job}
            <progress max="100" value={jobPercent(job) ?? undefined} aria-label={jobTitle(job)}></progress>
          {:else if job && job.status === 'failed' && job.error}
            <ErrorNotice error={{ ...job.error, notImplemented: false }} info={core.info} route={page.url.pathname} />
          {/if}
          <div class="row actions">
            {#if a.state === 'available' || a.state === 'userFetched'}
              <button class="primary" data-testid="artifact-install" disabled={busy} onclick={() => install(a)}>{t.install}</button>
            {:else if a.state === 'broken'}
              <button class="primary" data-testid="artifact-repair" disabled={busy} onclick={() => install(a, true)}>{t.repair}</button>
            {/if}
            {#if isInstalled(a)}
              <button data-testid="artifact-verify" disabled={busy} onclick={() => verify(a)}>{t.verify}</button>
            {/if}
            {#if isInstalled(a) || a.state === 'broken'}
              <button data-testid="artifact-uninstall" disabled={busy} onclick={() => showPreview(a)}>{t.uninstall}</button>
            {/if}
          </div>
          {#if preview && preview.id === a.id}
            {@const p = preview.data}
            <div class="preview" data-testid="uninstall-preview">
              <strong>{fmt(t.previewTitle, { name: artifactName(a.id) })}</strong>
              <ul>
                {#each p.items as item, i (i)}
                  <li class:kept={item.keep}>
                    {item.label} <span class="hint">{bytes(item.size)} · {item.keep ? t.previewKept : t.previewRemoved}</span>
                  </li>
                {/each}
              </ul>
              {#if p.blockers.length > 0}
                <p class="warn-text" data-testid="uninstall-blocked">{t.blocked}: {p.blockers.join('; ')}</p>
              {:else}
                <p class="hint">{fmt(t.previewBody, { size: bytes(p.total) })}</p>
              {/if}
              <div class="row">
                <button onclick={() => (preview = null)}>{t.cancel}</button>
                <button class="primary" data-testid="uninstall-confirm" disabled={p.blockers.length > 0} onclick={() => uninstall(a, p)}>{t.confirm}</button>
              </div>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/each}

  <h2 class="section">{t.validationTitle}</h2>
  <div class="row">
    <button data-testid="engines-run-check" disabled={!!check && isActive(check)} onclick={runCheck}>{t.runCheck}</button>
    {#if check && isActive(check)}<progress class="grow" max="100" value={jobPercent(check) ?? undefined} aria-label={t.runCheck}></progress>{/if}
  </div>
  {#if reports.length === 0}
    <p class="hint" data-testid="validation-empty">{t.validationEmpty}</p>
  {:else}
    {#each reports as r (r.template)}
      <div class="card report" data-testid="validation-report" data-template={r.template}>
        <div class="row">
          <strong>{artifactName(r.runtime.id)}</strong>
          <span class="chip" class:ok={r.ready} class:warn={!r.ready}>{r.ready ? t.validationReady : t.validationNotReady}</span>
        </div>
        <table>
          <tbody>
            {#each r.results as c (c.canary)}
              <tr>
                <td>{c.app}</td>
                <td>{c.renderer ?? '—'}</td>
                <td>{c.bitness}</td>
                <td class:ok={c.passed} class:warn-text={!c.passed}>{c.passed ? t.passed : t.failed}</td>
                <td class="hint">{duration(c.elapsed)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/each}
  {/if}

  <h2 class="section">{t.d3dmetalTitle}</h2>
  <div class="card wizard" data-testid="engines-d3dmetal" data-imported={imports.some(isInstalled)}>
    {#if imports.length > 0}
      <h3>{w.imports}</h3>
      <ul class="imports">
        {#each imports as a (a.id)}
          <li data-testid="d3dmetal-import" data-id={a.id} data-state={a.state}>
            <span class="ok">✓</span> {fmt(w.version, { version: a.version })}
            <span class="hint">· {t.state[a.state]}{#if a.referents > 0}{' '}· {fmt(t.usedBy, { n: a.referents })}{/if}</span>
          </li>
        {/each}
      </ul>
    {/if}
    <D3dMetalWizard info={core.info} route={page.url.pathname} />
  </div>
</section>

<style>
  .toggle {
    margin-bottom: 0.5rem;
  }
  .small {
    font-size: 0.85em;
    margin-top: 0.2rem;
  }
  .actions {
    margin-top: 0.4rem;
  }
  .actions:empty {
    display: none;
  }
  .preview {
    margin-top: 0.6rem;
    padding: 0.6rem 0.75rem;
    border-radius: 8px;
    background: var(--chip-bg);
  }
  .preview ul {
    margin: 0.4rem 0;
    padding-left: 1.1rem;
  }
  .kept {
    color: var(--text-2);
  }
  .warn-text {
    color: var(--warn);
  }
  .ok {
    color: var(--ok);
  }
  .report {
    margin-top: 0.6rem;
  }
  .wizard {
    display: grid;
    gap: 0.5rem;
  }
  .wizard h3 {
    font-size: 0.85rem;
    margin: 0;
  }
  .imports {
    margin: 0;
    padding-left: 1.1rem;
    display: grid;
    gap: 0.5rem;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    margin-top: 0.4rem;
  }
  td {
    padding: 0.15rem 0.4rem 0.15rem 0;
  }
</style>
