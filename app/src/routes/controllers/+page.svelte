<!-- /controllers (MILESTONES WP-4.8 task 2; kickoff task 2; M4 contracts D5): every pad macOS and
     the games see (`controllers_list`), with its battery and a warning when games see it twice, the
     per-pad connection (raw HID on, off or automatic; `controllers_set_raw_hid`, per HID model, and it
     reaches a pad once that prefix's Wine server restarts or the pad is replugged), and the controller
     test: inputs stream over a channel (`controllers_test`) and are shown per Windows slot
     (`InputEvent.pad` is `xinput-<n>` or `dinput-<n>`, never a `Pad.id`: XInput has no device
     identity to join a pad by; contract-changes "M4: WP-4.5" request 5), Stop ends the test session
     (`session_stop`), and the list is read again once it ended (Wine's view, the duplicate warning
     and the knobs come from the last test). inputtest vibrates an XInput pad on A. -->
<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { Channel } from '@tauri-apps/api/core';
  import { page } from '$app/state';
  import { commands, type InputEvent, type IpcError, type Pad, type SessionId } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';

  const t = strings.controllers;
  type Raw = 'auto' | 'on' | 'off';

  let pads = $state<Pad[] | null>(null);
  let error = $state<IpcError | null>(null);
  let session = $state<SessionId | null>(null);
  let busy = $state(false);
  /** The last value of each control, per Windows slot (`xinput-0`, `dinput-0`, …), from the last test. */
  let slots = $state<Record<string, Record<string, number>>>({});

  let testState = $derived(session ? core.ui.sessions[session]?.state.state : undefined);
  let testing = $derived(session !== null && testState !== 'exited');

  async function act(fn: () => Promise<void>) {
    error = null;
    try {
      await fn();
    } catch (e) {
      error = normalizeError(e);
    }
  }

  const load = () =>
    act(async () => {
      pads = await call(commands.controllersList());
    });

  onMount(() => void load());

  // The test session ended: the pads are read again (one may have connected or gone meanwhile).
  $effect(() => {
    if (session !== null && testState === 'exited')
      untrack(() => {
        session = null;
        void load();
      });
  });

  const rawOf = (p: Pad): Raw => (p.rawHid === true ? 'on' : p.rawHid === false ? 'off' : 'auto');

  const setRaw = (p: Pad, v: Raw) =>
    act(async () => {
      pads = await call(commands.controllersSetRawHid(p.id, v === 'auto' ? null : v === 'on'));
    });

  const start = () =>
    act(async () => {
      busy = true;
      slots = {};
      const ch = new Channel<InputEvent>();
      ch.onmessage = (ev) => {
        slots[ev.pad] = { ...(slots[ev.pad] ?? {}), [ev.control]: ev.valueMilli };
      };
      try {
        session = (await call(commands.controllersTest(ch))).session;
      } finally {
        busy = false;
      }
    });

  const stop = () =>
    act(async () => {
      if (session) await call(commands.sessionStop(session, 'graceful'));
    });

  const value = (milli: number) => (milli / 1000).toFixed(2);

  /** `pov_<n>` is the hat's angle in thousandths of a degree, -1 when centred. */
  const shown = (control: string, milli: number) =>
    control.startsWith('pov_') ? (milli < 0 ? t.hatCentred : fmt(t.hatAngle, { degrees: Math.round(milli / 1000) })) : value(milli);

  /** XInput slots first, then DirectInput, each by number; anything else last, by name. */
  const slotRank = (slot: string): [number, number, string] => {
    const m = /^(xinput|dinput)-(\d+)$/.exec(slot);
    return m ? [m[1] === 'xinput' ? 0 : 1, Number(m[2]), slot] : [2, 0, slot];
  };
  let slotOrder = $derived(
    Object.keys(slots).sort((a, b) => {
      const [ka, na, sa] = slotRank(a);
      const [kb, nb, sb] = slotRank(b);
      return ka - kb || na - nb || sa.localeCompare(sb);
    })
  );

  const slotLabel = (slot: string) => {
    const [kind, n] = slotRank(slot);
    return kind === 0 ? fmt(t.slotXinput, { n: n + 1 }) : kind === 1 ? fmt(t.slotDinput, { n: n + 1 }) : fmt(t.slotOther, { slot });
  };
</script>

<section class="page controllers" data-testid="page-controllers">
  <h1>{t.title}</h1>
  <p class="intro">{t.intro}</p>
  {#if error}<ErrorNotice {error} info={core.info} route={page.url.pathname} onretry={load} />{/if}

  <div class="row">
    {#if testing}
      <button data-testid="controllers-stop" onclick={stop}>{t.stop}</button>
      <span class="hint" role="status">{t.testing}</span>
    {:else}
      <button class="primary" data-testid="controllers-test" disabled={busy || !pads || pads.length === 0} onclick={start}>{t.test}</button>
      <button data-testid="controllers-refresh" onclick={load}>{t.refresh}</button>
    {/if}
  </div>
  <p class="hint">{t.rumble}</p>

  {#if pads && pads.length === 0}
    <p class="hint" data-testid="controllers-empty">{t.empty}</p>
  {:else if pads}
    <ul class="list">
      {#each pads as p (p.id)}
        <li class="card pad" data-testid="pad" data-pad={p.id} data-duplicate={p.duplicate} data-raw={rawOf(p)}>
          <div class="row">
            <strong class="grow">{p.name}</strong>
            {#if p.batteryPercent !== null}<span class="chip">{fmt(t.battery, { percent: p.batteryPercent })}</span>{/if}
            <span class="chip" class:ok={p.seenByMacos} class:warn={!p.seenByMacos}>{p.seenByMacos ? t.seenByMacos : t.notSeenByMacos}</span>
            <span class="chip" class:ok={p.seenByWine} class:warn={!p.seenByWine}>{p.seenByWine ? t.seenByGames : t.notSeenByGames}</span>
          </div>
          {#if p.duplicate}<p class="warn-text" data-testid="pad-duplicate">{t.duplicate}</p>{/if}
          <label class="row">
            <span class="grow">{t.rawHid}</span>
            <select data-testid="pad-raw" value={rawOf(p)} disabled={testing} onchange={(e) => setRaw(p, e.currentTarget.value as Raw)}>
              <option value="auto">{t.rawHidValues.auto}</option>
              <option value="on">{t.rawHidValues.on}</option>
              <option value="off">{t.rawHidValues.off}</option>
            </select>
          </label>
        </li>
      {/each}
    </ul>
    <p class="hint" data-testid="pad-raw-note">{t.rawHidNote}</p>
  {/if}

  {#if testing || slotOrder.length > 0}
    <section class="wine-sees" data-testid="wine-slots" aria-labelledby="wine-sees-title">
      <h2 id="wine-sees-title">{t.wineSees}</h2>
      <p class="hint">{t.wineSeesIntro}</p>
      {#if slotOrder.length === 0}
        <p class="hint" data-testid="slots-empty">{t.noInput}</p>
      {:else}
        <ul class="list">
          {#each slotOrder as slot (slot)}
            {@const seen = slots[slot] ?? {}}
            {@const controls = Object.entries(seen).filter(([c]) => c !== 'connected')}
            <li class="card slot" data-testid="slot" data-slot={slot} data-count={controls.length}>
              <div class="row">
                <strong class="grow">{slotLabel(slot)}</strong>
                {#if seen.connected !== undefined}
                  <span class="chip" class:ok={seen.connected !== 0} class:warn={seen.connected === 0} data-testid="slot-connected"
                    >{seen.connected !== 0 ? t.slotConnected : t.slotDisconnected}</span
                  >
                {/if}
              </div>
              <p class="hint inputs" data-testid="slot-inputs">
                {#if controls.length === 0}{t.noInput}{:else}{controls
                    .map(([control, v]) => fmt(t.input, { control, value: shown(control, v) }))
                    .join(' · ')}{/if}
              </p>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
</section>

<style>
  .pad,
  .slot {
    display: grid;
    gap: 0.4rem;
  }
  .pad p,
  .slot p {
    margin: 0;
  }
  .wine-sees {
    margin-top: 1.5rem;
  }
  .wine-sees h2 {
    font-size: 1.05em;
    margin: 0 0 0.25rem;
  }
  .warn-text {
    color: var(--warn);
  }
  .inputs {
    font-family: ui-monospace, Menlo, monospace;
    font-size: 0.85em;
  }
</style>
