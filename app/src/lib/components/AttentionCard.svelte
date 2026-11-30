<!-- "Needs attention" on `/game/[id]` (ARCHITECTURE §10.5; MILESTONES WP-4.8 task 3; M4 contracts
     D3): every graphics option that fits the game failed. Shows what was tried and how each attempt
     ended, why the others were not tried, and three ways on: Copy Details (for a report), Forget What
     Was Learned (the chain starts over), Try Again (Play), plus Show Log when the core kept one. -->
<script lang="ts">
  import { commands, type AppInfo, type AttentionView, type GameId, type IpcError } from '#lib/bindings.ts';
  import { copyText } from '#lib/diagnostics.ts';
  import { localTime } from '#lib/format.ts';
  import { attentionText } from '#lib/gamefacts.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { rendererLabel } from '#lib/renderer.ts';
  import { strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let {
    game,
    title,
    attention,
    info = null,
    route = '',
    canRetry = true,
    onretry,
    onchange
  }: {
    game: GameId;
    title: string;
    attention: AttentionView;
    info?: AppInfo | null;
    route?: string;
    /** Whether Try Again can start the game now (not while it installs, starts or runs). */
    canRetry?: boolean;
    /** Try Again: plays the game. */
    onretry: () => void;
    /** After Forget What Was Learned (the page reads the game again). */
    onchange?: () => void;
  } = $props();

  const t = strings.game.attention;
  let note = $state<string | null>(null);
  let error = $state<IpcError | null>(null);
  const outcome = (kind: string) => (strings.game.outcome as Record<string, string>)[kind] ?? kind;

  async function act(fn: () => Promise<void>) {
    error = null;
    note = null;
    try {
      await fn();
    } catch (e) {
      error = normalizeError(e);
    }
  }

  const copy = () =>
    act(async () => {
      note = (await copyText(attentionText(title, attention, outcome))) ? t.copied : strings.game.settings.copyFailed;
    });
  const forget = () =>
    act(async () => {
      await call(commands.gameResetLearned(game));
      note = strings.game.forgotten;
      onchange?.();
    });
  const showLog = () =>
    act(async () => {
      if (attention.lastLog) await call(commands.reveal(attention.lastLog));
    });
</script>

<div class="attention card" role="alert" data-testid="attention" data-attempts={attention.attempts.length}>
  <strong>{t.title}</strong>
  <p class="hint">{t.body}</p>
  <h4>{t.attempts}</h4>
  <ol class="attempts">
    {#each attention.attempts as a, i (i)}
      <li data-testid="attention-attempt" data-renderer={a.renderer} data-outcome={a.outcome.kind}>
        <span class="grow">{rendererLabel(a.renderer)}</span>
        <span class="hint">{outcome(a.outcome.kind)} · {localTime(a.at)}</span>
      </li>
    {/each}
  </ol>
  {#if attention.rejections.length > 0}
    <ul class="skipped">
      {#each attention.rejections as r, i (i)}
        <li class="hint" data-testid="attention-skipped">{t.skipped}: {r}</li>
      {/each}
    </ul>
  {/if}
  <div class="row">
    <button class="primary" data-testid="attention-retry" disabled={!canRetry} onclick={onretry}>{t.tryAgain}</button>
    <button data-testid="attention-forget" onclick={forget}>{strings.game.forget}</button>
    <button data-testid="attention-copy" onclick={copy}>{t.copy}</button>
    {#if attention.lastLog}<button data-testid="attention-log" onclick={showLog}>{t.showLog}</button>{/if}
  </div>
  {#if note}<p class="hint" role="status" data-testid="attention-note">{note}</p>{/if}
  {#if error}<ErrorNotice {error} {info} {route} />{/if}
</div>

<style>
  .attention {
    display: grid;
    gap: 0.4rem;
    border-color: var(--warn);
  }
  .attention p,
  h4 {
    margin: 0;
  }
  h4 {
    font-size: 0.85rem;
  }
  .attempts {
    margin: 0;
    padding-left: 1.2rem;
  }
  .attempts li {
    display: flex;
    gap: 0.5rem;
  }
  .skipped {
    margin: 0;
    padding-left: 1.2rem;
  }
</style>
