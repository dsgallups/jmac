<!-- The Play button of `/game/[id]` (ARCHITECTURE §16.2): one button whose label and action follow
     the phase (`play.ts`): Get → Installing 42% → Preparing… → Play → Starting… → Running (Stop)
     → Play; Resume after an interruption, Try Again after a failure (with the error's copy), Cancel
     while installing. -->
<script lang="ts">
  import type { AppInfo, GameDetail, GameSummary } from '#lib/bindings.ts';
  import { actionable, type PlayPhase } from '#lib/play.ts';
  import { phaseLabel, playControl } from '#lib/playcontrol.svelte.ts';
  import { core } from '#lib/core.svelte.ts';
  import { strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let {
    game,
    phase,
    detail = null,
    info = null,
    route = ''
  }: { game: GameSummary; phase: PlayPhase; detail?: GameDetail | null; info?: AppInfo | null; route?: string } = $props();

  let label = $derived(phaseLabel(phase));
  let canAct = $derived(actionable(phase));
  let primary = $derived(phase.kind === 'get' || phase.kind === 'play' || phase.kind === 'interrupted' || phase.kind === 'failed');
  let job = $derived('job' in phase && phase.job !== null ? core.ui.jobs[phase.job] : undefined);
  let failure = $derived(phase.kind === 'failed' || phase.kind === 'interrupted' ? (job?.error ?? null) : null);
  let error = $derived(playControl.errors[game.id] ?? null);
</script>

<div class="play" data-testid="play" data-phase={phase.kind}>
  <div class="row">
    <button
      class="main"
      class:primary
      class:stop={phase.kind === 'running'}
      data-testid="play-button"
      data-phase={phase.kind}
      disabled={!canAct}
      onclick={() => playControl.primary(game, phase, detail)}
    >
      {label}
    </button>
    {#if phase.kind === 'running'}
      <span class="status" data-testid="play-running">{strings.play.running}</span>
    {/if}
    {#if phase.kind === 'installing' && phase.job !== null}
      <button data-testid="play-cancel" onclick={() => phase.kind === 'installing' && phase.job !== null && playControl.cancel(game.id, phase.job)}>
        {strings.play.cancel}
      </button>
    {/if}
  </div>
  {#if phase.kind === 'installing'}
    <progress max="100" value={phase.percent ?? undefined} aria-label={label}></progress>
  {/if}
  {#if phase.kind === 'unsupported'}
    <p class="hint">{strings.play.unsupportedBody}</p>
  {/if}
  {#if phase.kind === 'play' && phase.attention}
    <p class="hint warn" data-testid="play-attention">{strings.play.attentionBody}</p>
  {/if}
  {#if failure}
    <ErrorNotice error={{ ...failure, notImplemented: false }} {info} {route} />
  {/if}
  {#if error}
    <ErrorNotice {error} {info} {route} />
  {/if}
</div>

<style>
  .play {
    display: grid;
    gap: 0.5rem;
    min-width: 14rem;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 0.6rem;
  }
  .main {
    min-width: 9rem;
    padding: 0.45rem 1.4rem;
    font-size: 1.05rem;
    font-weight: 600;
    border-radius: 8px;
  }
  .main.stop {
    background: var(--warn-bg);
  }
  .status {
    color: var(--ok);
    font-weight: 600;
  }
  .hint {
    margin: 0;
    color: var(--text-2);
  }
  .warn {
    color: var(--warn);
  }
  progress {
    width: 100%;
  }
</style>
