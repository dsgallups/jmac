<!-- A game's own settings, under Advanced on `/game/[id]` (MILESTONES WP-4.8 task 1; M4 contracts
     D1): Display, Input, Graphics, Launch Options and Compatibility tabs. Each change sends the whole
     stored layer back (`game_overrides_set` replaces it) and shows, beside every value, what is in
     effect now and which layer set it (`game_explain`). Graphics: the chain in the order it is tried,
     reordered by drag and drop or Move Up/Down (a game the planner gives no chain gets one sentence
     instead), the learned winner and "Forget What Was Learned".
     Launch Options: PICS's entries, extra arguments, and "Copy Steam Launch Option" (jmac never
     writes Steam's settings, kickoff rule 9). -->
<script lang="ts">
  import {
    commands,
    type AppInfo,
    type EffectiveConfigView,
    type GameDetail,
    type GameId,
    type IpcError,
    type Platform,
    type RendererId,
    type SteamLaunch,
    type SyncMode,
    type UserOverridesView
  } from '#lib/bindings.ts';
  import { untrack } from 'svelte';
  import { core } from '#lib/core.svelte.ts';
  import { copyText } from '#lib/diagnostics.ts';
  import { layerLabel } from '#lib/explain.ts';
  import { learnedLine } from '#lib/gamefacts.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import {
    BOOL_SETTINGS,
    FPS_CHOICES,
    KEYS,
    TABS,
    explained,
    formatArgs,
    fromTri,
    moveStep,
    nowValue,
    parseArgs,
    sameChain,
    steamLaunchOption,
    toDto,
    tri,
    withValue,
    type BoolSetting,
    type Tab,
    type Tri
  } from '#lib/overrides.ts';
  import { rendererLabel } from '#lib/renderer.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let {
    id,
    detail,
    info = null,
    route = '',
    onchange
  }: {
    id: GameId;
    detail: GameDetail;
    info?: AppInfo | null;
    route?: string;
    /** After a change the core accepted (the page reads the game again). */
    onchange?: () => void;
  } = $props();

  const t = strings.game.settings;
  let tab = $state<Tab>('display');
  /**
   * The user layer exactly as the core holds it (`game_overrides_get`), or `null` while it is not
   * known. Every change is built from it and `game_overrides_set` replaces the whole layer, so the
   * controls stay off without it: a layer the UI made up would erase what the user stored.
   */
  let stored = $state<UserOverridesView | null>(null);
  /** What is in effect and which layer set it (`game_explain`); only the "Now:" lines need it. */
  let view = $state<EffectiveConfigView | null>(null);
  let error = $state<IpcError | null>(null);
  let note = $state<string | null>(null);
  let busy = $state(false);
  let order = $state<RendererId[]>([]);
  let argsText = $state('');
  let dragFrom = $state<number | null>(null);
  /** Bumped to draw the controls again from `stored` (a `<select>` keeps a value it was not given). */
  let drawn = $state(0);
  let seq = 0;
  /** Orders the reads of `view` alone (a refresh never drops a pending full `load`). */
  let viewSeq = 0;
  /** The chain and arguments `order` and `argsText` were last filled from (not reactive). */
  let seededChain: RendererId[] | null = null;
  let seededArgs: string | null = null;

  let steam = $derived(id.startsWith('steam:'));
  let baseChain = $derived(stored?.chain ?? detail.chain);
  let d3dmetal = $derived(order.some((r) => r.startsWith('d3dmetal')) || detail.chain.some((r) => r.startsWith('d3dmetal')));
  let platforms = $derived([...new Set(detail.builds.map((b) => b.platform))]);
  let launchOption = $derived(steamLaunchOption(detail));
  let learned = $derived(learnedLine(detail));
  /** The arguments the game gets now, shown in the empty field. */
  let argsNow = $derived(explained(view, KEYS.args)?.value ?? '');

  /**
   * Reads the stored layer and what is in effect, each on its own: a failed `game_explain` (a sync
   * value the game's data cannot take, an engine part not installed) only hides the "Now:" lines,
   * so the value that broke it can still be changed here. A failed `game_overrides_get` leaves
   * the controls off, with Retry.
   */
  async function load(gameId: GameId) {
    const mine = ++seq;
    const mineView = ++viewSeq;
    const [o, v] = await Promise.allSettled([call(commands.gameOverridesGet(gameId)), call(commands.gameExplain(gameId))]);
    if (mine !== seq) return;
    stored = o.status === 'fulfilled' ? o.value : null;
    if (mineView === viewSeq) view = v.status === 'fulfilled' ? v.value : null;
    error = o.status === 'rejected' ? normalizeError(o.reason) : v.status === 'rejected' ? normalizeError(v.reason) : null;
    drawn += 1;
  }

  $effect(() => {
    void load(id);
  });

  /**
   * What is in effect again, alone, after a library change or a session end: a renderer learned
   * while the page is open reorders the rows (the page reads the game again on the same two), and
   * the "Now:" lines follow. The stored layer is not read again and the controls are not drawn
   * again, so a reorder or typed arguments not saved yet survive.
   */
  async function refreshView(gameId: GameId) {
    const mine = ++viewSeq;
    try {
      const v = await call(commands.gameExplain(gameId));
      if (mine === viewSeq) view = v;
    } catch (e) {
      if (mine !== viewSeq) return;
      view = null;
      error = normalizeError(e);
    }
  }

  let revsSeen: string | null = null;
  $effect(() => {
    const revs = `${core.ui.libraryRev}:${core.ui.sessionsEndedRev}`;
    const first = revsSeen === null;
    if (revs === revsSeen) return;
    revsSeen = revs;
    if (!first) void refreshView(untrack(() => id));
  });

  // The working order follows the stored chain (or the game's) when that changes, and only then:
  // a reorder not saved yet survives a change to another setting and a library event.
  $effect(() => {
    const base = baseChain;
    if (seededChain === null || !sameChain(base, seededChain)) {
      seededChain = [...base];
      order = [...base];
    }
  });
  // Likewise the typed arguments follow the stored ones only when those change.
  $effect(() => {
    if (!stored) return;
    const text = formatArgs(stored.args ?? []);
    if (text !== seededArgs) {
      seededArgs = text;
      argsText = text;
    }
  });

  /** The stored layer again, after a change whose answer failed. */
  async function reread() {
    const mine = ++seq;
    try {
      const o = await call(commands.gameOverridesGet(id));
      if (mine === seq) stored = o;
    } catch {
      if (mine === seq) stored = null;
    }
  }

  async function save(next: UserOverridesView) {
    error = null;
    note = null;
    busy = true;
    try {
      ++viewSeq;
      view = await call(commands.gameOverridesSet(id, toDto(next)));
      stored = next;
      note = t.saved;
      onchange?.();
    } catch (e) {
      error = normalizeError(e);
      // The core stores the layer before it answers with what is in effect, so a failed answer may
      // come after the change was stored: the next change starts from what the core holds now.
      await reread();
      drawn += 1;
    } finally {
      busy = false;
    }
  }

  function set<K extends keyof UserOverridesView>(key: K, value: UserOverridesView[K]) {
    if (!stored) return;
    return save(withValue(stored, key, value));
  }

  /** "Now: On · Recipe for this game (revision 3)"; a chain in display names. */
  function now(key: string): string | null {
    const v = explained(view, key);
    return v ? fmt(t.now, { value: nowValue(key, v.value), layer: layerLabel(v.layer) }) : null;
  }

  const boolsOf = (which: Tab): BoolSetting[] => BOOL_SETTINGS.filter((s) => s.tab === which && (!s.d3dmetal || d3dmetal));

  function move(from: number, to: number) {
    order = moveStep(order, from, to);
  }

  function ondrop(e: DragEvent, to: number) {
    e.preventDefault();
    const raw = e.dataTransfer?.getData('text/plain');
    const from = dragFrom ?? (raw ? Number.parseInt(raw, 10) : Number.NaN);
    dragFrom = null;
    if (Number.isInteger(from)) move(from, to);
  }

  async function forget() {
    error = null;
    note = null;
    try {
      await call(commands.gameResetLearned(id));
      note = strings.game.forgotten;
      onchange?.();
      await load(id);
    } catch (e) {
      error = normalizeError(e);
    }
  }

  async function copyOption() {
    if (!launchOption) return;
    note = (await copyText(launchOption)) ? t.steamOptionCopied : t.copyFailed;
  }

  /** A note ("Saved. …", "Copied …") belongs to the tab that raised it: another tab drops it. */
  function selectTab(which: Tab) {
    if (which === tab) return;
    tab = which;
    note = null;
  }

  function onTabKey(e: KeyboardEvent) {
    if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
    e.preventDefault();
    const i = TABS.indexOf(tab);
    selectTab(TABS[(i + (e.key === 'ArrowRight' ? 1 : TABS.length - 1)) % TABS.length] as Tab);
  }
</script>

{#snippet boolRow(s: BoolSetting)}
  {@const value = stored ? tri(stored[s.field]) : 'default'}
  <li class="setting" data-testid="setting" data-field={s.field}>
    <label class="row">
      <span class="grow">{t[s.field]}</span>
      <select
        data-testid="setting-{s.field}"
        value={value}
        disabled={busy || !stored}
        onchange={(e) => set(s.field, fromTri(e.currentTarget.value as Tri))}
      >
        <option value="default">{t.default}</option>
        <option value="on">{t.on}</option>
        <option value="off">{t.off}</option>
      </select>
    </label>
    {#if s.field === 'retina'}<p class="hint">{t.retinaHint}</p>{/if}
    {#if now(s.key)}<p class="hint now" data-testid="setting-now" data-key={s.key}>{now(s.key)}</p>{/if}
  </li>
{/snippet}

<section class="settings" data-testid="game-settings" aria-label={t.title}>
  <h3>{t.title}</h3>
  <div class="tabs" role="tablist" tabindex="-1" onkeydown={onTabKey}>
    {#each TABS as which (which)}
      <button
        role="tab"
        id="tab-{which}"
        aria-selected={tab === which}
        aria-controls="panel-{which}"
        tabindex={tab === which ? 0 : -1}
        class:selected={tab === which}
        data-testid="settings-tab"
        data-tab={which}
        onclick={() => selectTab(which)}>{t.tabs[which]}</button
      >
    {/each}
  </div>

  {#if stored && !view && error}<p class="hint" data-testid="settings-explain-failed">{t.explainFailed}</p>{/if}
  {#if error}<ErrorNotice {error} {info} {route} onretry={() => load(id)} />{/if}
  {#if note}<p class="hint" role="status" data-testid="settings-note">{note}</p>{/if}

  {#key drawn}
  <div class="panel" role="tabpanel" id="panel-{tab}" aria-labelledby="tab-{tab}" data-testid="settings-panel" data-tab={tab}>
    {#if tab === 'display'}
      <ul class="list">
        {#each boolsOf('display') as s (s.field)}{@render boolRow(s)}{/each}
        <li class="setting" data-testid="setting" data-field="maxFps">
          <label class="row">
            <span class="grow">{t.maxFps}</span>
            <select
              data-testid="setting-maxFps"
              value={stored?.maxFps === null || stored?.maxFps === undefined ? 'default' : String(stored.maxFps)}
              disabled={busy || !stored}
              onchange={(e) => set('maxFps', e.currentTarget.value === 'default' ? null : Number(e.currentTarget.value))}
            >
              <option value="default">{t.default}</option>
              <option value="0">{t.maxFpsNone}</option>
              {#each [...new Set([...FPS_CHOICES, ...(stored?.maxFps ? [stored.maxFps] : [])])].filter((n) => n > 0).sort((a, b) => a - b) as fps (fps)}
                <option value={String(fps)}>{fmt(t.maxFpsValue, { fps })}</option>
              {/each}
            </select>
          </label>
          {#if now(KEYS.maxFps)}<p class="hint now" data-testid="setting-now" data-key={KEYS.maxFps}>{now(KEYS.maxFps)}</p>{/if}
        </li>
      </ul>
    {:else if tab === 'input'}
      <ul class="list">
        {#each boolsOf('input') as s (s.field)}{@render boolRow(s)}{/each}
      </ul>
    {:else if tab === 'graphics'}
      {#if detail.chain.length === 0}
        <!-- Nothing to order: one sentence, not the reorder hint and buttons over an empty list,
             and only when the planner itself gave no chain (`game_explain` answered). When the
             plan failed for another reason, the error above says why and nothing is added here. A
             stored order that gives no graphics option here still gets its reset either way. -->
        {#if view}<p class="hint" data-testid="chain-empty">{detail.scan?.api ? t.chainNone : t.chainNoApi}</p>{/if}
        {#if stored?.chain}
          <div class="row">
            <button data-testid="chain-reset" disabled={busy} onclick={() => set('chain', null)}>{t.resetOrder}</button>
          </div>
        {/if}
      {:else}
        <p class="hint">{t.chainHint}</p>
        <ol class="chain" data-testid="settings-chain">
          {#each order as r, i (r)}
            <li
              class="step"
              class:dragging={dragFrom === i}
              draggable="true"
              data-testid="chain-step"
              data-renderer={r}
              ondragstart={(e) => {
                dragFrom = i;
                e.dataTransfer?.setData('text/plain', String(i));
              }}
              ondragend={() => (dragFrom = null)}
              ondragover={(e) => e.preventDefault()}
              ondrop={(e) => ondrop(e, i)}
            >
              <span class="grip" aria-hidden="true">⠿</span>
              <span class="grow">{rendererLabel(r)}</span>
              <button data-testid="chain-up" aria-label="{t.moveUp}: {rendererLabel(r)}" disabled={i === 0} onclick={() => move(i, i - 1)}>{t.moveUp}</button>
              <button
                data-testid="chain-down"
                aria-label="{t.moveDown}: {rendererLabel(r)}"
                disabled={i === order.length - 1}
                onclick={() => move(i, i + 1)}>{t.moveDown}</button
              >
            </li>
          {/each}
        </ol>
        <div class="row">
          <button class="primary" data-testid="chain-save" disabled={busy || !stored || order.length === 0 || sameChain(order, baseChain)} onclick={() => set('chain', [...order])}
            >{t.saveOrder}</button
          >
          <button data-testid="chain-reset" disabled={busy || !stored || stored.chain === null} onclick={() => set('chain', null)}>{t.resetOrder}</button>
        </div>
        {#if now(KEYS.chain)}<p class="hint now" data-testid="setting-now" data-key={KEYS.chain}>{now(KEYS.chain)}</p>{/if}
      {/if}
      <ul class="list">
        {#each boolsOf('graphics') as s (s.field)}{@render boolRow(s)}{/each}
      </ul>
      {#if learned}
        <div class="row learned" data-testid="settings-learned">
          <span class="grow">{learned}</span>
          <button data-testid="forget-learned" onclick={forget}>{strings.game.forget}</button>
        </div>
      {/if}
    {:else if tab === 'launch'}
      {#if (detail.launchVariants ?? []).length > 0}
        <fieldset class="variants" data-testid="launch-variants">
          <legend>{t.variants}</legend>
          <label class="row">
            <input
              type="radio"
              name="variant-{id}"
              checked={stored?.launchVariant === null || stored?.launchVariant === undefined}
              disabled={busy || !stored}
              onchange={() => set('launchVariant', null)}
            />
            <span>{t.variantDefault}</span>
          </label>
          {#each detail.launchVariants ?? [] as v (v.index)}
            <label class="row" data-testid="launch-variant" data-index={v.index}>
              <input
                type="radio"
                name="variant-{id}"
                checked={stored?.launchVariant === v.index}
                disabled={busy || !stored}
                onchange={() => set('launchVariant', v.index)}
              />
              <span class="grow">{v.description || v.exe}</span>
              <code>{v.exe}{v.args ? ` ${v.args}` : ''}</code>
            </label>
          {/each}
        </fieldset>
      {/if}
      <label class="args">
        <span>{t.args}</span>
        <input
          type="text"
          data-testid="launch-args"
          bind:value={argsText}
          placeholder={argsNow}
          spellcheck="false"
          autocomplete="off"
          disabled={!stored}
        />
      </label>
      <p class="hint">{t.argsHint}</p>
      <div class="row">
        <button
          data-testid="launch-args-save"
          disabled={busy || !stored || formatArgs(parseArgs(argsText)) === formatArgs(stored.args ?? [])}
          onclick={() => {
            const args = parseArgs(argsText);
            return set('args', args.length > 0 ? args : null);
          }}>{t.argsSave}</button
        >
      </div>
      {#if now(KEYS.args)}<p class="hint now" data-testid="setting-now" data-key={KEYS.args}>{now(KEYS.args)}</p>{/if}
      {#if steam}
        <div class="steam-option" data-testid="steam-option">
          <div class="row">
            <button data-testid="steam-option-copy" disabled={!launchOption} onclick={copyOption}>{t.steamOption}</button>
            {#if launchOption}<code data-testid="steam-option-text">{launchOption}</code>{/if}
          </div>
          <p class="hint" data-testid="steam-option-hint">{launchOption ? t.steamOptionHint : t.steamOptionPending}</p>
        </div>
      {/if}
    {:else}
      <ul class="list">
        <li class="setting" data-testid="setting" data-field="sync">
          <label class="row">
            <span class="grow">{t.sync}</span>
            <select
              data-testid="setting-sync"
              value={stored?.sync ?? 'default'}
              disabled={busy || !stored}
              onchange={(e) => set('sync', e.currentTarget.value === 'default' ? null : (e.currentTarget.value as SyncMode))}
            >
              <option value="default">{t.default}</option>
              <option value="msync">{t.syncValues.msync}</option>
              <option value="server">{t.syncValues.server}</option>
            </select>
          </label>
          {#if now(KEYS.sync)}<p class="hint now" data-testid="setting-now" data-key={KEYS.sync}>{now(KEYS.sync)}</p>{/if}
        </li>
        {#if steam}
          <li class="setting" data-testid="setting" data-field="steamLaunch">
            <label class="row">
              <span class="grow">{t.steamLaunch}</span>
              <select
                data-testid="setting-steamLaunch"
                value={stored?.steamLaunch ?? 'default'}
                disabled={busy || !stored}
                onchange={(e) => set('steamLaunch', e.currentTarget.value === 'default' ? null : (e.currentTarget.value as SteamLaunch))}
              >
                <option value="default">{t.default}</option>
                <option value="direct">{t.steamLaunchValues.direct}</option>
                <option value="applaunch">{t.steamLaunchValues.applaunch}</option>
              </select>
            </label>
            {#if now(KEYS.steamLaunch)}<p class="hint now" data-testid="setting-now" data-key={KEYS.steamLaunch}>{now(KEYS.steamLaunch)}</p>{/if}
          </li>
        {/if}
        {#if platforms.length > 1}
          <li class="setting" data-testid="setting" data-field="source">
            <label class="row">
              <span class="grow">{t.source}</span>
              <select
                data-testid="setting-source"
                value={stored?.source ?? 'default'}
                disabled={busy || !stored}
                onchange={(e) => set('source', e.currentTarget.value === 'default' ? null : (e.currentTarget.value as Platform))}
              >
                <option value="default">{t.default}</option>
                {#each platforms as p (p)}<option value={p}>{t.sourceValues[p]}</option>{/each}
              </select>
            </label>
          </li>
        {/if}
      </ul>
    {/if}
  </div>
  {/key}
</section>

<style>
  .settings {
    display: grid;
    gap: 0.6rem;
    margin-top: 0.9rem;
  }
  h3 {
    font-size: 0.85rem;
    margin: 0;
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem;
    border-bottom: 1px solid var(--line);
    padding-bottom: 0.35rem;
  }
  .tabs button {
    border: none;
    background: none;
    padding: 0.2rem 0.7rem;
    border-radius: 6px;
  }
  .tabs button.selected {
    background: var(--selection);
    font-weight: 600;
  }
  .panel {
    display: grid;
    gap: 0.6rem;
  }
  .setting p {
    margin: 0.15rem 0 0;
  }
  .now {
    font-size: 0.85em;
  }
  .chain {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 0.3rem;
  }
  .step {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.35rem 0.6rem;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--content-bg);
    cursor: grab;
  }
  .step.dragging {
    opacity: 0.5;
  }
  .grip {
    color: var(--text-2);
  }
  .learned {
    padding: 0.4rem 0.6rem;
    border-radius: 8px;
    background: var(--chip-bg);
  }
  .variants {
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 0.4rem 0.7rem;
    display: grid;
    gap: 0.3rem;
  }
  .args {
    display: grid;
    gap: 0.25rem;
  }
  .args input {
    font-family: ui-monospace, Menlo, monospace;
    padding: 0.25rem 0.4rem;
  }
  code {
    font-family: ui-monospace, Menlo, monospace;
    font-size: 0.8rem;
  }
  .steam-option {
    display: grid;
    gap: 0.3rem;
  }
  .steam-option p {
    margin: 0;
  }
</style>
