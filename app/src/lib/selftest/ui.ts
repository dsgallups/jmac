// `ui`: the shell's self-test (MILESTONES WP-0.6 and WP-1.9, M1 exit criterion 8), run on FakeCore
// inside the real WKWebView. It proves the shell end to end: the typed commands, the event-bus
// Channel reduced into the stores, the scripted library on screen, typed errors with catalog copy,
// the sidebar's sections, the native menu bar and its actions, the Dock badge, /welcome with every
// failure path, /engines, /downloads, the /storage and /diagnostics skeletons, and the root error
// boundary.
import {
  CONTRACT_VERSION,
  commands,
  type CoreEvent,
  type JobEvent,
  type SelftestConfig,
  type SelftestReport
} from '#lib/bindings.ts';
import { appEvents } from '#lib/appevents.svelte.ts';
import { boundary } from '#lib/boundary.svelte.ts';
import { core } from '#lib/core.svelte.ts';
import { CommandError, call, normalizeError } from '#lib/ipc.ts';
import { activeJobs } from '#lib/reduce.ts';
import { shell } from '#lib/shell.svelte.ts';
import { ERROR_KINDS, NOTICE_CODES, copyForError, errorCopy, failureCopy, noticeCopy } from '#lib/strings/index.ts';
import { FAILURE_ACTION, doctorFailure, type FailureKind } from '#lib/welcome.ts';
import { boom } from './boom.svelte.ts';
import { Checker, expectThat, waitFor, waitForAsync } from './checker.ts';
import type { Nav } from './index.ts';

const UNKNOWN_GAME = 'local:00000000-0000-4000-8000-0000000000ff';

function tiles(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>('[data-testid="game-tile"]'));
}

function all(selector: string): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>(selector));
}

function one(selector: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(selector);
}

/** The sidebar sections and the page each one opens (§16.2). */
const SECTIONS = ['library', 'downloads', 'engines', 'storage', 'diagnostics', 'settings'] as const;

/** §16.1 "Native menu bar": the app's own items, by menu. */
const MENU_ITEMS: Array<[string, string, string]> = [
  ['jmac', 'settings', 'Settings…'],
  ['File', 'add-game', 'Add Game…'],
  ['File', 'run-installer', 'Run Installer…'],
  ['Library', 'library-refresh', 'Refresh'],
  ['Library', 'library-find', 'Find'],
  ['Help', 'copy-diagnostics', 'Copy Diagnostics']
];

const FAILURE_KINDS: FailureKind[] = ['macos', 'apfs', 'rosetta', 'lowSpace', 'network', 'pruned', 'interrupted'];

/** Waits until no job is queued or running (the Dock badge counts every active job). */
async function idle(): Promise<void> {
  await waitFor(() => activeJobs(core.ui).length === 0, 10_000, 'no running jobs');
}

/** The suite reports within this, well before the app's 60 s watchdog. */
export const UI_BUDGET_MS = 50_000;

export async function uiSuite(cfg: SelftestConfig, nav: Nav): Promise<SelftestReport> {
  const c = new Checker({ budgetMs: UI_BUDGET_MS });

  await c.check('core-connected', async () => {
    void core.connect();
    await waitFor(() => core.status === 'ready' || core.status === 'failed', 8000, 'the core connection');
    expectThat(core.status === 'ready', `connect failed: ${core.error?.kind}: ${core.error?.message}`);
    return `subscribed; snapshot contract ${core.ui.contractVersion}`;
  });

  await c.check('contract-version', async () => {
    const info = core.info;
    expectThat(info, 'no app_info');
    expectThat(info.contractVersion === CONTRACT_VERSION, `app_info ${info.contractVersion} != ui ${CONTRACT_VERSION}`);
    expectThat(core.ui.contractVersion === CONTRACT_VERSION, `snapshot ${core.ui.contractVersion}`);
    expectThat(core.contractOk, 'contractOk is false');
    return `contract ${CONTRACT_VERSION} (app ${info.version}, ${info.build})`;
  });

  const fake = await c.check('fake-core', async () => {
    const info = core.info;
    expectThat(cfg.fakeCore, 'the ui suite needs WINTOMAC_FAKE_CORE=1');
    expectThat(info?.fakeCore === true && info.dataKind === 'fake', `app_info says fakeCore=${info?.fakeCore}`);
    await waitFor(() => document.querySelector('[data-testid="fake-core"]'), 3000, 'the demo-data badge');
    return 'FakeCore, demo-data badge shown';
  });
  if (!fake) {
    c.notes.push('skipped the FakeCore checks');
    return c.report('ui');
  }

  await c.check('library-renders', async () => {
    const page = await call(commands.gamesList({ search: null, filters: [], offset: 0, limit: 0 }));
    expectThat(page.total > 0 && page.games.length === page.total, `games_list returned ${page.games.length}/${page.total}`);
    await nav.goto('/library');
    await waitFor(() => tiles().length === page.games.length, 5000, `${page.games.length} game tiles`);
    const shown = tiles().map((t) => t.querySelector('h2')?.textContent ?? '');
    for (const g of page.games) expectThat(shown.includes(g.title), `tile for "${g.title}" missing (shown: ${shown.join(', ')})`);
    const count = document.querySelector('[data-testid="library-count"]')?.textContent ?? '';
    expectThat(count.startsWith(String(page.total)), `count shows "${count}"`);
    return `${shown.length} tiles: ${shown.join(', ')}`;
  });

  await c.check(
    'job-events',
    async () => {
      const seen: JobEvent[] = [];
      const off = core.onEvent((ev: CoreEvent) => {
        if (ev.type === 'job') seen.push(ev);
      });
      try {
        const { job } = await call(commands.steamLibraryRefresh());
        const mine = () => seen.filter((e) => e.job === job);
        await waitFor(
          () => mine().some((e) => e.kind === 'finished' || e.kind === 'failed' || e.kind === 'cancelled'),
          15_000,
          `job ${job} to end`
        );
        const evs = mine();
        const kinds = evs.map((e) => e.kind);
        expectThat(kinds[0] === 'started', `first event ${kinds[0]}`);
        expectThat(kinds.at(-1) === 'finished', `last event ${kinds.at(-1)}`);
        expectThat(kinds.includes('progress'), 'no progress event');
        expectThat(core.ui.jobs[job]?.status === 'succeeded', `store says ${core.ui.jobs[job]?.status}`);
        await nav.goto('/downloads');
        await waitFor(
          () => document.querySelector(`[data-testid="job-row"][data-job="${job}"][data-status="succeeded"]`),
          5000,
          `the Downloads row of job ${job}`
        );
        return `job ${job}: ${evs.length} events (${[...new Set(kinds)].join(' → ')}), shown as done`;
      } finally {
        off();
      }
    },
    20_000
  );

  await c.check('typed-error', async () => {
    const r = await commands.gameGet(UNKNOWN_GAME);
    expectThat(r.status === 'error', 'game_get of an unknown game succeeded');
    const e = normalizeError(r.error);
    expectThat(e.kind === 'notFound' && !e.notImplemented, `got ${e.kind}`);
    const copy = copyForError(e);
    expectThat(copy.title && copy.body && copy.action, 'no copy for notFound');
    return `${e.kind} → "${copy.title}" / "${copy.action}"`;
  });

  await c.check('framework-error', async () => {
    try {
      await call(commands.gameGet('not a game id'));
    } catch (e) {
      expectThat(e instanceof CommandError, `not a CommandError: ${String(e)}`);
      expectThat(e.error.kind === 'invalidInput', `got ${e.error.kind}: ${e.error.message}`);
      return `invalidInput: ${e.error.message.slice(0, 80)}`;
    }
    throw new Error('an invalid game id was accepted');
  });

  await c.check('input-dto', async () => {
    const before = await call(commands.settingsGet());
    const after = await call(commands.settingsSet({ verboseLogs: !before.verboseLogs }));
    expectThat(after.verboseLogs === !before.verboseLogs, 'settings_set did not apply');
    const restored = await call(commands.settingsSet({ verboseLogs: before.verboseLogs }));
    expectThat(restored.verboseLogs === before.verboseLogs, 'settings_set did not restore');
    return 'a partial SettingsPatch round-trips';
  });

  await c.check('strings', async () => {
    for (const k of ERROR_KINDS) expectThat(errorCopy[k]?.title && errorCopy[k]?.action, `no copy for error ${k}`);
    for (const n of NOTICE_CODES) expectThat(noticeCopy[n]?.title && noticeCopy[n]?.action, `no copy for notice ${n}`);
    return `${ERROR_KINDS.length} error kinds, ${NOTICE_CODES.length} notice codes`;
  });

  await c.check('shell-sections', async () => {
    const links = all('nav.sidebar a[data-testid^="nav-"]').map((a) => a.dataset.testid);
    for (const id of SECTIONS) expectThat(links.includes(`nav-${id}`), `no sidebar link for ${id} (have ${links.join(', ')})`);
    for (const id of SECTIONS) {
      const link = one(`[data-testid="nav-${id}"]`);
      expectThat(link, `nav-${id}`);
      link.click();
      await waitFor(() => one(`[data-testid="page-${id}"]`), 5000, `the ${id} page`);
      expectThat(link.getAttribute('aria-current') === 'page', `nav-${id} is not marked current`);
    }
    return `${SECTIONS.length} sections open from the sidebar`;
  });

  await c.check('native-menu', async () => {
    const probe = await call(commands.selftestProbe());
    for (const [submenu, id, text] of MENU_ITEMS) {
      const e = probe.menu.find((m) => m.id === id);
      expectThat(e, `menu item ${id} missing (have ${probe.menu.map((m) => m.id).join(', ')})`);
      expectThat(e.text === text && e.submenu === submenu, `${id} is "${e.submenu} ▸ ${e.text}"`);
    }
    const seen = appEvents.menuSeen.length;
    await call(commands.selftestMenu('settings'));
    await waitFor(() => one('[data-testid="page-settings"]'), 5000, 'Settings… to open /settings');
    await call(commands.selftestMenu('find'));
    await waitFor(
      () => one('[data-testid="page-library"]') && document.activeElement === one('[data-testid="library-search"]'),
      5000,
      'Find to focus the library search'
    );
    // In a self-test the open panel never shows (pick_path answers null): nothing is added.
    await call(commands.selftestMenu('addGame'));
    await call(commands.selftestMenu('copyDiagnostics'));
    await waitFor(() => one('[data-testid="shell-message"]'), 5000, 'Copy Diagnostics to answer');
    await waitFor(() => appEvents.menuSeen.length >= seen + 4, 3000, 'four menu events');
    const got = appEvents.menuSeen.slice(seen);
    expectThat(got.join() === 'settings,find,addGame,copyDiagnostics', `menu events ${got.join()}`);
    expectThat(!shell.error, `a menu action failed: ${shell.error?.kind}: ${shell.error?.message}`);
    shell.message = null;
    return `${MENU_ITEMS.length} items installed; settings, find, addGame, copyDiagnostics performed`;
  });

  await c.check(
    'dock-badge',
    async () => {
      await idle();
      const before = await call(commands.selftestProbe());
      expectThat(before.dockBadge === null && !before.dockBar, `badge "${before.dockBadge}" with nothing running`);
      const { job } = await call(commands.steamLibraryRefresh());
      const during = await call(commands.selftestProbe());
      expectThat(during.dockBadge === '1' && during.dockBar, `badge "${during.dockBadge}", bar ${during.dockBar} while job ${job} runs`);
      const sidebar = one('[data-testid="downloads-badge"]')?.textContent;
      await waitFor(() => core.ui.jobs[job]?.status === 'succeeded', 10_000, `job ${job}`);
      const after = await waitForAsync(
        async () => {
          const p = await call(commands.selftestProbe());
          return p.dockBadge === null && !p.dockBar ? p : null;
        },
        5000,
        'the Dock badge to clear'
      );
      return `badge "1" (sidebar "${sidebar ?? '-'}") while job ${job} ran, cleared after (${JSON.stringify(after.dockBadge)})`;
    },
    20_000
  );

  await c.check(
    'welcome',
    async () => {
      await nav.goto('/welcome');
      const report = await call(commands.doctor());
      await waitFor(() => one('[data-testid="step-check"][data-status="done"]'), 8000, 'the system check');
      const checks = all('[data-testid="doctor-check"]');
      expectThat(checks.length === report.checks.length, `${checks.length} checks shown, doctor has ${report.checks.length}`);
      await waitFor(() => one('[data-testid="step-engine"][data-status="done"]'), 5000, 'the installed engine');
      const parts = all('[data-testid="engine-part"]').length;
      one('[data-testid="graphics-run"]')?.click();
      await waitFor(() => one('[data-testid="step-graphics"][data-status="done"]'), 10_000, 'the graphics check');
      await waitFor(() => one('[data-testid="steam-signed-in"]'), 3000, 'the Steam sign-in state');
      // Downloads is read only when asked (M4.5 G10): the D3DMetal step looks on Look in Downloads.
      const plain = all('[data-testid="welcome-check"]').length;
      expectThat(plain === 4, `${plain} plain checks shown`);
      one('[data-testid="d3dmetal-look"]')?.click();
      await waitFor(() => one('[data-testid="d3dmetal-found"]'), 3000, 'the D3DMetal disk image');
      const finish = one('[data-testid="welcome-finish"]') as HTMLButtonElement | null;
      expectThat(finish && !finish.disabled, 'Start Playing is disabled');
      finish.click();
      await waitFor(() => one('[data-testid="page-library"]'), 5000, 'the library after Start Playing');
      return `${checks.length} checks ok, engine (${parts} parts) installed, graphics checked, Steam and D3DMetal shown`;
    },
    25_000
  );

  await c.check('failure-paths', async () => {
    for (const [id, kind] of [
      ['macos', 'macos'],
      ['apfs', 'apfs'],
      ['rosetta', 'rosetta'],
      ['space', 'lowSpace'],
      ['network', 'network']
    ] as const) {
      const f = doctorFailure({
        checks: [{ id, status: 'fail', message: 'x' }],
        installed: 0,
        leaks: [],
        stagingLeftovers: 0,
        reindexed: null,
        killed: null
      });
      expectThat(f?.kind === kind, `check ${id} → ${f?.kind}`);
    }
    await nav.goto('/selftest/failures');
    await waitFor(() => all('[data-testid="failure"]').length === FAILURE_KINDS.length, 5000, 'every failure path');
    for (const panel of all('[data-testid="failure"]')) {
      const kind = panel.dataset.kind as FailureKind;
      const buttons = panel.querySelectorAll('button');
      expectThat(buttons.length === 1, `${kind}: ${buttons.length} actions`);
      const title = panel.querySelector('[data-testid="failure-title"]')?.textContent;
      expectThat(title === failureCopy[kind].title, `${kind}: title "${title}"`);
      expectThat(buttons[0]?.textContent === failureCopy[kind].action, `${kind}: action "${buttons[0]?.textContent}"`);
      expectThat(FAILURE_ACTION[kind], `${kind}: no action`);
      buttons[0]?.click();
    }
    await waitFor(
      () => one('[data-testid="failures-clicked"]')?.textContent === FAILURE_KINDS.join(','),
      3000,
      'every action to respond'
    );
    const low = one('[data-testid="failure"][data-kind="lowSpace"] [data-testid="failure-body"]')?.textContent ?? '';
    expectThat(low.includes('5.5 GB') && low.includes('1.2 GB'), `low space shows "${low}"`);
    return `${FAILURE_KINDS.length} paths, each with copy and one action`;
  });

  await c.check(
    'engines',
    async () => {
      const list = await call(commands.artifactsList());
      await nav.goto('/engines');
      const stable = list.filter((a) => a.tier !== 'experimental');
      await waitFor(() => all('[data-testid="artifact-row"]').length === stable.length, 5000, `${stable.length} engine rows`);
      const toggle = one('[data-testid="experimental-toggle"]') as HTMLInputElement | null;
      expectThat(toggle, 'the experimental toggle');
      toggle.click();
      await waitFor(() => all('[data-testid="artifact-row"]').length === list.length, 5000, `${list.length} rows with experimental`);
      toggle.click();
      await waitFor(() => all('[data-testid="artifact-row"]').length === stable.length, 5000, 'experimental hidden again');
      const target = stable.find((a) => a.state === 'available');
      expectThat(target, 'no available artifact to install');
      const row = () => one(`[data-testid="artifact-row"][data-id="${target.id}"]`);
      (row()?.querySelector('[data-testid="artifact-install"]') as HTMLElement | null)?.click();
      await waitFor(() => row()?.dataset.state === 'installed', 10_000, `${target.id} to show as installed`);
      return `${stable.length} rows (+${list.length - stable.length} experimental); installed ${target.id} from its row`;
    },
    20_000
  );

  await c.check(
    'downloads-actions',
    async () => {
      await idle();
      const { job } = await call(commands.diagBundle({ kind: 'all' }));
      await nav.goto('/downloads');
      const row = () => one(`[data-testid="job-row"][data-job="${job}"]`);
      await waitFor(() => row()?.querySelector('[data-testid="job-cancel"]'), 3000, `job ${job} with Cancel`);
      (row()?.querySelector('[data-testid="job-cancel"]') as HTMLElement | null)?.click();
      await waitFor(() => row()?.dataset.status === 'cancelled', 5000, `job ${job} to show as cancelled`);
      expectThat(one('[data-testid="downloads-group"][data-group="finished"]'), 'no Finished group');
      return `job ${job} cancelled from its row`;
    },
    15_000
  );

  await c.check('storage-diagnostics', async () => {
    const report = await call(commands.storageReport());
    await nav.goto('/storage');
    await waitFor(() => one('[data-testid="storage-free"]'), 5000, 'free space');
    const games = all('[data-testid="storage-game"]').length;
    expectThat(games === report.games.length, `${games} games shown, report has ${report.games.length}`);
    const doctor = await call(commands.doctor());
    await nav.goto('/diagnostics');
    await waitFor(() => all('[data-testid="diag-check"]').length === doctor.checks.length, 5000, 'the system check');
    return `storage: ${games} games; diagnostics: ${doctor.checks.length} checks`;
  });

  await nav.goto('/library');

  const errorScreen = () => {
    const screen = document.querySelector('[data-testid="error-screen"]');
    return screen && document.querySelector('[data-testid="error-reload"]') && document.querySelector('[data-testid="error-copy"]')
      ? screen
      : null;
  };

  await c.check('route-error-page', async () => {
    boom.route = true;
    try {
      await nav.goto('/selftest/boom').catch(() => undefined);
      await waitFor(errorScreen, 5000, 'the error screen with Reload and Copy diagnostics');
      expectThat(boundary.source === 'route', `caught by ${boundary.source}`);
    } finally {
      boom.route = false;
    }
    await nav.goto('/library');
    await waitFor(() => !errorScreen() && tiles().length > 0, 5000, 'the library after leaving the error page');
    expectThat(!boundary.failed, 'the error state was not cleared');
    return 'a route render error shows ErrorScreen (root +error.svelte); navigating away recovers';
  });

  await c.check('root-error-boundary', async () => {
    boom.layout = true;
    try {
      await waitFor(errorScreen, 5000, 'the error screen with Reload and Copy diagnostics');
      expectThat(boundary.source === 'layout', `caught by ${boundary.source}`);
      expectThat(!document.querySelector('[data-testid="game-tile"]'), 'the shell is still shown');
    } finally {
      boom.layout = false;
    }
    boundary.reset();
    await waitFor(() => !errorScreen() && tiles().length > 0, 5000, 'the shell after reset');
    return 'a render error in the shell shows ErrorScreen (root layout boundary); reset recovers';
  });

  return c.report('ui');
}
