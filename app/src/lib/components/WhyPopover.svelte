<!-- "Why?" (ARCHITECTURE §16.2 `/game/[id]`, §14): the graphics chain in the order it is tried,
     every effective setting with the layer and file that set it, and the graphics options that were
     not used, with the reason. Fetched from `game_explain` each time it opens (a recipe or the user
     may have changed it). Escape or Close dismisses it. -->
<script lang="ts">
  import { commands, type EffectiveConfigView, type GameId, type IpcError } from '#lib/bindings.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { layerLabel, rejectionText } from '#lib/explain.ts';
  import { rendererLabel } from '#lib/renderer.ts';
  import { strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let { game, rev = 0 }: { game: GameId; rev?: number } = $props();

  const t = strings.game;
  let open = $state(false);
  let view = $state<EffectiveConfigView | null>(null);
  let error = $state<IpcError | null>(null);
  let panel = $state<HTMLElement | null>(null);

  async function load() {
    error = null;
    try {
      view = await call(commands.gameExplain(game));
    } catch (e) {
      error = normalizeError(e);
    }
  }

  function toggle() {
    open = !open;
  }

  // Fetched on opening, and again after a change while open (an override, new art or recipe).
  $effect(() => {
    void rev;
    if (open) void load();
  });

  $effect(() => {
    if (open && panel) panel.focus();
  });

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      open = false;
    }
  }
</script>

<div class="why">
  <button data-testid="why-button" aria-expanded={open} onclick={toggle}>{t.why}</button>
  {#if open}
    <div class="panel" role="dialog" aria-label={t.whyTitle} tabindex="-1" bind:this={panel} {onkeydown} data-testid="why-panel">
      <div class="head">
        <strong>{t.whyTitle}</strong>
        <button data-testid="why-close" onclick={() => (open = false)}>{t.close}</button>
      </div>
      {#if error}
        <ErrorNotice {error} onretry={load} />
      {:else if view}
        <h3>{t.whyChain}</h3>
        <ol class="chain" data-testid="why-chain">
          {#each view.chain as step, i (i)}
            <li data-renderer={step.renderer}>
              <span class="name">{rendererLabel(step.renderer)}</span>
              {#if step.vulkanDriver}<span class="sub">+ {rendererLabel(step.vulkanDriver)}</span>{/if}
              <span class="layer">{layerLabel(step.layer)}</span>
            </li>
          {/each}
        </ol>
        <h3>{t.whyValues}</h3>
        <table data-testid="why-values">
          <tbody>
            {#each view.values as v (v.key)}
              <tr data-key={v.key}>
                <th scope="row"><code>{v.key}</code></th>
                <td><code>{v.value}</code></td>
                <td class="layer">{layerLabel(v.layer)}</td>
                <td class="origin"><code>{v.origin.file}</code></td>
              </tr>
            {/each}
          </tbody>
        </table>
        <h3>{t.whyRejected}</h3>
        {#if view.rejections.length === 0}
          <p class="hint">{t.whyNoneRejected}</p>
        {:else}
          <ul class="rejected" data-testid="why-rejected">
            {#each view.rejections as r, i (i)}
              <li data-renderer={r.renderer} data-reason={r.reason.kind}>
                <span class="name">{rendererLabel(r.renderer)}</span>: {rejectionText(r.reason)}
              </li>
            {/each}
          </ul>
        {/if}
      {:else}
        <p class="hint">{t.loading}</p>
      {/if}
    </div>
  {/if}
</div>

<style>
  .why {
    position: relative;
  }
  .panel {
    position: absolute;
    z-index: 20;
    top: calc(100% + 0.4rem);
    right: 0;
    width: min(34rem, 80vw);
    max-height: 60vh;
    overflow: auto;
    padding: 0.85rem 1rem;
    border-radius: 10px;
    border: 1px solid var(--line);
    background: var(--content-bg);
    box-shadow: 0 8px 28px rgb(0 0 0 / 0.22);
    outline: none;
  }
  .head {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }
  h3 {
    font-size: 0.8rem;
    font-weight: 600;
    color: var(--text-2);
    margin: 0.85rem 0 0.35rem;
  }
  .chain,
  .rejected {
    margin: 0;
    padding-left: 1.2rem;
    display: grid;
    gap: 0.2rem;
  }
  .name {
    font-weight: 600;
  }
  .sub,
  .layer,
  .origin,
  .hint {
    color: var(--text-2);
  }
  .layer {
    margin-left: 0.4rem;
  }
  table {
    border-collapse: collapse;
    width: 100%;
    font-size: 0.85rem;
  }
  th,
  td {
    text-align: left;
    padding: 0.15rem 0.4rem 0.15rem 0;
    vertical-align: top;
    font-weight: normal;
  }
  code {
    font-family: ui-monospace, Menlo, monospace;
    font-size: 0.8rem;
  }
</style>
