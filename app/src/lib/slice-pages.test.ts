// The WP-3.5 screens against mocked IPC: the library's art, chips and keys; /game/[id] (Play,
// "Why?", chips, the Cloud note, Needs, Verify files, Restore Last Good behind a native confirm, the
// log tail); /steam (identity, QR panel with countdown, client card, sign out with the revoke
// text, library folders); /downloads' failure paths; Settings ▸ Check Now. SvelteKit's `$app`
// modules are stubbed.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { EffectiveConfigView, GameDetail, GameSummary, SteamStatus } from './bindings.ts';
import { core } from './core.svelte.ts';
import { jobOrigins } from './joborigins.svelte.ts';
import { playControl } from './playcontrol.svelte.ts';
import { applyEvent, emptyState } from './reduce.ts';
import en from './strings/en.json';
import { coreError, game, jobUi, steamStatus, tick } from './testing.ts';
import { updates } from './update.svelte.ts';
import { warmer } from './warm.ts';
import CloudAsk from './components/CloudAsk.svelte';
import GameView from './components/GameView.svelte';
import LibraryView from './components/LibraryView.svelte';
import SteamView from './components/SteamView.svelte';
import UpdateNotice from './components/UpdateNotice.svelte';

const goto = vi.fn(async (_url: string) => undefined);
vi.mock('$app/navigation', () => ({ goto: (url: string) => goto(url) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/downloads'), status: 200, error: null, params: {} } }));

const Downloads = (await import('../routes/downloads/+page.svelte')).default;
const Settings = (await import('../routes/settings/+page.svelte')).default;

const SHELTER = 'steam:588430';
let calls: Array<[string, Record<string, unknown>]> = [];
let confirmAnswer = false;
let steam: SteamStatus = steamStatus();
let shelter: GameDetail;
const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);

function shelterDetail(over: Partial<GameDetail> = {}): GameDetail {
  return {
    summary: game(SHELTER, 'Fallout Shelter', { state: 'installed', renderer: 'dxmt-0.80', needsSteamClient: true }),
    builds: [],
    scan: {
      game: SHELTER,
      api: 'd3d11',
      bitness: 'x64',
      engine: 'unity',
      drm: { kind: 'steamworks' },
      anticheat: null,
      launcher: null,
      redists: ['vcredist-2015-x64'],
      manifestOnly: false
    },
    prefix: 'steam-5f3c2a10-67e29fb3',
    chain: ['dxmt-0.80', 'dxvk-macos-1.10.3-20230507', 'wined3d-vk'],
    gameMode: 'on',
    cloud: 'via-api',
    steamLaunch: 'direct',
    flags: ['needs-redist:XNA Framework 3.1'],
    lastSession: null,
    installDir: 'fake:install/steam:588430',
    ...over
  };
}

const explain: EffectiveConfigView = {
  game: SHELTER,
  prefix: 'steam-5f3c2a10-67e29fb3',
  runtime: 'runtime/sikarugir-11.0_1',
  chain: [
    { renderer: 'dxmt-0.80', vulkanDriver: null, layer: { kind: 'recipe', value: { id: '588430', rev: '3' } } },
    { renderer: 'dxvk-macos-1.10.3-20230507', vulkanDriver: 'moltenvk-1.4.2', layer: { kind: 'recipe', value: { id: '588430', rev: '3' } } }
  ],
  values: [{ key: 'runtime.sync', value: 'msync', layer: { kind: 'lane' }, origin: { file: 'catalog/runtimes.toml', key: 'runtime.caps.msync' } }],
  rejections: [{ renderer: 'd3dmetal', reason: { kind: 'not-imported' } }]
};

function serve(over: Record<string, (a: Record<string, unknown>) => unknown> = {}) {
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push([cmd, a]);
    if (over[cmd]) return over[cmd](a);
    switch (cmd) {
      case 'games_list':
        return {
          games: [shelter.summary, game('steam:356670', "Spooky's Jump Scare Mansion", { state: 'notInstalled', rating: 'silver' })],
          total: 2,
          offset: 0
        };
      case 'game_get':
        return shelter;
      case 'protondb_hint':
        return { appid: 588430, tier: 'gold', reports: 120, snapshot: '202610' };
      case 'snapshots_list':
        return [
          { id: '20261101T120000Z', created: '2026-11-01T12:00:00Z', size: 3_000_000, lastGood: false },
          { id: 'last-good', created: '2026-10-30T09:00:00Z', size: 1_000_000, lastGood: true }
        ];
      case 'game_explain':
        return explain;
      case 'settings_get':
        return {
          steamClientIdleTimeoutMin: 10,
          speculativeWarm: true,
          maxGuiSessions: 1,
          stopGamesOnQuit: true,
          pauseDownloadsWhilePlaying: true,
          verboseLogs: false,
          checkForUpdates: true,
          experimentalRenderers: false
        };
      case 'game_warm':
      case 'session_stop':
      case 'steam_signin_cancel':
      case 'steam_signout':
      case 'steam_client_show':
      case 'steam_client_stop':
      case 'library_folder_remove':
      case 'reveal':
      case 'job_resume':
        return null;
      case 'game_play':
        return { session: '01JC0000000000000000000001' };
      case 'session_log_tail':
        return null;
      case 'steam_verify':
      case 'prefix_rollback':
      case 'prefix_reset':
      case 'steam_client_repair':
      case 'steam_library_refresh':
      case 'steam_install':
        return { job: 77 };
      case 'confirm_destructive':
        return confirmAnswer;
      case 'steam_status':
        return steam;
      case 'library_folders_list':
        return [
          { id: 'lf-1', display: '~/Library/Application Support/jmac/steam/library', path: 'fake:lf-1', drive: 's', connected: true, apps: 2 },
          { id: 'lf-2', display: '/Volumes/Games/SteamLibrary', path: 'fake:lf-2', drive: 't', connected: false, apps: 5 }
        ];
      case 'steam_signin_begin':
        return { svg: '<svg xmlns="http://www.w3.org/2000/svg"/>', expiresInS: 30 };
      case 'pick_path':
        return null;
      case 'update_check':
        return null;
      default:
        throw new Error(`unexpected ${cmd}`);
    }
  });
}

beforeEach(() => {
  calls = [];
  confirmAnswer = false;
  shelter = shelterDetail();
  steam = steamStatus({ signedIn: true, persona: 'Fake Player', clientState: 'stopped', libraryFolders: 2 });
  core.ui = emptyState();
  core.ui.steam = steam;
  sessionStorage.clear();
  jobOrigins.clear();
  playControl.reset();
  updates.reset();
  warmer.enabled = true;
  goto.mockClear();
  serve();
});

afterEach(() => {
  cleanup();
  clearMocks();
});

describe('library with art', () => {
  it('shows each tile with its art URL, chips, Space = details and Return = Play', async () => {
    const opened: GameSummary[] = [];
    render(LibraryView, { ondetails: (g: GameSummary) => opened.push(g) });
    const tiles = await screen.findAllByTestId('game-tile');
    expect(tiles).toHaveLength(2);
    const img = tiles[0]?.querySelector('img');
    expect(img?.getAttribute('src')).toBe('wtm://art/steam%3A588430/capsule');
    expect(tiles[0]?.querySelector('[data-testid="tile-renderer"]')?.textContent).toBe('Metal: DXMT');
    expect(tiles[1]?.querySelector('[data-testid="tile-renderer"]')).toBeNull();
    expect(screen.getByTestId('library-virtual').dataset.rows).toBe('2');
    // Art that fails to load leaves the placeholder (initials).
    await fireEvent.error(img as HTMLImageElement);
    expect(tiles[0]?.querySelector('[data-testid="art"]')?.getAttribute('data-state')).toBe('missing');
    expect(tiles[0]?.textContent).toContain('FS');
    await fireEvent.keyDown(tiles[1] as HTMLElement, { key: ' ' });
    expect(opened.map((g) => g.id)).toEqual(['steam:356670']);
    await fireEvent.click(tiles[0] as HTMLElement);
    expect(opened.map((g) => g.id)).toEqual(['steam:356670', SHELTER]);
    await fireEvent.keyDown(tiles[1] as HTMLElement, { key: 'Enter' });
    expect(called('game_play')).toHaveLength(0);
    shelter = shelterDetail({ cloud: 'via-api' });
    await fireEvent.keyDown(tiles[0] as HTMLElement, { key: 'Enter' });
    await tick();
    expect(called('game_play')).toEqual([{ id: SHELTER, options: {} }]);
  });

  it('shows the live phase on a tile while its install runs', async () => {
    jobOrigins.record(5, { kind: 'steamInstall', game: 'steam:356670', appid: 356670 });
    core.ui.jobs[5] = jobUi(5, { kind: 'steamInstall', step: 1, of: 2, stepLabel: 'download', done: 84, total: 100 });
    core.ui.jobOrder.push(5);
    render(LibraryView);
    const tiles = await screen.findAllByTestId('game-tile');
    expect(tiles[1]?.querySelector('[data-testid="tile-phase"]')?.textContent).toBe('Installing 42%');
    expect(tiles[1]?.dataset.phase).toBe('installing');
  });
});

describe('/game/[id]', () => {
  it('shows art, chips, the Cloud note, Needs, what installs with it, and the compat hint', async () => {
    render(GameView, { id: SHELTER });
    expect((await screen.findByTestId('game-title')).textContent).toBe('Fallout Shelter');
    const hero = document.querySelector('[data-testid="art"][data-kind="hero"] img');
    expect(hero?.getAttribute('src')).toBe('wtm://art/steam%3A588430/hero');
    expect(screen.getByTestId('renderer-chip').textContent).toBe('Metal: DXMT');
    expect(screen.getByTestId('gamemode-chip').textContent?.trim()).toBe('Game Mode on');
    expect(screen.getByTestId('cloud-note').textContent?.trim()).toBe(en.game.cloud['via-api']);
    expect(screen.getByTestId('needs').textContent).toContain('Needs: XNA Framework 3.1');
    expect(screen.getByTestId('installs-with').textContent).toContain('Visual C++ 2015 (64-bit)');
    await tick();
    expect(screen.getByTestId('protondb').textContent).toContain('120');
    expect(screen.getByTestId('play-button').textContent?.trim()).toBe('Play');
    expect(screen.getByTestId('advanced-data-id').textContent).toBe('steam-5f3c2a10-67e29fb3');
    expect(called('game_warm')).toEqual([{ id: SHELTER }]);
  });

  it('"Why?" lists the chain with layers, the values with files, and what was not used', async () => {
    render(GameView, { id: SHELTER });
    await fireEvent.click(await screen.findByTestId('why-button'));
    await tick();
    const chain = screen.getByTestId('why-chain');
    expect(chain.textContent).toContain('Metal: DXMT');
    expect(chain.textContent).toContain('Recipe for this game (revision 3)');
    expect(chain.textContent).toContain('+ MoltenVK');
    expect(screen.getByTestId('why-values').textContent).toContain('catalog/runtimes.toml');
    expect(screen.getByTestId('why-rejected').textContent).toContain(en.game.reject['not-imported']);
    await fireEvent.keyDown(screen.getByTestId('why-panel'), { key: 'Escape' });
    expect(screen.queryByTestId('why-panel')).toBeNull();
    expect(called('game_explain')).toHaveLength(1);
  });

  it('plays, shows Running with Stop and the log, and stops', async () => {
    render(GameView, { id: SHELTER });
    await fireEvent.click(await screen.findByTestId('play-button'));
    await tick();
    expect(called('game_play')).toEqual([{ id: SHELTER, options: {} }]);
    const sid = '01JC0000000000000000000001';
    core.ui.sessions[sid] = { id: sid, game: SHELTER, title: 'Fallout Shelter', state: { state: 'running', gameMode: 'on' }, p50Milli: 8330, p99Milli: 16_670, fallback: null };
    await tick();
    const button = screen.getByTestId('play-button');
    expect(button.dataset.phase).toBe('running');
    expect(button.textContent?.trim()).toBe(en.play.stop);
    expect(screen.getByTestId('play-running').textContent).toBe(en.play.running);
    expect(screen.getByTestId('frames').textContent).toContain('8.3');
    expect(called('session_log_tail')[0]?.id).toBe(sid);
    await fireEvent.click(button);
    expect(called('session_stop')).toEqual([{ id: sid, mode: 'graceful' }]);
  });

  it('verifies files and shows the result', async () => {
    render(GameView, { id: SHELTER });
    await fireEvent.click(await screen.findByTestId('verify-button'));
    await tick();
    expect(called('steam_verify')).toEqual([{ appid: 588430 }]);
    expect(jobOrigins.forGame(SHELTER)).toEqual([77]);
    core.ui.jobs[77] = jobUi(77, { kind: 'steamVerify', status: 'running' });
    core.ui.jobOrder.push(77);
    await tick();
    expect(screen.getByTestId('verify-running')).toBeTruthy();
    expect(screen.getByTestId('play-button').dataset.phase).toBe('preparing');
    core.ui.jobs[77] = jobUi(77, { kind: 'steamVerify', status: 'succeeded' });
    await tick();
    expect(screen.getByTestId('verify-done').textContent).toBe(en.game.verified);
  });

  it('restores the last good state and resets only after the native confirmation', async () => {
    render(GameView, { id: SHELTER });
    const restore = await screen.findByTestId('restore-last-good');
    await tick();
    expect(screen.getAllByTestId('restore-point')).toHaveLength(2);
    confirmAnswer = false;
    await fireEvent.click(restore);
    await tick();
    expect(called('confirm_destructive')).toHaveLength(1);
    expect(called('prefix_rollback')).toHaveLength(0);
    confirmAnswer = true;
    await fireEvent.click(restore);
    await tick();
    expect(called('prefix_rollback')).toEqual([{ target: SHELTER, snapshot: 'last-good' }]);
    // The restore point's date in this Mac's zone (WP-4.8 review round 1: UTC was shown as local).
    expect(String((called('confirm_destructive')[1]?.prompt as { message: string }).message)).toContain(
      new Date('2026-10-30T09:00:00Z').toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })
    );
    await fireEvent.click(screen.getByTestId('reset-keep-saves'));
    await tick();
    expect(called('prefix_reset')).toEqual([{ target: SHELTER, keepSaves: true }]);
    expect(screen.getByTestId('game-note').textContent).toBe(en.game.started);
  });

  it('asks the first-launch Cloud question for a title whose saves are not synced', async () => {
    shelter = shelterDetail({ cloud: 'not-synced', summary: game('steam:356670', 'Spooky', { state: 'installed' }) });
    render(GameView, { id: 'steam:356670' });
    render(CloudAsk);
    expect((await screen.findByTestId('cloud-note')).textContent?.trim()).toBe(en.game.cloud['not-synced']);
    await fireEvent.click(screen.getByTestId('play-button'));
    await tick();
    expect(called('game_play')).toHaveLength(0);
    expect(screen.getByTestId('cloud-ask').textContent).toContain(en.play.cloudAsk.title);
    await fireEvent.click(screen.getByTestId('cloud-ask-play'));
    await tick();
    expect(called('game_play')).toEqual([{ id: 'steam:356670', options: {} }]);
    expect(screen.queryByTestId('cloud-ask')).toBeNull();
  });

  it('gets a title that is not installed, and shows the error copy for a failed install', async () => {
    shelter = shelterDetail({ summary: game('steam:356670', 'Spooky', { state: 'notInstalled' }), cloud: 'not-synced' });
    render(GameView, { id: 'steam:356670' });
    const get = await screen.findByTestId('play-button');
    expect(get.textContent?.trim()).toBe('Get');
    expect(screen.queryByTestId('verify')).toBeNull();
    expect(screen.queryByTestId('advanced')).toBeNull();
    await fireEvent.click(get);
    await tick();
    expect(called('steam_install')).toEqual([{ appid: 356670, options: {} }]);
    core.ui.jobs[77] = jobUi(77, { kind: 'steamInstall', status: 'failed', error: coreError('integrity', 'bad') });
    core.ui.jobOrder.push(77);
    await tick();
    expect(screen.getByTestId('play-button').textContent?.trim()).toBe(en.play.retry);
    expect(screen.getByTestId('error-notice').dataset.kind).toBe('integrity');
  });

  it('shows the last session as soon as a session ends, with no library change', async () => {
    render(GameView, { id: SHELTER });
    expect((await screen.findByTestId('game-title')).textContent).toBe('Fallout Shelter');
    await tick();
    expect(screen.queryByTestId('last-session')).toBeNull();
    shelter = shelterDetail({ lastSession: { outcome: { kind: 'steamNotReady' }, renderer: null, p50Milli: null, p99Milli: null } });
    applyEvent(core.ui, { type: 'session', kind: 'exited', session: 's9', outcome: { kind: 'steamNotReady' } });
    expect(core.ui.libraryRev).toBe(0);
    expect((await screen.findByTestId('last-session')).textContent).toBe('Last time it needed Steam.');
    expect(called('game_get').length).toBeGreaterThanOrEqual(2);
  });
});

describe('/steam', () => {
  it('shows the signed-in identity, the client card, folders, and signs out only when confirmed', async () => {
    render(SteamView);
    expect((await screen.findByTestId('steam-persona')).textContent).toBe('Signed in as Fake Player');
    await tick();
    expect(screen.getByTestId('steam-client-state').textContent).toBe(en.steam.client.state.stopped);
    expect(screen.getByTestId('steam-downloader').textContent).toBe(en.steam.downloader.steamroom);
    const folders = screen.getAllByTestId('steam-folder');
    expect(folders).toHaveLength(2);
    expect(folders[1]?.textContent).toContain(en.steam.folders.disconnected);
    expect(screen.getByText(en.steam.revoke)).toBeTruthy();
    await fireEvent.click(screen.getByTestId('steam-signout'));
    await tick();
    expect(called('steam_signout')).toHaveLength(0);
    const prompt = called('confirm_destructive')[0]?.prompt as { message: string };
    expect(prompt.message).toContain('Authorized devices');
    confirmAnswer = true;
    await fireEvent.click(screen.getByTestId('steam-remove-client'));
    steam = steamStatus({ signedIn: false, clientState: 'absent' });
    await fireEvent.click(screen.getByTestId('steam-signout'));
    await tick();
    expect(called('steam_signout')).toEqual([{ deleteClientPrefix: true }]);
    expect(await screen.findByTestId('steam-signed-out')).toBeTruthy();
    expect(core.ui.steam?.signedIn).toBe(false);
  });

  it('shows the QR panel with its countdown, then the identity once the scan arrives', async () => {
    steam = steamStatus({ signedIn: false });
    core.ui.steam = steam;
    render(SteamView);
    await fireEvent.click(await screen.findByTestId('steam-signin'));
    await tick();
    expect(called('steam_signin_begin')).toHaveLength(1);
    expect(screen.getByTestId('qr').getAttribute('src')).toMatch(/^data:image\/svg\+xml/);
    expect(screen.getByTestId('qr-countdown').textContent).toContain('30');
    // The core's `signedIn` event.
    core.ui.qr = null;
    core.ui.steam = { ...steam, signedIn: true, persona: 'Fake Player' };
    await tick();
    expect((await screen.findByTestId('steam-persona')).textContent).toContain('Fake Player');
    expect(screen.queryByTestId('qr-panel')).toBeNull();
  });

  it('repairs, rebuilds only when confirmed, and adds a library through the picker', async () => {
    render(SteamView);
    await fireEvent.click(await screen.findByTestId('steam-client-repair'));
    await tick();
    expect(called('steam_client_repair')).toEqual([{ rebuild: false }]);
    expect(jobOrigins.get(77)).toEqual({ kind: 'steamClientRepair', rebuild: false });
    core.ui.jobs[77] = jobUi(77, { kind: 'steamRepairClient', status: 'succeeded' });
    await tick();
    await fireEvent.click(screen.getByTestId('steam-client-rebuild'));
    await tick();
    expect(called('steam_client_repair')).toHaveLength(1);
    await fireEvent.click(screen.getByTestId('steam-add-library'));
    await tick();
    expect(called('pick_path')).toEqual([{ kind: 'folder' }]);
    expect(called('steam_adopt')).toHaveLength(0);
  });
});

describe('/downloads failure paths', () => {
  it('offers the one action of each failure path', async () => {
    const space = { required: 5_490_000_000, available: 1_200_000_000 };
    core.ui.jobs[1] = jobUi(1, { kind: 'steamInstall', label: 'Installing A', status: 'interrupted', error: coreError('noSpace', 'full', { space }) });
    core.ui.jobs[2] = jobUi(2, { kind: 'steamInstall', label: 'Installing B', status: 'failed', error: coreError('integrity', 'sha') });
    core.ui.jobs[3] = jobUi(3, { kind: 'steamInstall', label: 'Installing C', status: 'failed', error: coreError('network', 'down') });
    core.ui.jobs[4] = jobUi(4, { kind: 'runCanaries', label: 'Checking graphics', status: 'running' });
    core.ui.jobs[5] = jobUi(5, { kind: 'steamInstall', label: 'Installing E', status: 'failed', error: coreError('internal', 'x') });
    core.ui.jobOrder.push(1, 2, 3, 4, 5);
    jobOrigins.record(3, { kind: 'steamInstall', game: 'steam:3', appid: 3 });
    render(Downloads);
    const paths = await screen.findAllByTestId('job-failure');
    expect(paths.map((p) => `${p.dataset.job}:${p.dataset.action}`).sort()).toEqual(['1:openStorage', '2:checkForUpdates', '3:restart']);
    expect(paths.find((p) => p.dataset.job === '1')?.textContent).toContain('5.5 GB');
    expect(document.querySelector('[data-job="5"] [data-testid="error-notice"]')).toBeTruthy();
    expect(screen.getByTestId('job-note').textContent).toBe(en.downloads.graphicsNote);
    const action = (job: string) => paths.find((p) => p.dataset.job === job)?.querySelector('button') as HTMLElement;
    await fireEvent.click(action('1'));
    expect(goto).toHaveBeenCalledWith('/storage');
    await fireEvent.click(action('3'));
    await tick();
    expect(called('steam_install')).toEqual([{ appid: 3, options: {} }]);
    await fireEvent.click(action('2'));
    await tick();
    expect(called('update_check')).toHaveLength(1);
    expect(screen.getByTestId('downloads-message').textContent).toBe(en.downloads.upToDate);
  });
});

describe('updates', () => {
  it('Settings ▸ Check Now says up to date, and a found release shows its notice', async () => {
    render(Settings);
    await fireEvent.click(await screen.findByTestId('update-check'));
    await tick();
    expect(screen.getByTestId('update-none').textContent).toBe(en.update.upToDate);
    cleanup();
    const release = { version: '0.2.0', channel: 'stable' as const, url: 'https://x.invalid', notes: 'Fixes.', published: '2026-11-20' };
    let opened = 0;
    render(UpdateNotice, { release, onopen: () => (opened += 1) });
    expect(screen.getByTestId('update-title').textContent).toBe('jmac 0.2.0 is available');
    await fireEvent.click(screen.getByTestId('update-open'));
    expect(opened).toBe(1);
  });
});
