<!-- /welcome (ARCHITECTURE §16.2): system check with a defined path per failure → "Install the
     game engine" → "Checking graphics…" → optional Steam sign-in → optional D3DMetal import. The
     flow lives in onboarding.svelte.ts; this page only shows it. Since M4.5 (WP-4.5.1): the check
     shows the four lines a new user acts on in plain words, the doctor's own under Details (G31);
     the Steam step says it needs the Steam Mobile app and is optional (G17); the D3DMetal step is
     the /engines wizard, which reads Downloads only when asked (G10, G14); and Start Playing asks
     macOS for notifications, with a line on why (G37). -->
<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { commands } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { artifactName, bytes } from '#lib/format.ts';
  import { jobPercent } from '#lib/reduce.ts';
  import { onboarding as w, stopRosettaWatch, type StepStatus } from '#lib/onboarding.svelte.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import { plainChecks } from '#lib/welcome.ts';
  import D3dMetalWizard from '#lib/components/D3dMetalWizard.svelte';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';
  import UpdateFailed from '#lib/components/UpdateFailed.svelte';
  import FailurePanel from '#lib/components/FailurePanel.svelte';
  import QrCode from '#lib/components/QrCode.svelte';
  import RosettaFaq from '#lib/components/RosettaFaq.svelte';
  import RosettaHelp from '#lib/components/RosettaHelp.svelte';

  const nav = { goto: (url: string) => goto(url) };
  const route = () => page.url.pathname;
  const t = strings.welcome;
  const first = strings.firstRun;

  let steps = $derived(w.steps);
  let failure = $derived(w.failure);
  let engine = $derived(w.engine);
  let graphics = $derived(w.job(w.graphicsJob));
  let imported = $derived(w.job(w.importJob));
  let plain = $derived(w.report ? plainChecks(w.report, first.check, core.info?.macos || null) : []);

  // No look in Downloads here: macOS may ask for that folder, so the D3DMetal step looks only
  // when the user presses "Look in Downloads" (G10).
  onMount(() => {
    w.adopt();
    void w.check();
  });
  // Install Rosetta's watch (it checks again each time wintomac is active again) ends with the
  // page: nothing on another page shows its result.
  onDestroy(() => stopRosettaWatch(w));

  // An installed, removed or validated artifact changes what the steps show.
  $effect(() => {
    if (core.ui.artifactsRev > 0) untrack(() => void w.load());
  });
  // So does an engine job that ended: the list is read again, so a finished install never sits at
  // "Installing… 100%" (row 38 of the M3 sitting), and so is the system check, which lists what is
  // installed ("no runtime installed" stayed after the install, M3 sitting).
  $effect(() => {
    if (w.engineJobsEnded > 0)
      untrack(() => {
        void w.load();
        void w.recheck();
      });
  });

  const label = (s: StepStatus) => t.status[s];
  const mark = (s: 'ok' | 'warn' | 'fail') => (s === 'ok' ? '✓' : s === 'warn' ? '!' : '✕');

  /**
   * "Start Playing": the end of onboarding asks macOS whether wintomac may notify (its first note,
   * G37), whatever the answer, then opens the library.
   */
  async function finish() {
    await commands.notificationsAsk().catch(() => undefined);
    await goto('/library');
  }
</script>

<section class="page welcome" data-testid="page-welcome">
  <h1>{t.title}</h1>
  <p class="intro">{t.intro}</p>

  {#if w.error}
    <div class="notice"><ErrorNotice error={w.error} info={core.info} route={route()} onretry={() => w.check()} /></div>
  {/if}
  {#if w.note}<p class="card note" data-testid="welcome-note">{w.note}</p>{/if}
  {#if w.updateError}
    <!-- "Check for Updates" got no answer: its own notice, whose Try Again checks for updates again. -->
    <div class="notice"><UpdateFailed error={w.updateError} busy={w.busy} onretry={() => void w.retryUpdateCheck()} /></div>
  {/if}

  <ol class="steps">
    <li class="card step" data-testid="step-check" data-status={steps.check}>
      <div class="row">
        <h2 class="grow">{t.check.title}</h2>
        <span class="chip s-{steps.check}">{steps.check === 'active' ? t.check.running : label(steps.check)}</span>
      </div>
      <p class="hint">{t.check.body}</p>
      {#if w.report}
        <ul class="checks">
          {#each plain as c (c.id)}
            <li data-testid="welcome-check" data-id={c.id} data-status={c.status}>
              <span class="mark mark-{c.status}" aria-hidden="true">{mark(c.status)}</span>
              {c.text}
            </li>
          {/each}
        </ul>
        <details class="details" data-testid="doctor-details">
          <summary>{first.check.details}</summary>
          <ul class="checks">
            {#each w.report.checks as c (c.id)}
              <li data-testid="doctor-check" data-id={c.id} data-status={c.status}>
                <span class="mark mark-{c.status}" aria-hidden="true">{mark(c.status)}</span>
                {c.message}
              </li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if failure && failure.job === null}
        {@const f = failure}
        <FailurePanel failure={f} busy={w.busy || w.checking} onaction={() => w.act(f, nav)} />
        {#if f.kind === 'rosetta' && w.rosettaHelp}
          <RosettaHelp busy={w.busy || w.checking} oncheck={() => w.check()} />
        {/if}
      {/if}
      {#if !(failure?.kind === 'rosetta' && w.rosettaHelp)}<RosettaFaq />{/if}
    </li>

    <li class="card step" data-testid="step-engine" data-status={steps.engine}>
      <div class="row">
        <h2 class="grow">{t.engine.title}</h2>
        <span class="chip s-{steps.engine}">{label(steps.engine)}</span>
      </div>
      {#if engine}
        <!-- One download size from start to end (the catalog's sizes change once a part installs). -->
        <p class="hint" data-testid="engine-size">
          {w.downloadSize === null ? t.engine.bodyInstalled : fmt(t.engine.body, { size: bytes(w.downloadSize) })}
        </p>
        <ul class="parts">
          {#each engine.items as a (a.id)}
            <li data-testid="engine-part" data-id={a.id} data-state={a.state}>{artifactName(a.id)} <span class="hint">{bytes(w.partSize(a))}</span></li>
          {/each}
        </ul>
        <p class="hint licences">{t.engine.licences}: {engine.licences.join(', ')}</p>
      {/if}
      {#if steps.engine === 'done'}
        <p class="ok" data-testid="engine-installed">✓ {t.engine.installed}</p>
      {:else if steps.engine === 'active'}
        <progress max="100" value={w.enginePercent ?? undefined} aria-label={t.engine.title}></progress>
        <p class="hint">{fmt(t.engine.installing, { percent: w.enginePercent === null ? '' : `${w.enginePercent}%` })}</p>
      {:else}
        <div class="row">
          <button
            class="primary"
            data-testid="engine-install"
            disabled={steps.check !== 'done' || w.busy || !engine || engine.missing.length === 0}
            onclick={() => w.installEngine()}>{t.engine.action}</button
          >
          {#if steps.check !== 'done'}<span class="hint">{t.engine.waiting}</span>{/if}
        </div>
      {/if}
      {#if failure && failure.job !== null}
        {@const f = failure}
        <FailurePanel failure={f} busy={w.busy} onaction={() => w.act(f, nav)} />
      {:else if w.engineError}
        <ErrorNotice error={w.engineError} info={core.info} route={route()} />
      {/if}
    </li>

    <li class="card step" data-testid="step-graphics" data-status={steps.graphics}>
      <div class="row">
        <h2 class="grow">{t.graphics.title}</h2>
        <span class="chip s-{steps.graphics}">{label(steps.graphics)}</span>
      </div>
      <p class="hint">{t.graphics.body}</p>
      {#if steps.graphics === 'active'}
        <progress max="100" value={graphics ? (jobPercent(graphics) ?? undefined) : undefined} aria-label={t.graphics.title}></progress>
      {:else if steps.graphics === 'done'}
        <p class="ok" data-testid="graphics-done">✓ {t.graphics.done}</p>
      {:else}
        {#if steps.graphics === 'failed'}<p class="hint">{t.graphics.failed}</p>{/if}
        <button data-testid="graphics-run" disabled={steps.engine !== 'done' || w.busy} onclick={() => w.checkGraphics()}>{t.graphics.action}</button>
      {/if}
    </li>

    <li class="card step" data-testid="step-steam" data-status={steps.steam}>
      <div class="row">
        <h2 class="grow">{t.steam.title} <span class="chip">{t.steam.optional}</span></h2>
        <span class="chip s-{steps.steam}">{label(steps.steam)}</span>
      </div>
      {#if steps.steam === 'done'}
        <p class="ok" data-testid="steam-signed-in">✓ {fmt(t.steam.signedIn, { persona: core.ui.steam?.persona ?? '' })}</p>
      {:else if core.ui.qr}
        <div class="row">
          <QrCode svg={core.ui.qr.svg} label={t.steam.title} />
          <p class="hint grow">{t.steam.scan}</p>
        </div>
        <button onclick={() => w.skipSteam()}>{t.steam.skip}</button>
      {:else}
        {#if core.ui.signInError}<p class="hint" role="alert" data-testid="signin-failed">{core.ui.signInError}</p>{/if}
        {#if w.steamError}
          <div data-testid="steam-signin-error"><ErrorNotice error={w.steamError} info={core.info} route={route()} onretry={() => w.signInSteam()} /></div>
        {/if}
        <p class="hint" data-testid="steam-needs-phone">{t.steam.body}</p>
        <p class="hint" data-testid="steam-optional">{first.steamOptional}</p>
        <div class="row">
          <button data-testid="steam-signin" disabled={w.steamBusy} aria-busy={w.steamBusy} onclick={() => w.signInSteam()}>{w.steamBusy ? t.steam.asking : t.steam.action}</button>
          {#if steps.steam !== 'skipped'}<button onclick={() => w.skipSteam()}>{t.steam.skip}</button>{/if}
        </div>
      {/if}
    </li>

    <li class="card step" data-testid="step-d3dmetal" data-status={steps.d3dmetal}>
      <div class="row">
        <h2 class="grow">{t.d3dmetal.title} <span class="chip">{t.d3dmetal.optional}</span></h2>
        <span class="chip s-{steps.d3dmetal}">{label(steps.d3dmetal)}</span>
      </div>
      {#if steps.d3dmetal === 'done'}
        <p class="ok" data-testid="d3dmetal-imported">✓ {t.d3dmetal.imported}</p>
      {:else if steps.d3dmetal === 'active' && imported}
        <progress max="100" value={jobPercent(imported) ?? undefined} aria-label={t.d3dmetal.title}></progress>
      {:else}
        <D3dMetalWizard info={core.info} route={route()} />
        {#if steps.d3dmetal !== 'skipped'}
          <div class="row"><button data-testid="d3dmetal-skip" onclick={() => w.skipD3dMetal()}>{t.d3dmetal.skip}</button></div>
        {/if}
      {/if}
    </li>
  </ol>

  <footer class="row">
    <p class="hint grow" data-testid="welcome-notify-note">{first.notify}</p>
    <button class="primary" data-testid="welcome-finish" disabled={!w.canFinish} onclick={finish}>{t.finish}</button>
  </footer>
</section>

<style>
  .steps {
    list-style: none;
    margin: 0 0 1.25rem;
    padding: 0;
    display: grid;
    gap: 0.75rem;
  }
  .step {
    display: grid;
    gap: 0.5rem;
  }
  h2 {
    font-size: 1rem;
    font-weight: 600;
    margin: 0;
  }
  .step p {
    margin: 0;
  }
  .checks,
  .parts {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 0.2rem;
  }
  .parts {
    grid-template-columns: repeat(auto-fill, minmax(14rem, 1fr));
  }
  .mark {
    display: inline-block;
    width: 1.1rem;
    font-weight: 700;
  }
  .mark-ok,
  .ok {
    color: var(--ok);
  }
  .mark-warn,
  .mark-fail {
    color: var(--warn);
  }
  .s-done {
    color: var(--ok);
  }
  .s-failed {
    color: var(--warn);
  }
  .licences {
    font-size: 0.85em;
  }
  .notice,
  .note {
    margin-bottom: 1rem;
  }
  .details summary {
    cursor: default;
    color: var(--text-2);
    font-size: 0.9em;
  }
  .details .checks {
    margin-top: 0.3rem;
    font-size: 0.9em;
  }
  footer p {
    margin: 0;
  }
</style>
