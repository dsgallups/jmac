// `ui-m4`: WP-4.8's self-test (MILESTONES WP-4.8 accept), on FakeCore inside the real WKWebView,
// run once per scenario (contracts C11, H1):
// - `WINTOMAC_FAKE_SCENARIO=m4`: library badges (anti-cheat, launcher, stale, hand-off); a blocking
//   flag instead of Play; "Needs attention" with what was tried; "Open in steamac" and "Play in
//   Steam" (each the title's main action, with no Play or Get beside it); Play on Fallout Shelter falls back once (the toast), the Game Mode chip follows every
//   edge (on → paused → on), and the learned winner heads the chain afterwards; the settings tabs
//   send the whole layer back; /storage's disks and folders; /settings' ProtonDB setting and
//   folders; /diagnostics' canary matrix and frame chart (SVG, no inline style); /engines' D3DMetal
//   wizard (opens Apple's page, never downloads); /controllers' pads and input test.
// - `WINTOMAC_FAKE_SCENARIO=m4-readonly`: the disk-full notice and /storage banner, and a writing
//   job that ends with no space, shown with the core's numbers.
// The scenario is told apart by the core's read-only state (the snapshot's `coreReadOnly` notice).
import { commands, type CoreEvent, type GameModeState, type SelftestConfig, type SelftestReport } from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { call } from '#lib/ipc.ts';
import { jobOrigins } from '#lib/joborigins.svelte.ts';
import { playControl } from '#lib/playcontrol.svelte.ts';
import { activeJobs } from '#lib/reduce.ts';
import { rendererLabel } from '#lib/renderer.ts';
import { gameHref } from '#lib/routes.ts';
import { strings } from '#lib/strings/index.ts';
import { toasts } from '#lib/toasts.svelte.ts';
import { Checker, expectThat, waitFor } from './checker.ts';
import type { Nav } from './index.ts';

/** The suite reports within this, well before the app's 105 s watchdog and the gate's 120 s alarm. */
export const M4_BUDGET_MS = 90_000;

const SHELTER = 'steam:588430';
const LINUX = 'steam:3000001';
const EXHAUSTED = 'steam:3000003';
const ANTICHEAT = 'steam:3000004';
const MAC = 'steam:3000005';

function one(selector: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(selector);
}

function all(selector: string): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>(selector));
}

async function idle(): Promise<void> {
  await waitFor(() => activeJobs(core.ui).length === 0, 10_000, 'no running jobs');
  await waitFor(() => Object.values(core.ui.sessions).every((s) => s.state.state === 'exited'), 10_000, 'no running sessions');
}

async function openGame(nav: Nav, id: string, ready = '[data-testid="game-title"]'): Promise<void> {
  await nav.goto(gameHref(id));
  await waitFor(() => one(`[data-testid="page-game"][data-game="${id}"] ${ready}`), 5000, `the page of ${id}`);
}

/** Sets a `<select>` and tells Svelte. */
function choose(el: HTMLElement | null, value: string): void {
  expectThat(el instanceof HTMLSelectElement, 'not a select');
  el.value = value;
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

function tab(name: string): void {
  const t = one(`[data-testid="settings-tab"][data-tab="${name}"]`);
  expectThat(t, `no ${name} tab`);
  t.click();
}

export async function m4Suite(cfg: SelftestConfig, nav: Nav): Promise<SelftestReport> {
  const c = new Checker({ budgetMs: M4_BUDGET_MS });
  jobOrigins.clear();
  playControl.reset();
  toasts.clear();

  const ready = await c.check('core-connected', async () => {
    void core.connect();
    await waitFor(() => core.status === 'ready' || core.status === 'failed', 8000, 'the core connection');
    expectThat(core.status === 'ready', `connect failed: ${core.error?.kind}: ${core.error?.message}`);
    expectThat(core.contractOk, `contract ${core.info?.contractVersion}`);
    expectThat(cfg.fakeCore && core.info?.fakeCore === true, 'the ui-m4 suite needs WINTOMAC_FAKE_CORE=1');
    return `FakeCore, contract ${core.info?.contractVersion}`;
  });
  if (!ready) return c.report('ui-m4');

  const readOnly = core.ui.readOnly;
  c.notes.push(`scenario: ${readOnly ? 'm4-readonly' : 'm4'}`);
  return readOnly ? readOnlySuite(c, nav) : m4World(c, nav);
}

async function readOnlySuite(c: Checker, nav: Nav): Promise<SelftestReport> {
  await c.check('readonly-notice', async () => {
    await nav.goto('/library');
    const n = await waitFor(() => one('[data-testid="notice"][data-code="coreReadOnly"]'), 5000, 'the disk-full notice');
    expectThat(n.textContent?.includes(strings.notice.coreReadOnly.title), `notice "${n.textContent}"`);
    await nav.goto('/storage');
    const b = await waitFor(() => one('[data-testid="storage-readonly"]'), 5000, 'the /storage banner');
    expectThat(!one('[data-testid="storage-low"]'), 'both banners shown');
    return `notice and banner: "${b.textContent}"`;
  });

  await c.check(
    'readonly-refuses-writes',
    async () => {
      // A writing job ends with no space before it does anything; /downloads shows Storage.
      const { job } = await call(commands.steamLibraryRefresh());
      const j = await waitFor(() => {
        const x = core.ui.jobs[job];
        return x && (x.status === 'interrupted' || x.status === 'failed' || x.status === 'succeeded') ? x : null;
      }, 8000, `job ${job} to end`);
      expectThat(j.status !== 'succeeded', 'a writing job succeeded on a read-only core');
      expectThat(j.error?.kind === 'noSpace', `error ${j.error?.kind}`);
      await nav.goto('/downloads');
      const path = await waitFor(() => one(`[data-testid="job-failure"][data-job="${job}"]`), 5000, 'the failure path');
      expectThat(path.dataset.action === 'openStorage', `action ${path.dataset.action}`);
      return `job ${job} ${j.status} with noSpace; /downloads offers Storage`;
    },
    15_000
  );
  return c.report('ui-m4');
}

async function m4World(c: Checker, nav: Nav): Promise<SelftestReport> {
  await c.check('library-badges', async () => {
    await nav.goto('/library');
    const badges = async (id: string) => {
      const tile = await waitFor(() => one(`[data-testid="game-tile"][data-game="${id}"]`), 5000, `the tile of ${id}`);
      return Array.from(tile.querySelectorAll<HTMLElement>('[data-testid="tile-badge"]')).map((b) => b.dataset.badge);
    };
    const ac = await badges(ANTICHEAT);
    expectThat(['anticheat', 'launcher', 'stale'].every((b) => ac.includes(b)), `anti-cheat game badges ${ac.join()}`);
    const linux = await badges(LINUX);
    expectThat(linux.includes('handler'), `Linux-only badges ${linux.join()}`);
    const mac = await badges(MAC);
    expectThat(mac.includes('handler'), `Mac-native badges ${mac.join()}`);
    return `anti-cheat ${ac.join('+')}; Linux-only ${linux.join()}; Mac-native ${mac.join()}`;
  });

  await c.check('blocked-game', async () => {
    await openGame(nav, ANTICHEAT);
    const blocked = await waitFor(() => one('[data-testid="play-blocked"]'), 3000, 'the blocking flag');
    expectThat(!one('[data-testid="play-button"]'), 'Play shown on a blocked game');
    const launcher = one('[data-testid="launcher"]')?.textContent;
    expectThat(launcher === 'Needs Ubisoft Connect', `launcher "${launcher}"`);
    expectThat(one('[data-testid="staleness"]'), 'no staleness badge');
    await waitFor(() => one('[data-testid="anticheat-support"][data-support="notSupported"]'), 3000, 'anti-cheat support');
    await waitFor(() => one('[data-testid="protondb"][data-pending="true"]'), 3000, "ProtonDB's pending live hint");
    return `"${blocked.textContent?.trim()}"; ${launcher}`;
  });

  await c.check('needs-attention', async () => {
    await openGame(nav, EXHAUSTED);
    const card = await waitFor(() => one('[data-testid="attention"]'), 3000, 'the attention card');
    const tried = all('[data-testid="attention-attempt"]').map((a) => a.dataset.renderer);
    expectThat(tried.length === 3, `attempts ${tried.join()}`);
    expectThat(one('[data-testid="attention-retry"]') && one('[data-testid="attention-forget"]') && one('[data-testid="attention-copy"]'), 'actions');
    one('[data-testid="attention-forget"]')?.click();
    await waitFor(() => one('[data-testid="attention-note"]'), 3000, 'Forget What Was Learned to answer');
    return `${card.dataset.attempts} attempts (${tried.join(' → ')}); Forget answered`;
  });

  await c.check('hand-off', async () => {
    await openGame(nav, LINUX, '[data-testid="handoff-button"]');
    expectThat(!one('[data-testid="play-button"]'), 'Play shown on a Linux-only title with steamac');
    const label = one('[data-testid="handoff-button"]')?.textContent;
    expectThat(label === strings.game.handOff.steamac, `label "${label}"`);
    one('[data-testid="handoff-button"]')?.click();
    const note = await waitFor(() => one('[data-testid="handoff-note"]'), 3000, 'the hand-off answer');
    await openGame(nav, MAC, '[data-testid="handoff-button"]');
    const macButton = one('[data-testid="handoff-button"]');
    const mac = macButton?.textContent;
    expectThat(mac === strings.game.handOff.nativeSteam, `Mac-native label "${mac}"`);
    // The Mac build wins (DECISIONS): no Get for its Windows build, which the core would refuse.
    expectThat(macButton?.classList.contains('primary'), 'Play in Steam is not the main action');
    expectThat(!one('[data-testid="play-button"]'), 'Get shown on the Mac-native title');
    return `${label} → "${note.textContent}"; ${mac}, no Get`;
  });

  await c.check(
    'fallback-toast-gamemode-learned',
    async () => {
      await idle();
      await openGame(nav, SHELTER, '[data-testid="play-button"]');
      const edges: GameModeState[] = [];
      const followed: boolean[] = [];
      const off = core.onEvent((ev: CoreEvent) => {
        if (ev.type !== 'session' || ev.kind !== 'gameMode') return;
        edges.push(ev.gameMode);
        const s = core.ui.sessions[ev.session]?.state;
        followed.push(s?.state === 'running' && s.gameMode === ev.gameMode);
      });
      let title = '';
      try {
        one('[data-testid="play-button"]')?.click();
        const toast = await waitFor(() => one('[data-testid="toast"][data-kind="fallback"]'), 5000, 'the fallback toast');
        title = toast.querySelector('[data-testid="toast-title"]')?.textContent?.trim() ?? '';
        expectThat(title === `Switched to ${rendererLabel('dxvk-macos-1.10.3')}`, `toast "${title}"`);
        await waitFor(() => edges.length >= 3, 5000, 'three Game Mode edges');
        await idle();
      } finally {
        off();
      }
      expectThat(edges.slice(0, 3).join() === 'on,paused,on', `edges ${edges.join(' → ')}`);
      expectThat(followed.every((x) => x), `the chip's state lagged an edge (${followed.join()})`);
      // The learned winner heads the chain on the next visit.
      await nav.goto('/library');
      await openGame(nav, SHELTER, '[data-testid="learned"]');
      const chip = one('[data-testid="renderer-chip"]')?.textContent?.trim();
      expectThat(chip === rendererLabel('dxvk-macos-1.10.3'), `renderer chip "${chip}"`);
      return `toast "${title}"; Game Mode ${edges.join(' → ')}; learned ${one('[data-testid="learned"]')?.dataset.renderer}`;
    },
    20_000
  );

  await c.check(
    'settings-tabs',
    async () => {
      const adv = one('[data-testid="advanced"]');
      expectThat(adv instanceof HTMLDetailsElement, 'no Advanced');
      adv.open = true;
      adv.dispatchEvent(new Event('toggle'));
      await waitFor(() => one('[data-testid="setting-hud"]'), 5000, 'the Display tab');
      const hud = (one('[data-testid="setting-hud"]') as HTMLSelectElement).value;
      const fps = (one('[data-testid="setting-maxFps"]') as HTMLSelectElement).value;
      expectThat(hud === 'on' && fps === '60', `stored hud ${hud}, maxFps ${fps}`);
      tab('input');
      choose(await waitFor(() => one('[data-testid="setting-cursorClipping"]'), 3000, 'the Input tab'), 'on');
      await waitFor(() => one('[data-testid="settings-note"]'), 3000, 'the change to save');
      const after = await call(commands.gameOverridesGet(SHELTER));
      expectThat(after.cursorClipping === true && after.hud === true && after.maxFps === 60, `stored ${JSON.stringify(after)}`);
      tab('graphics');
      await waitFor(() => all('[data-testid="chain-step"]').length > 1, 3000, 'the chain');
      const before = all('[data-testid="chain-step"]').map((s) => s.dataset.renderer);
      (all('[data-testid="chain-down"]')[0] as HTMLButtonElement).click();
      await waitFor(() => all('[data-testid="chain-step"]')[0]?.dataset.renderer === before[1], 3000, 'Move Down');
      one('[data-testid="chain-save"]')?.click();
      const saved = await waitFor(
        () => one('[data-testid="chain-reset"]') && !(one('[data-testid="chain-reset"]') as HTMLButtonElement).disabled,
        3000,
        'the saved order'
      );
      expectThat(saved, 'order not saved');
      const stored = await call(commands.gameOverridesGet(SHELTER));
      expectThat(stored.chain?.[0] === before[1], `stored chain ${stored.chain?.join()}`);
      one('[data-testid="chain-reset"]')?.click();
      tab('launch');
      const variant = await waitFor(() => one('[data-testid="launch-variant"][data-index="1"] input'), 3000, 'the launch variants');
      expectThat((variant as HTMLInputElement).checked, 'the stored launch variant is not selected');
      expectThat(one('[data-testid="steam-option"]'), 'no Steam launch option');
      return `Display hud=${hud} fps=${fps}; Input cursor clipping saved with the rest; chain ${before.join(',')} → ${stored.chain?.join(',')}; variant 1`;
    },
    15_000
  );

  await c.check('storage-and-folders', async () => {
    await nav.goto('/storage');
    const volumes = await waitFor(() => (all('[data-testid="storage-volume"]').length >= 2 ? all('[data-testid="storage-volume"]') : null), 5000, 'two disks');
    const folders = await waitFor(() => (all('[data-testid="library-folder"]').length >= 3 ? all('[data-testid="library-folder"]') : null), 5000, 'three folders');
    const gone = folders.filter((f) => f.dataset.connected === 'false').length;
    expectThat(gone === 1, `${gone} disconnected folders`);
    await nav.goto('/settings');
    const box = await waitFor(() => one('[data-testid="setting-protondbOnline"]'), 5000, 'the ProtonDB setting');
    expectThat(!(box as HTMLInputElement).checked, 'ProtonDB online is on for a non-production root');
    await waitFor(() => all('[data-testid="library-folder"]').length >= 3 && one('[data-testid="folder-add"]'), 5000, 'the folders on /settings');
    return `${volumes.length} disks, ${folders.length} folders (${gone} not connected); ProtonDB online off`;
  });

  await c.check('diagnostics', async () => {
    const rows = await call(commands.canaryReports());
    await nav.goto('/diagnostics');
    await waitFor(() => all('[data-testid="canary-row"]').length === rows.length && rows.length > 0, 5000, `${rows.length} canary rows`);
    const session = await waitFor(() => one(`[data-testid="diag-session"] [data-testid="diag-frames"]`), 3000, 'a session');
    session.click();
    const chart = await waitFor(() => one('[data-testid="frame-chart"]'), 5000, 'the frame chart');
    expectThat(Number(chart.dataset.points) > 0, `points ${chart.dataset.points}`);
    expectThat(chart.dataset.steady === 'true' && one('[data-testid="frames-steady"]'), 'no steady frame');
    expectThat(chart.querySelectorAll('[style]').length === 0, 'an inline style in the chart');
    const line = one('[data-testid="frames-line"]');
    expectThat(line && (line as unknown as SVGGraphicsElement).getBBox().width > 0, 'the line has no width');
    return `${rows.length} canary rows; a chart of ${chart.dataset.points} points, ${one('[data-testid="frames-steady"]')?.textContent?.trim()}`;
  });

  await c.check('engines-wizard', async () => {
    await nav.goto('/engines');
    await waitFor(() => all('[data-testid="wizard-step"]').length === 3, 5000, 'the three steps');
    one('[data-testid="d3dmetal-open-apple"]')?.click();
    one('[data-testid="d3dmetal-look"]')?.click();
    await waitFor(() => one('[data-testid="d3dmetal-found"]') || one('[data-testid="d3dmetal-not-found"]'), 3000, 'Look in Downloads to answer');
    const errors = all('[data-testid="page-engines"] [data-testid="error-notice"]').map((e) => e.textContent?.trim());
    expectThat(errors.length === 0, `errors on /engines: ${errors.join(' | ')}`);
    return 'Open Apple’s Page and Look in Downloads answered';
  });

  await c.check(
    'controllers',
    async () => {
      await idle();
      await nav.goto('/controllers');
      const pads = await waitFor(() => (all('[data-testid="pad"]').length >= 2 ? all('[data-testid="pad"]') : null), 5000, 'two pads');
      expectThat(one('[data-testid="pad-duplicate"]'), 'no duplicate warning');
      // The test is a session of its own (no game); events carry no title, so it is the new one.
      const before = new Set(Object.keys(core.ui.sessions));
      one('[data-testid="controllers-test"]')?.click();
      // Per Windows slot (WP-4.5 request 5): FakeCore streams `xinput-0` and `dinput-0`, never a pad id.
      await waitFor(
        () => all('[data-testid="slot"]').filter((s) => /^(xinput|dinput)-\d+$/.test(s.dataset.slot ?? '') && Number(s.dataset.count) > 0).length >= 2,
        5000,
        'inputs in an XInput and a DirectInput slot'
      );
      await waitFor(
        () => Object.values(core.ui.sessions).some((s) => !before.has(s.id) && s.game === null && s.state.state === 'exited'),
        8000,
        'the test session to end'
      );
      await waitFor(() => one('[data-testid="controllers-test"]') && !one('[data-testid="controllers-stop"]'), 5000, 'Test Controllers again');
      return `${pads.length} pads; inputs in ${all('[data-testid="slot"]').length} slots; the list again after the test`;
    },
    15_000
  );

  return c.report('ui-m4');
}
