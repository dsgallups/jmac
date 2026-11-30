// `ui-slice`: the M3 vertical slice's self-test (MILESTONES WP-3.5 task 6), on FakeCore inside the
// real WKWebView. It proves, through the typed commands and the event bus:
// - /library: art over `wtm://art` under the CSP, filters, chips, the virtualised grid (rows placed
//   through the CSSOM), Space = details and Return = Play;
// - /game/[id]: hero and logo art, the renderer and Game Mode chips, the Cloud note, "Why?", the
//   Play state machine twice (Stop, and a game that ends by itself), Get → Installing N% →
//   Preparing… → Play on a Steam title, the first-launch Cloud question, Verify files, Restore Last
//   Good and Reset behind a native confirmation (which a self-test always answers "no"), the log
//   tail, ⌘. = Stop;
// - /steam: identity, client card with Repair/Rebuild, library folders, the QR panel and sign-in;
// - /downloads: the graphics-check copy, and every job failure path with one action (sample data);
// - notifications (recorded, never posted in a self-test), the Dock badge, and the update notice.
// Phase changes are watched with a MutationObserver, so the short FakeCore sessions (~160 ms) are
// seen without polling.
import { commands, type LibraryFilter, type SelftestConfig, type SelftestReport } from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { call } from '#lib/ipc.ts';
import { jobOrigins } from '#lib/joborigins.svelte.ts';
import { playControl } from '#lib/playcontrol.svelte.ts';
import { activeJobs, jobList } from '#lib/reduce.ts';
import { rendererLabel } from '#lib/renderer.ts';
import { gameHref } from '#lib/routes.ts';
import { strings } from '#lib/strings/index.ts';
import { Checker, SelftestFailure, expectThat, waitFor, waitForAsync } from './checker.ts';
import type { Nav } from './index.ts';

/** The suite reports within this, well before the app's 105 s watchdog and the gate's 120 s alarm. */
export const SLICE_BUDGET_MS = 90_000;

const SHELTER = 'steam:588430';
const SPOOKY = 'steam:356670';
const ECLIPSE = 'steam:967460';
const HELLO = 'local:00000000-0000-4000-8000-000000000001';

const FILTERS: LibraryFilter[] = ['installed', 'playsWell', 'steam', 'needsSteamClient', 'macNative', 'linuxOnly', 'needsAttention', 'needsLauncher'];

function one(selector: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(selector);
}

function all(selector: string): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>(selector));
}

function tiles(): HTMLElement[] {
  return all('[data-testid="game-tile"]');
}

async function idle(): Promise<void> {
  await waitFor(() => activeJobs(core.ui).length === 0, 10_000, 'no running jobs');
}

/** Resolves when every picture under `root` loaded (or one failed: then it rejects). */
async function artLoaded(selector: string, what: string): Promise<number> {
  return waitFor(
    () => {
      const arts = all(selector);
      const missing = arts.find((a) => a.dataset.state === 'missing');
      if (missing) throw new Error(`${what}: ${missing.dataset.kind} art failed to load`);
      if (arts.length === 0 || arts.some((a) => a.dataset.state !== 'loaded')) return 0;
      for (const a of arts) {
        const img = a.querySelector('img');
        if (!img || img.naturalWidth === 0) return 0;
      }
      return arts.length;
    },
    8000,
    what
  );
}

/** Records the Play button's phases as they change, and calls `on` for each new one. */
function phases(on?: (phase: string, button: HTMLElement) => void) {
  const seen: string[] = [];
  const texts: string[] = [];
  const read = () => {
    const b = one('[data-testid="play-button"]');
    const p = b?.dataset.phase;
    const text = b?.textContent?.trim() ?? '';
    if (b && p && seen.at(-1) !== p) {
      seen.push(p);
      on?.(p, b);
    }
    if (text && texts.at(-1) !== text) texts.push(text);
  };
  const mo = new MutationObserver(read);
  mo.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['data-phase'] });
  read();
  return { seen, texts, stop: () => mo.disconnect() };
}

async function openGame(nav: Nav, id: string): Promise<void> {
  await nav.goto(gameHref(id));
  await waitFor(() => one(`[data-testid="page-game"][data-game="${id}"] [data-testid="play-button"]`), 5000, `the page of ${id}`);
}

/**
 * Resolves with `capture(el)` the moment an element matching `selector` exists (a MutationObserver,
 * so a state that lasts a few milliseconds is still seen). Start it before the action.
 */
function watchFor<T>(selector: string, capture: (el: HTMLElement) => T, timeoutMs: number, what: string): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    let done = false;
    const check = () => {
      const el = one(selector);
      if (!el || done) return;
      done = true;
      mo.disconnect();
      clearTimeout(timer);
      resolve(capture(el));
    };
    const mo = new MutationObserver(check);
    const timer = setTimeout(() => {
      if (done) return;
      done = true;
      mo.disconnect();
      reject(new SelftestFailure(`timed out after ${timeoutMs} ms waiting for ${what}`));
    }, timeoutMs);
    mo.observe(document.body, { subtree: true, childList: true, attributes: true });
    check();
  });
}

export async function sliceSuite(cfg: SelftestConfig, nav: Nav): Promise<SelftestReport> {
  const c = new Checker({ budgetMs: SLICE_BUDGET_MS });
  jobOrigins.clear();
  playControl.reset();

  const ready = await c.check('core-connected', async () => {
    void core.connect();
    await waitFor(() => core.status === 'ready' || core.status === 'failed', 8000, 'the core connection');
    expectThat(core.status === 'ready', `connect failed: ${core.error?.kind}: ${core.error?.message}`);
    expectThat(core.contractOk, `contract ${core.info?.contractVersion}`);
    expectThat(cfg.fakeCore && core.info?.fakeCore === true, 'the ui-slice suite needs WINTOMAC_FAKE_CORE=1');
    return `FakeCore, contract ${core.info?.contractVersion}`;
  });
  if (!ready) return c.report('ui-slice');

  let total = 0;
  await c.check('library-art', async () => {
    total = (await call(commands.gamesList({ search: null, filters: [], offset: 0, limit: 0 }))).total;
    expectThat(total > 0, 'games_list is empty');
    await nav.goto('/library');
    await waitFor(() => tiles().length === total, 5000, `${total} tiles`);
    for (const t of tiles()) {
      const src = t.querySelector('img')?.getAttribute('src') ?? '';
      const id = t.dataset.game ?? '';
      expectThat(src === `wtm://art/${encodeURIComponent(id)}/capsule`, `tile ${id} art src "${src}"`);
    }
    const n = await artLoaded('[data-testid="game-tile"] [data-testid="art"]', 'every capsule over wtm://art');
    return `${n} capsules loaded over wtm://art (CSP img-src wtm:)`;
  });

  await c.check('library-filters-chips', async () => {
    expectThat(total > 0, 'no library');
    for (const f of FILTERS) {
      const want = (await call(commands.gamesList({ search: null, filters: [f], offset: 0, limit: 0 }))).games.map((g) => g.id).sort();
      one(`[data-testid="filter-${f}"]`)?.click();
      await waitFor(
        () => {
          const shown = tiles().map((t) => t.dataset.game ?? '').sort();
          const empty = want.length === 0 && one('[data-testid="library-empty"]');
          return empty || (shown.length === want.length && shown.every((id, i) => id === want[i]));
        },
        5000,
        `filter ${f} → ${want.join(',') || 'nothing'}`
      );
      one(`[data-testid="filter-${f}"]`)?.click();
      await waitFor(() => tiles().length === total, 5000, `filter ${f} cleared`);
    }
    const search = one('[data-testid="library-search"]') as HTMLInputElement | null;
    expectThat(search, 'no search field');
    search.value = 'eclipse';
    search.dispatchEvent(new Event('input', { bubbles: true }));
    await waitFor(() => tiles().length === 1 && tiles()[0]?.dataset.game === ECLIPSE, 5000, 'search "eclipse"');
    search.value = '';
    search.dispatchEvent(new Event('input', { bubbles: true }));
    await waitFor(() => tiles().length === total, 5000, 'search cleared');
    const shelter = one(`[data-testid="game-tile"][data-game="${SHELTER}"]`);
    const chip = shelter?.querySelector('[data-testid="tile-renderer"]')?.textContent;
    expectThat(chip === rendererLabel('dxmt-0.80'), `Fallout Shelter renderer chip "${chip}"`);
    const attention = one('[data-testid="game-tile"][data-state="needsAttention"] [data-testid="tile-state"]')?.textContent;
    expectThat(attention === strings.library.state.needsAttention, `needs-attention chip "${attention}"`);
    return `${FILTERS.length} filters match games_list; search; renderer and state chips`;
  });

  await c.check('library-virtual-grid', async () => {
    const grid = one('[data-testid="library-virtual"]');
    expectThat(grid, 'no virtual grid');
    const cols = Number(grid.dataset.columns);
    const rows = Number(grid.dataset.rows);
    const shown = Number(grid.dataset.shown);
    expectThat(cols >= 1 && rows === Math.ceil(total / cols), `columns ${cols}, rows ${rows}`);
    expectThat(shown >= 1 && shown <= rows, `${shown} of ${rows} rows rendered`);
    expectThat(grid.clientHeight > 0, 'the grid has no height (no layout)');
    const rowEls = all('[data-testid="library-virtual"] .row');
    if (rowEls.length > 1) {
      const second = rowEls.find((r) => r.dataset.index === '1');
      const m = second ? getComputedStyle(second).transform : 'none';
      expectThat(m !== 'none' && m !== '', `row 1 is not placed (transform ${m})`);
    }
    return `${cols} columns × ${rows} rows, ${shown} rendered by the virtualizer, placed via the CSSOM`;
  });

  await c.check(
    'keys-space-return',
    async () => {
      const tile = one(`[data-testid="game-tile"][data-game="${ECLIPSE}"]`);
      expectThat(tile, 'no Red Eclipse tile');
      tile.focus();
      tile.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true }));
      await waitFor(() => one(`[data-testid="page-game"][data-game="${ECLIPSE}"]`), 5000, 'Space to open the page');
      await nav.goto('/library');
      const hello = await waitFor(() => one(`[data-testid="game-tile"][data-game="${HELLO}"]`), 5000, 'the hello64 tile');
      const before = Object.keys(core.ui.sessions).length;
      hello.focus();
      hello.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      await waitFor(
        () => Object.values(core.ui.sessions).filter((x) => x.game === HELLO).length > 0 && Object.keys(core.ui.sessions).length > before,
        5000,
        'Return to start hello64'
      );
      await waitFor(() => Object.values(core.ui.sessions).every((x) => x.state.state === 'exited'), 8000, 'the session to end');
      return `Space opened ${ECLIPSE}; Return started hello64`;
    },
    20_000
  );

  await c.check('game-page', async () => {
    await openGame(nav, SHELTER);
    const n = await artLoaded('[data-testid="page-game"] [data-testid="art"]', 'the hero and logo');
    const chip = one('[data-testid="renderer-chip"]')?.textContent?.trim();
    expectThat(chip === 'Metal: DXMT', `renderer chip "${chip}"`);
    const gm = one('[data-testid="gamemode-chip"]')?.dataset.gamemode;
    expectThat(gm === 'on', `Game Mode chip ${gm}`);
    const cloud = one('[data-testid="cloud-note"]');
    expectThat(cloud?.dataset.cloud === 'via-api' && cloud.textContent?.trim() === strings.game.cloud['via-api'], `cloud note "${cloud?.textContent}"`);
    const installs = one('[data-testid="installs-with"]')?.textContent ?? '';
    expectThat(installs.includes('Visual C++ 2015'), `installs "${installs}"`);
    await waitFor(() => one('[data-testid="protondb"]'), 3000, 'the ProtonDB hint');
    expectThat(one('[data-testid="game-title"]')?.textContent === 'Fallout Shelter', 'title');
    return `${n} pictures; ${chip}; Game Mode ${gm}; Cloud via the API; installs ${installs.split(': ')[1]}`;
  });

  await c.check('why-popover', async () => {
    const view = await call(commands.gameExplain(SHELTER));
    one('[data-testid="why-button"]')?.click();
    await waitFor(() => all('[data-testid="why-chain"] li').length === view.chain.length, 5000, `${view.chain.length} chain steps`);
    const steps = all('[data-testid="why-chain"] li').map((li) => li.dataset.renderer);
    expectThat(steps.join() === view.chain.map((s) => s.renderer).join(), `chain ${steps.join()}`);
    const layer = one('[data-testid="why-chain"] li')?.textContent ?? '';
    expectThat(layer.includes('Recipe for this game'), `first step's layer "${layer}"`);
    const rejected = all('[data-testid="why-rejected"] li').map((li) => li.dataset.reason);
    expectThat(rejected.includes('not-imported'), `rejections ${rejected.join()}`);
    const keys = all('[data-testid="why-values"] tr').map((r) => r.dataset.key);
    expectThat(keys.includes('runtime.sync'), `values ${keys.join()}`);
    const panel = one('[data-testid="why-panel"]');
    panel?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await waitFor(() => !one('[data-testid="why-panel"]'), 3000, 'Escape to close Why?');
    return `${steps.length} steps with layers, ${keys.length} values, ${rejected.length} not used (${rejected.join()})`;
  });

  await c.check(
    'play-stop-log',
    async () => {
      await openGame(nav, HELLO);
      let stopped = false;
      const rec = phases((p, b) => {
        // Stop the moment it runs (FakeCore's session runs ~80 ms).
        if (p === 'running' && !stopped) {
          stopped = true;
          b.click();
        }
      });
      try {
        one('[data-testid="play-button"]')?.click();
        await waitFor(() => stopped && rec.seen.at(-1) === 'play', 8000, 'Play → Running → Stop → Play');
      } finally {
        rec.stop();
      }
      expectThat(rec.seen[0] === 'play' && rec.seen.includes('starting') && rec.seen.includes('running'), `phases ${rec.seen.join(' → ')}`);
      const s = Object.values(core.ui.sessions).filter((x) => x.game === HELLO).at(-1);
      expectThat(s?.state.state === 'exited' && s.state.outcome.kind === 'stoppedByUser', `outcome ${JSON.stringify(s?.state)}`);
      expectThat(!playControl.errors[HELLO], `Stop failed: ${playControl.errors[HELLO]?.message}`);
      const lines = await waitFor(() => all('[data-testid="log-line"]').length, 3000, 'the log tail');
      return `${rec.seen.join(' → ')} (stoppedByUser); ${lines} log lines`;
    },
    15_000
  );

  await c.check(
    'play-runs-to-the-end',
    async () => {
      const rec = phases();
      try {
        one('[data-testid="play-button"]')?.click();
        await waitFor(() => rec.seen.includes('running') && rec.seen.at(-1) === 'play', 8000, 'Play → Starting → Running → Play');
      } finally {
        rec.stop();
      }
      const s = Object.values(core.ui.sessions).filter((x) => x.game === HELLO).at(-1);
      expectThat(s?.state.state === 'exited' && s.state.outcome.kind === 'cleanExit', `outcome ${JSON.stringify(s?.state)}`);
      const labels = rec.texts.join(' → ');
      expectThat(rec.texts.includes(strings.play.starting) && rec.texts.includes(strings.play.stop), `labels ${labels}`);
      return `${labels} (cleanExit)`;
    },
    15_000
  );

  await c.check(
    'cmd-period-stop',
    async () => {
      let sent = false;
      const rec = phases((p) => {
        if (p === 'running' && !sent) {
          sent = true;
          window.dispatchEvent(new KeyboardEvent('keydown', { key: '.', metaKey: true, bubbles: true }));
        }
      });
      try {
        one('[data-testid="play-button"]')?.click();
        await waitFor(() => sent && rec.seen.at(-1) === 'play', 8000, '⌘. to stop the running game');
      } finally {
        rec.stop();
      }
      const s = Object.values(core.ui.sessions).filter((x) => x.game === HELLO).at(-1);
      expectThat(s?.state.state === 'exited' && s.state.outcome.kind === 'stoppedByUser', `outcome ${JSON.stringify(s?.state)}`);
      return '⌘. stopped the running game (stoppedByUser)';
    },
    15_000
  );

  await c.check(
    'get-install-notify-dock',
    async () => {
      await idle();
      await openGame(nav, SPOOKY);
      expectThat(one('[data-testid="play-button"]')?.dataset.phase === 'get', `Spooky's starts at ${one('[data-testid="play-button"]')?.dataset.phase}`);
      const notesBefore = (await call(commands.selftestProbe())).notifications.length;
      const rec = phases();
      let badge: string | null = null;
      try {
        one('[data-testid="play-button"]')?.click();
        // The Dock badge while the install job runs (it runs ~0.5 s on FakeCore).
        const during = await waitForAsync(
          async () => {
            const p = await call(commands.selftestProbe());
            return p.dockBadge !== null ? p : null;
          },
          5000,
          'the Dock badge during the install'
        );
        badge = during.dockBadge;
        await waitFor(() => rec.seen.at(-1) === 'play', 10_000, 'Get → Installing → Preparing → Play');
      } finally {
        rec.stop();
      }
      const order = ['get', 'installing', 'preparing', 'play'];
      expectThat(order.every((p) => rec.seen.includes(p)), `phases ${rec.seen.join(' → ')}`);
      expectThat(rec.seen.indexOf('installing') < rec.seen.indexOf('preparing'), `order ${rec.seen.join(' → ')}`);
      const pct = rec.texts.filter((t) => /^Installing \d+%$/.test(t));
      expectThat(pct.length > 0, `no "Installing N%" (labels ${rec.texts.join(' | ')})`);
      expectThat(badge === '1', `Dock badge "${badge}" while installing`);
      const probe = await waitForAsync(
        async () => {
          const p = await call(commands.selftestProbe());
          return p.notifications.length > notesBefore ? p : null;
        },
        3000,
        'the install notification'
      );
      const note = probe.notifications.at(-1);
      expectThat(note?.title === strings.notify.installed.title && note.body.includes("Spooky's"), `note ${JSON.stringify(note)}`);
      expectThat(note.status === 'suppressed', `a self-test posted a notification (${note.status})`);
      expectThat(probe.notifications.every((n) => n.status === 'suppressed'), 'a notification was delivered');
      return `${rec.texts.join(' → ')}; Dock badge 1; note "${note.title}: ${note.body}" (suppressed)`;
    },
    20_000
  );

  await c.check(
    'cloud-question',
    async () => {
      const note = await waitFor(() => one('[data-testid="cloud-note"]'), 3000, 'the Cloud note');
      expectThat(note.dataset.cloud === 'not-synced' && note.textContent?.trim() === 'Saves are not synced with Steam Cloud.', `note "${note.textContent}"`);
      const before = Object.values(core.ui.sessions).filter((s) => s.game === SPOOKY).length;
      one('[data-testid="play-button"]')?.click();
      await waitFor(() => one(`[data-testid="cloud-ask"][data-game="${SPOOKY}"]`), 3000, 'the first-launch question');
      one('[data-testid="cloud-ask-cancel"]')?.click();
      await waitFor(() => !one('[data-testid="cloud-ask"]'), 3000, 'Cancel to close it');
      expectThat(Object.values(core.ui.sessions).filter((s) => s.game === SPOOKY).length === before, 'Cancel started the game');
      one('[data-testid="play-button"]')?.click();
      await waitFor(() => one('[data-testid="cloud-ask-play"]'), 3000, 'the question again');
      one('[data-testid="cloud-ask-play"]')?.click();
      await waitFor(() => Object.values(core.ui.sessions).some((s) => s.game === SPOOKY), 5000, 'Play anyway to start it');
      await waitFor(() => Object.values(core.ui.sessions).every((s) => s.state.state === 'exited'), 8000, 'the session to end');
      return 'Cancel kept it stopped; Play anyway started it';
    },
    20_000
  );

  await c.check(
    'verify-files',
    async () => {
      await idle();
      await openGame(nav, SHELTER);
      const notesBefore = (await call(commands.selftestProbe())).notifications.length;
      one('[data-testid="verify-button"]')?.click();
      await waitFor(() => one('[data-testid="verify-done"]'), 8000, 'Verify Files to finish');
      const p = await waitForAsync(
        async () => {
          const x = await call(commands.selftestProbe());
          return x.notifications.length > notesBefore ? x : null;
        },
        3000,
        'the verify notification'
      );
      const n = p.notifications.at(-1);
      expectThat(n?.title === strings.notify.finished.title && n.status === 'suppressed', `note ${JSON.stringify(n)}`);
      return `verified; note "${n.body}" (suppressed)`;
    },
    15_000
  );

  await c.check('restore-last-good-confirm', async () => {
    await idle();
    await openGame(nav, ECLIPSE);
    const adv = await waitFor(() => one('[data-testid="advanced"]') as HTMLDetailsElement | null, 3000, 'Advanced');
    adv.open = true;
    const points = await waitFor(() => all('[data-testid="restore-point"]'), 3000, 'the restore points');
    expectThat(points.some((p) => p.dataset.lastGood === 'true'), 'no last-good restore point');
    const jobs = jobList(core.ui).length;
    const restore = one('[data-testid="restore-last-good"]') as HTMLButtonElement | null;
    expectThat(restore && !restore.disabled, 'Restore Last Good is disabled');
    restore.click();
    one('[data-testid="reset-keep-saves"]')?.click();
    await new Promise((r) => setTimeout(r, 400));
    expectThat(jobList(core.ui).length === jobs, 'a restore or reset ran without confirmation');
    expectThat(!one('[data-testid="game-note"]'), 'a restore or reset says it started');
    return `${points.length} restore points; Restore Last Good and Reset wait for the native confirmation (a self-test answers no)`;
  });

  await c.check(
    'steam-page',
    async () => {
      await idle();
      await nav.goto('/steam');
      const persona = await waitFor(() => one('[data-testid="steam-persona"]'), 5000, 'the identity');
      expectThat(persona.textContent?.includes('Fake Player'), `persona "${persona.textContent}"`);
      const folders = await waitFor(() => all('[data-testid="steam-folder"]').length, 3000, 'the library folders');
      expectThat(one('[data-testid="steam-downloader"]')?.dataset.downloader === 'steamroom', 'downloader');
      one('[data-testid="steam-client-repair"]')?.click();
      await waitFor(() => one('[data-testid="steam-client"]')?.dataset.state === 'ready', 8000, 'Repair to leave the client ready');
      const jobs = jobList(core.ui).length;
      one('[data-testid="steam-client-rebuild"]')?.click();
      await new Promise((r) => setTimeout(r, 300));
      expectThat(jobList(core.ui).length === jobs, 'Rebuild ran without confirmation');
      one('[data-testid="steam-client-stop"]')?.click();
      await waitFor(() => one('[data-testid="steam-client"]')?.dataset.state === 'stopped', 5000, 'Stop');
      // Signed out (a FakeCore command: the page's Sign Out waits for a native confirmation).
      await call(commands.steamSignout(false));
      await nav.goto('/library');
      await nav.goto('/steam');
      await waitFor(() => one('[data-testid="steam-signin"]'), 5000, 'the Sign In button');
      // FakeCore "scans" the code 120 ms after it is shown: watch for the panel before asking.
      const shown = watchFor(
        '[data-testid="qr-panel"] [data-testid="qr"]',
        (img) => ({ src: img.getAttribute('src') ?? '', left: Number(one('[data-testid="qr-panel"]')?.dataset.left) }),
        3000,
        'the QR panel'
      );
      one('[data-testid="steam-signin"]')?.click();
      const { src, left } = await shown;
      expectThat(src.startsWith('data:image/svg+xml'), 'the QR is not an image');
      expectThat(left > 0 && left <= 30, `countdown ${left}`);
      await waitFor(() => one('[data-testid="steam-persona"]'), 5000, 'the scan (FakeCore signs in)');
      return `signed in; ${folders} library folder(s); Repair → ready, Rebuild asks first, Stop; QR (${left} s) → signed in again`;
    },
    25_000
  );

  await c.check(
    'downloads-graphics-note',
    async () => {
      await idle();
      const { job } = await call(commands.canariesRun({ kind: 'matrix', full: false }));
      await nav.goto('/downloads');
      const note = await waitFor(() => one(`[data-testid="job-row"][data-job="${job}"] [data-testid="job-note"]`), 3000, 'the graphics-check copy');
      expectThat(note.textContent === strings.downloads.graphicsNote, `note "${note.textContent}"`);
      await waitFor(() => one(`[data-testid="job-row"][data-job="${job}"][data-status="succeeded"]`), 8000, `job ${job} to finish`);
      return `"${note.textContent}"`;
    },
    15_000
  );

  await c.check('samples-needs-cloud-failures-update', async () => {
    await nav.goto('/selftest/samples');
    await waitFor(() => all('[data-testid="sample-game"]').length === 3, 3000, 'the sample games');
    const needs = all('[data-testid="needs"]').map((n) => n.dataset.name);
    expectThat(needs.join() === 'XNA Framework 3.1,OpenAL', `needs ${needs.join()}`);
    expectThat(one('[data-testid="needs"]')?.textContent?.includes('Needs: XNA Framework 3.1'), 'Needs copy');
    const clouds = all('[data-testid="cloud-note"]').map((n) => n.dataset.cloud);
    expectThat(clouds.join() === 'via-api,via-applaunch,not-synced', `cloud notes ${clouds.join()}`);
    expectThat(one('[data-testid="launcher"]') && one('[data-testid="anticheat"]'), 'launcher and anti-cheat lines');
    const title = one('[data-testid="update-title"]')?.textContent;
    expectThat(title === 'jmac 0.2.0 is available', `update title "${title}"`);
    one('[data-testid="update-open"]')?.click();
    await waitFor(() => one('[data-testid="sample-opened"]')?.textContent === '1', 2000, 'Open Download Page');
    const paths = all('[data-testid="job-failure"]');
    const actions = paths.map((p) => `${p.dataset.job}:${p.dataset.action}`);
    expectThat(actions.join() === '901:openStorage,902:resume,903:restart,904:checkForUpdates,905:resume', `paths ${actions.join()}`);
    for (const p of paths) {
      const buttons = p.querySelectorAll('button');
      expectThat(buttons.length === 1, `${p.dataset.job}: ${buttons.length} actions`);
      buttons[0]?.click();
    }
    await waitFor(() => one('[data-testid="samples-clicked"]')?.textContent === actions.join(), 2000, 'every action to respond');
    const low = one('[data-testid="job-failure"][data-job="901"] [data-testid="failure-body"]')?.textContent ?? '';
    expectThat(low.includes('5.5 GB') && low.includes('1.2 GB'), `low space shows "${low}"`);
    return `Needs ×${needs.length}; 3 Cloud notes; launcher, anti-cheat; update notice; ${paths.length} failure paths, one action each`;
  });

  await c.check('update-check-now', async () => {
    await nav.goto('/settings');
    const b = await waitFor(() => one('[data-testid="update-check"]') as HTMLButtonElement | null, 3000, 'Check Now');
    b.click();
    const none = await waitFor(() => one('[data-testid="update-none"]'), 5000, 'the answer');
    expectThat(none.textContent === strings.update.upToDate, `answer "${none.textContent}"`);
    const opened = await call(commands.openReleasePage());
    expectThat(opened === false, 'a self-test opened a web page');
    return `"${none.textContent}"; Open Download Page opens nothing in a self-test`;
  });

  await c.check('notifications-never-posted', async () => {
    const p = await call(commands.selftestProbe());
    expectThat(p.notifications.length >= 2, `${p.notifications.length} notes recorded`);
    const delivered = p.notifications.filter((n) => n.status !== 'suppressed');
    expectThat(delivered.length === 0, `posted: ${JSON.stringify(delivered)}`);
    return `${p.notifications.length} notes recorded, none posted: ${p.notifications.map((n) => n.title).join(' | ')}`;
  });

  await nav.goto('/library');
  return c.report('ui-slice');
}
