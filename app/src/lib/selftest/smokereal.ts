// `smoke-real`: the M3 slice on the real core (MILESTONES WP-3.5 task 6), run by WP-3.7 once the
// real core is merged. Local games only and no account action: it never signs in or out, never
// starts the Windows Steam client, never installs, never plays, and turns the speculative warm
// off, so no Wine process starts (no wine.lock is needed). It proves the real core answers the
// slice's screens: the library and its art scheme, a local game's page and "Why?", /steam read
// only, /downloads, the update check, typed errors, and that a self-test posts no notification.
import { CONTRACT_VERSION, commands, type SelftestConfig, type SelftestReport } from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { CommandError, call } from '#lib/ipc.ts';
import { gameHref } from '#lib/routes.ts';
import { warmer } from '#lib/warm.ts';
import { Checker, expectThat, waitFor } from './checker.ts';
import type { Nav } from './index.ts';

export const SMOKE_REAL_BUDGET_MS = 90_000;

/** The update check's "no answer": the release list could not be seen (not a broken core). */
export function couldNotCheck(e: unknown): boolean {
  return (
    e instanceof CommandError &&
    (e.error.kind === 'notFound' || e.error.kind === 'network') &&
    e.error.message.startsWith("Couldn't check for updates")
  );
}

const one = (s: string) => document.querySelector<HTMLElement>(s);
const all = (s: string) => Array.from(document.querySelectorAll<HTMLElement>(s));

export async function smokeRealSuite(cfg: SelftestConfig, nav: Nav): Promise<SelftestReport> {
  warmer.enabled = false;
  const c = new Checker({ budgetMs: SMOKE_REAL_BUDGET_MS });

  const ready = await c.check('real-core-connected', async () => {
    expectThat(!cfg.fakeCore, 'smoke-real runs on the real core: unset WINTOMAC_FAKE_CORE');
    void core.connect();
    await waitFor(() => core.status === 'ready' || core.status === 'failed', 15_000, 'the core connection');
    expectThat(core.status === 'ready', `connect failed: ${core.error?.kind}: ${core.error?.message}`);
    const info = core.info;
    expectThat(info && info.contractVersion === CONTRACT_VERSION, `contract ${info?.contractVersion} != ${CONTRACT_VERSION}`);
    expectThat(!info.fakeCore && info.dataKind !== 'fake', `dataKind ${info.dataKind}`);
    return `contract ${info.contractVersion}, ${info.build}, data ${info.dataKind}`;
  });
  if (!ready) return c.report('smoke-real');

  let local: string | null = null;
  await c.check('library-and-art', async () => {
    const page = await call(commands.gamesList({ search: null, filters: [], offset: 0, limit: 0 }));
    local = page.games.find((g) => g.id.startsWith('local:') && g.state === 'installed')?.id ?? null;
    await nav.goto('/library');
    if (page.total === 0) {
      await waitFor(() => one('[data-testid="library-empty"]'), 5000, 'the empty library');
      return 'empty library';
    }
    await waitFor(() => all('[data-testid="game-tile"]').length > 0, 8000, 'the tiles');
    // The art scheme answers every tile: a picture, or a 404 that leaves the placeholder.
    const arts = await waitFor(
      () => {
        const a = all('[data-testid="game-tile"] [data-testid="art"]');
        return a.length > 0 && a.every((x) => x.dataset.state !== 'loading') ? a : null;
      },
      8000,
      'the art scheme to answer'
    );
    const loaded = arts.filter((a) => a.dataset.state === 'loaded').length;
    return `${page.total} games; art: ${loaded} pictures, ${arts.length - loaded} placeholders`;
  });

  await c.check('local-game-page', async () => {
    expectThat(local, 'no installed local game in this data root: `jmac game add testapps/bin/hello64.exe` first');
    await nav.goto(gameHref(local));
    const button = await waitFor(() => one(`[data-testid="page-game"][data-game="${local}"] [data-testid="play-button"]`), 8000, 'the game page');
    expectThat(button.dataset.phase === 'play', `phase ${button.dataset.phase}`);
    const view = await call(commands.gameExplain(local));
    one('[data-testid="why-button"]')?.click();
    await waitFor(() => all('[data-testid="why-chain"] li').length === view.chain.length && one('[data-testid="why-values"]'), 8000, 'Why?');
    one('[data-testid="why-close"]')?.click();
    return `${local}: Play ready; Why? ${view.chain.length} chain steps, ${view.values.length} values, ${view.rejections.length} not used`;
  });

  await c.check('steam-read-only', async () => {
    const s = await call(commands.steamStatus());
    await nav.goto('/steam');
    await waitFor(() => one('[data-testid="steam-account"]') && one('[data-testid="steam-client"]'), 8000, '/steam');
    const shown = one('[data-testid="steam-client"]')?.dataset.state;
    expectThat(shown === s.clientState, `client ${shown} != ${s.clientState}`);
    return `signed in: ${s.signedIn}; client ${s.clientState}; downloader ${s.downloader}; ${s.libraryFolders} folders (nothing pressed)`;
  });

  await c.check('downloads-settings-update', async () => {
    await nav.goto('/downloads');
    await waitFor(() => one('[data-testid="page-downloads"]'), 5000, '/downloads');
    const settings = await call(commands.settingsGet());
    await nav.goto('/settings');
    await waitFor(() => one('[data-testid="settings-updates"]'), 5000, 'Settings ▸ Updates');
    // The core answers: a release, nothing newer, or (WP-4.5.2, G32) "Couldn't check for updates"
    // when it cannot see the release list (GitHub's 404 while the repository is private, a rate
    // limit). Only another failure fails the check.
    let answer: string;
    try {
      const r = await call(commands.updateCheck());
      answer = r ? r.version : 'none';
    } catch (e) {
      expectThat(couldNotCheck(e), `got ${String(e)}`);
      answer = `could not check (${(e as CommandError).error.kind})`;
    }
    return `${core.ui.jobOrder.length} jobs; updates ${settings.checkForUpdates ? 'on' : 'off'}; update_check → ${answer}`;
  });

  await c.check('typed-error', async () => {
    try {
      await call(commands.gameGet('local:00000000-0000-4000-8000-0000000000ff'));
    } catch (e) {
      expectThat(e instanceof CommandError && e.error.kind === 'notFound', `got ${String(e)}`);
      return 'notFound';
    }
    throw new Error('an unknown game was found');
  });

  await c.check('no-notification-posted', async () => {
    const p = await call(commands.selftestProbe());
    expectThat(p.notifications.every((n) => n.status === 'suppressed'), `posted ${JSON.stringify(p.notifications)}`);
    return `${p.notifications.length} recorded, none posted`;
  });

  await nav.goto('/library');
  return c.report('smoke-real');
}
