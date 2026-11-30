<!-- The D3DMetal wizard (M4.5 WP-4.5.1, G10 and G14), on /welcome's optional step and on /engines:
     where D3DMetal comes from (Apple's Game Porting Toolkit, an Apple Account, which disk image to
     pick), Apple's page through `open_known_page` (a fixed URL; jmac never downloads D3DMetal,
     hard rule 2), a look in Downloads only when the user presses "Look in Downloads" (macOS may ask
     for that folder, so nothing reads it before), the open panel, and the import. The disk image
     found and the import job live in the onboarding store, so both pages show the same. -->
<script lang="ts">
  import { commands, type AppInfo, type IpcError } from '#lib/bindings.ts';
  import { bytes } from '#lib/format.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { onboarding } from '#lib/onboarding.svelte.ts';
  import { isActive, jobPercent } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let { info = null, route = '' }: { info?: AppInfo | null; route?: string } = $props();

  const w = strings.engines.d3dmetalWizard;
  const d = strings.welcome.d3dmetal;

  let opened = $state(false);
  let looked = $state(false);
  let looking = $state(false);
  let error = $state<IpcError | null>(null);
  let importing = $derived(onboarding.job(onboarding.importJob));
  let candidate = $derived(onboarding.candidate);

  async function act(fn: () => Promise<void>) {
    error = null;
    try {
      await fn();
    } catch (e) {
      error = normalizeError(e);
    }
  }

  const openApple = () =>
    act(async () => {
      await call(commands.openKnownPage('gptkDownload'));
      opened = true;
    });

  const look = () =>
    act(async () => {
      looking = true;
      try {
        await onboarding.detectD3dMetal();
        looked = true;
      } finally {
        looking = false;
      }
    });
</script>

<div class="wizard" data-testid="d3dmetal-wizard">
  {#if importing && isActive(importing)}
    <progress max="100" value={jobPercent(importing) ?? undefined} aria-label={strings.engines.d3dmetalTitle}></progress>
  {:else}
    <p class="hint" data-testid="d3dmetal-intro">{d.body}</p>
    <ol class="steps">
      <li data-testid="wizard-step" data-step="1">
        <strong>{w.step1}</strong>
        <p class="hint">{w.step1Body}</p>
        <div class="row">
          <button data-testid="d3dmetal-open-apple" onclick={openApple}>{w.open}</button>
          {#if opened}<span class="hint" role="status">{w.opened}</span>{/if}
        </div>
      </li>
      <li data-testid="wizard-step" data-step="2">
        <strong>{w.step2}</strong>
        <p class="hint">{w.step2Body}</p>
        <div class="row">
          <button data-testid="d3dmetal-look" disabled={looking} aria-busy={looking} onclick={look}>{w.look}</button>
          {#if candidate}
            <span data-testid="d3dmetal-found">{fmt(d.found, { name: candidate.name, size: bytes(candidate.size) })}</span>
          {:else if looked}
            <span class="hint" data-testid="d3dmetal-not-found">{w.notFound}</span>
          {/if}
        </div>
        <p class="hint small" data-testid="d3dmetal-look-note">{strings.firstRun.d3dmetalLookNote}</p>
      </li>
      <li data-testid="wizard-step" data-step="3">
        <strong>{w.step3}</strong>
        <div class="row">
          {#if candidate}
            <button class="primary" data-testid="d3dmetal-import-found" disabled={onboarding.busy} onclick={() => onboarding.importD3dMetal(candidate?.path)}
              >{d.importFound}</button
            >
          {/if}
          <button data-testid="d3dmetal-choose" disabled={onboarding.busy} onclick={() => onboarding.importD3dMetal()}>{d.choose}</button>
        </div>
      </li>
    </ol>
  {/if}
  {#if error}<ErrorNotice {error} {info} {route} />{/if}
  {#if importing?.status === 'failed' && importing.error}
    <ErrorNotice error={{ ...importing.error, notImplemented: false }} {info} {route} />
  {/if}
</div>

<style>
  .wizard {
    display: grid;
    gap: 0.5rem;
  }
  .wizard p {
    margin: 0.15rem 0 0.3rem;
  }
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 0.5rem;
  }
  .small {
    font-size: 0.85em;
  }
</style>
