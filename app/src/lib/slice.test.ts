// WP-3.5's pure helpers and controllers: art URLs, renderer and Game Mode labels, "Why?" copy,
// redistributable names, the job origins kept across reloads, the Play controller (install, the
// first-launch Cloud question, errors), the /downloads failure paths, the update notice and warm.
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { GameDetail, RejectReason } from './bindings.ts';
import { artUrl, initials, placeholderHue } from './art.ts';
import { GRAPHICS_CHECK_KINDS, jobFailurePath, jobStatusText } from './downloads.ts';
import { layerLabel, neededLauncher, neededRedists, otherFlags, redistName, rejectionText } from './explain.ts';
import { JobOrigins, MAX_ORIGINS } from './joborigins.svelte.ts';
import { PlayControl, needsCloudQuestion, steamAppid } from './playcontrol.svelte.ts';
import { emptyState } from './reduce.ts';
import { gameModeLabel, rendererLabel } from './renderer.ts';
import { gameHref } from './routes.ts';
import en from './strings/en.json';
import { coreError, game, jobUi } from './testing.ts';
import { UpdateState } from './update.svelte.ts';
import { Warmer, WARM_EVERY_MS } from './warm.ts';

let calls: Array<[string, Record<string, unknown>]> = [];
const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);

function serve(over: Record<string, (a: Record<string, unknown>) => unknown> = {}) {
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push([cmd, a]);
    if (over[cmd]) return over[cmd](a);
    throw new Error(`unexpected ${cmd}`);
  });
}

function detail(over: Partial<GameDetail> = {}): GameDetail {
  return {
    summary: game('steam:356670', 'Spooky', { state: 'installed' }),
    builds: [],
    scan: null,
    prefix: 'g-spooky-67e29fb3',
    chain: ['wined3d-vk'],
    gameMode: 'on',
    cloud: 'not-synced',
    steamLaunch: null,
    flags: [],
    lastSession: null,
    installDir: null,
    ...over
  };
}

beforeEach(() => {
  calls = [];
  sessionStorage.clear();
});
afterEach(() => clearMocks());

describe('art and labels', () => {
  it('builds wtm://art URLs with the id as one encoded segment', () => {
    expect(artUrl('steam:588430', 'capsule')).toBe('wtm://art/steam%3A588430/capsule');
    expect(artUrl('local:00000000-0000-4000-8000-000000000001', 'hero', 3)).toBe(
      'wtm://art/local%3A00000000-0000-4000-8000-000000000001/hero?v=3'
    );
    expect(gameHref('steam:1')).toBe('/game/steam%3A1');
    expect(initials('Red Eclipse 2')).toBe('RE');
    expect(initials("Spooky's Jump Scare Mansion")).toBe('SJ');
    expect(initials('  ')).toBe('?');
    expect(placeholderHue('steam:1')).toBe(placeholderHue('steam:1'));
    expect(placeholderHue('steam:1')).not.toBe(placeholderHue('steam:2'));
  });

  it('names renderers for the chip, with no Wine vocabulary', () => {
    expect(rendererLabel('dxmt-0.80')).toBe('Metal: DXMT');
    expect(rendererLabel('dxvk-macos-1.10.3-20230507')).toBe('Vulkan: DXVK');
    expect(rendererLabel('vkd3d-proton-macos-4.8-x86_64')).toBe('Vulkan: VKD3D-Proton');
    expect(rendererLabel('vkd3d-wine')).toBe('Vulkan: vkd3d');
    expect(rendererLabel('wined3d-vk')).toBe('Vulkan: Compatibility');
    expect(rendererLabel('wined3d-gl')).toBe('OpenGL: Compatibility');
    expect(rendererLabel('winemetalgl-3.9.0')).toBe('Metal: OpenGL');
    expect(rendererLabel('d3dmetal-3.0')).toBe('Metal: D3DMetal');
    expect(rendererLabel('something-new')).toBe('something-new');
    expect(rendererLabel(null)).toBe(en.renderer.none);
    for (const id of ['dxmt-0.80', 'wined3d-vk', 'wined3d-gl', 'winemetalgl-3.9.0']) expect(rendererLabel(id).toLowerCase()).not.toContain('wine');
    expect(gameModeLabel('on')).toBe('Game Mode on');
  });

  it('explains every layer and every rejection reason', () => {
    expect(layerLabel({ kind: 'recipe', value: { id: '588430', rev: '3' } })).toBe('Recipe for this game (revision 3)');
    expect(layerLabel({ kind: 'engine', value: 'unity' })).toBe('Profile for unity games');
    expect(layerLabel({ kind: 'user' })).toBe(en.game.layer.user);
    const reasons: RejectReason[] = [
      { kind: 'not-installed', artifact: 'renderer/x' },
      { kind: 'not-imported' },
      { kind: 'never' },
      { kind: 'api-unsupported', api: 'd3d12' },
      { kind: 'bitness', needed: 'x86' },
      { kind: 'unix-arch', renderer: 'arm64', runtime: 'x86_64' },
      { kind: 'lane-caps', lane: 'cx', missing: 'winedllpath' },
      { kind: 'no-strategy', lane: 'cx' },
      { kind: 'macos-too-old', needed: '26.0', host: '15.4' },
      { kind: 'known-broken', macos_build: '25B78' },
      { kind: 'experimental' },
      { kind: 'licence', reason: 'not redistributable' },
      { kind: 'validation-failed', canary: null },
      { kind: 'no-vulkan-driver' }
    ];
    const texts = reasons.map(rejectionText);
    expect(new Set(texts).size).toBe(reasons.length);
    for (const t of texts) expect(t).not.toMatch(/\{\w+\}/);
    expect(rejectionText({ kind: 'api-unsupported', api: 'd3d12' })).toContain('Direct3D 12');
    expect(rejectionText({ kind: 'bitness', needed: 'x86' })).toContain('32-bit');
    expect(rejectionText({ kind: 'macos-too-old', needed: '26.0', host: '15.4' })).toContain('26.0');
  });

  it('reads Needs, launcher and known issues from the flags, and names redistributables', () => {
    const flags = ['needs-redist:XNA Framework 3.1', 'needs-launcher:ea-app', 'cutscenes-mf-missing', 'needs-redist:'];
    expect(neededRedists(flags)).toEqual(['XNA Framework 3.1']);
    expect(neededLauncher(flags)).toBe('ea-app');
    expect(otherFlags(flags)).toEqual(['cutscenes-mf-missing']);
    expect(redistName('vcredist-2015-x64')).toBe('Visual C++ 2015 (64-bit)');
    expect(redistName('vcredist-2005-x86')).toBe('Visual C++ 2005 (32-bit)');
    expect(redistName('directx-jun2010')).toBe('DirectX (June 2010)');
    expect(redistName('dotnet-4.8')).toBe('.NET Framework 4.8');
    expect(redistName('mystery')).toBe('mystery');
  });
});

describe('job origins', () => {
  it('keeps each job its game and survives a reload (sessionStorage)', () => {
    const o = new JobOrigins();
    o.record(5, { kind: 'steamInstall', game: 'steam:1', appid: 1 });
    o.record(6, { kind: 'steamVerify', game: 'steam:2', appid: 2 });
    o.record(7, { kind: 'steamInstall', game: 'steam:1', appid: 1 });
    o.record(8, { kind: 'steamLibraryRefresh' });
    expect(o.forGame('steam:1')).toEqual([5, 7]);
    const reloaded = new JobOrigins();
    expect(reloaded.forGame('steam:2')).toEqual([6]);
    expect(reloaded.get(8)).toEqual({ kind: 'steamLibraryRefresh' });
    expect(reloaded.canRestart(5)).toBe(true);
    reloaded.record(9, { kind: 'steamAdopt' });
    expect(reloaded.canRestart(9)).toBe(false);
    expect(reloaded.canRestart(99)).toBe(false);
  });

  it('is bounded and restarts what it knows how to', async () => {
    const o = new JobOrigins();
    o.clear();
    for (let i = 1; i <= MAX_ORIGINS + 5; i++) o.record(i, { kind: 'steamLibraryRefresh' });
    expect(Object.keys(o.map)).toHaveLength(MAX_ORIGINS);
    expect(o.get(1)).toBeUndefined();
    serve({ steam_install: () => ({ job: 500 }), steam_client_repair: () => ({ job: 501 }) });
    o.record(10, { kind: 'steamInstall', game: 'steam:1', appid: 1 });
    expect(await o.restart(10)).toBe(500);
    expect(called('steam_install')).toEqual([{ appid: 1, options: {} }]);
    expect(o.forGame('steam:1')).toContain(500);
    o.record(11, { kind: 'steamClientRepair', rebuild: true });
    expect(await o.restart(11)).toBe(501);
    expect(called('steam_client_repair')).toEqual([{ rebuild: true }]);
    expect(await o.restart(12345)).toBeNull();
  });
});

describe('PlayControl', () => {
  it('installs a Steam title and follows its job', async () => {
    const ui = emptyState();
    const origins = new JobOrigins();
    origins.clear();
    const pc = new PlayControl({ ui: () => ui, origins });
    serve({ steam_install: () => ({ job: 21 }) });
    const g = game('steam:356670', 'Spooky', { state: 'notInstalled' });
    const p = pc.install(g);
    expect(pc.phase(g)).toEqual({ kind: 'installing', job: null, percent: null });
    expect(await p).toBe(21);
    expect(called('steam_install')).toEqual([{ appid: 356670, options: {} }]);
    ui.jobs[21] = jobUi(21, { kind: 'steamInstall', step: 1, of: 2, stepLabel: 'download', done: 1, total: 2 });
    ui.jobOrder.push(21);
    expect(pc.phase(g)).toEqual({ kind: 'installing', job: 21, percent: 25 });
    expect(steamAppid('local:0a')).toBeNull();
    expect(await pc.install(game('local:0a', 'x'))).toBeNull();
  });

  it('tries a failed install again when another window or the CLI started it', async () => {
    const origins = new JobOrigins();
    origins.clear();
    const pc = new PlayControl({ ui: () => emptyState(), origins });
    serve({ steam_install: () => ({ job: 22 }) });
    expect(await pc.retry('steam:356670', 9)).toBe(22);
    expect(called('steam_install')).toEqual([{ appid: 356670, options: {} }]);
    expect(origins.forGame('steam:356670')).toEqual([22]);
    expect(await pc.retry('local:0a', 9)).toBeNull();
  });

  it('asks before the first launch of a title whose saves are not synced with Steam Cloud', async () => {
    const pc = new PlayControl({ ui: () => emptyState(), origins: new JobOrigins() });
    let d = detail();
    serve({ game_get: () => d, game_play: () => ({ session: 'S1' }) });
    const g = d.summary;
    expect(needsCloudQuestion(d)).toBe(true);
    expect(await pc.play(g)).toBeNull();
    expect(pc.ask?.id).toBe(g.id);
    expect(called('game_play')).toHaveLength(0);
    expect(await pc.answer(g, false)).toBeNull();
    expect(pc.ask).toBeNull();
    expect(called('game_play')).toHaveLength(0);
    await pc.play(g);
    expect(await pc.answer(g, true)).toBe('S1');
    expect(called('game_play')).toEqual([{ id: g.id, options: {} }]);
    // Answered once: the next Play in this run starts at once.
    expect(await pc.play(g)).toBe('S1');
    expect(pc.ask).toBeNull();
    // Synced titles and played ones never ask.
    d = detail({ cloud: 'via-api' });
    expect(needsCloudQuestion(d)).toBe(false);
    expect(needsCloudQuestion(detail({ lastSession: { outcome: { kind: 'cleanExit', code: 0 }, renderer: null, p50Milli: null, p99Milli: null } }))).toBe(false);
  });

  it('keeps a failed command as the game error and dispatches the phase action', async () => {
    const ui = emptyState();
    const pc = new PlayControl({ ui: () => ui, origins: new JobOrigins() });
    serve({
      game_get: () => detail({ cloud: null }),
      game_play: () => {
        throw coreError('needsUserAction', 'needs the ea-app launcher');
      },
      session_stop: () => null,
      job_resume: () => null
    });
    const g = detail().summary;
    await pc.primary(g, { kind: 'play', attention: false });
    expect(pc.errors[g.id]?.kind).toBe('needsUserAction');
    expect(pc.pending[g.id]).toBeUndefined();
    await pc.primary(g, { kind: 'running', session: 'S3', gameMode: 'on' });
    expect(called('session_stop')).toEqual([{ id: 'S3', mode: 'graceful' }]);
    expect(pc.errors[g.id]).toBeUndefined();
    await pc.primary(g, { kind: 'interrupted', job: 8 });
    expect(called('job_resume')).toEqual([{ id: 8 }]);
    await pc.primary(g, { kind: 'starting', session: null });
    expect(calls.map(([c]) => c)).toEqual(['game_get', 'game_play', 'session_stop', 'job_resume']);
  });
});

describe('/downloads failure paths', () => {
  it('maps each failed or interrupted job to one action', () => {
    const can = (id: number) => id === 3;
    const space = { required: 5_490_000_000, available: 1_200_000_000 };
    const low = jobFailurePath(jobUi(1, { status: 'interrupted', error: coreError('noSpace', 'full', { space }) }), can);
    expect(low?.action).toBe('openStorage');
    expect(low?.failure.required).toBe(space.required);
    expect(low?.copy).toEqual(en.downloads.failure.lowSpace);
    expect(jobFailurePath(jobUi(2, { status: 'interrupted', error: coreError('network') }), can)?.action).toBe('resume');
    expect(jobFailurePath(jobUi(3, { status: 'failed', error: coreError('network') }), can)?.action).toBe('restart');
    expect(jobFailurePath(jobUi(4, { status: 'failed', error: coreError('network') }), can)).toBeNull();
    expect(jobFailurePath(jobUi(5, { status: 'failed', error: coreError('integrity') }), can)?.action).toBe('checkForUpdates');
    expect(jobFailurePath(jobUi(6, { status: 'failed', error: coreError('notFound') }), can)?.action).toBe('checkForUpdates');
    expect(jobFailurePath(jobUi(7, { status: 'interrupted', error: null }), can)?.action).toBe('resume');
    expect(jobFailurePath(jobUi(8, { status: 'failed', error: coreError('internal') }), can)).toBeNull();
    expect(jobFailurePath(jobUi(9, { status: 'running' }), can)).toBeNull();
    expect(GRAPHICS_CHECK_KINDS.has('runCanaries')).toBe(true);
  });

  it('gives a download paused for a running game its own copy and Resume now (dialog 7)', () => {
    const can = () => false;
    const held = jobFailurePath(jobUi(1, { status: 'interrupted', error: null, held: true }), can);
    expect(held).toMatchObject({ action: 'resume', held: true, copy: en.downloads.failure.held });
    expect(held?.failure.kind).toBe('interrupted');
    expect(en.downloads.failure.held).toEqual({
      title: 'Paused while you play',
      body: 'It continues by itself when your last game ends.',
      action: 'Resume now'
    });
    const plain = jobFailurePath(jobUi(2, { status: 'interrupted', error: null }), can);
    expect(plain).toMatchObject({ held: false, copy: en.downloads.failure.interrupted });
    expect(jobStatusText(jobUi(1, { status: 'interrupted', held: true }))).toBe('Paused while you play');
    expect(jobStatusText(jobUi(2, { status: 'interrupted' }))).toBe(en.downloads.status.interrupted);
    // `held` means nothing once the job runs or ends.
    expect(jobStatusText(jobUi(3, { status: 'running', held: true }))).toBe(en.downloads.status.running);
  });
});

describe('"Stop X and start Y?"', () => {
  const ask = { running: ['s-1'], runningTitles: ['Fallout Shelter'], wanted: 'steam:356670', wantedTitle: "Spooky's" };

  it('a Play the limit refuses raises the dialog, not an error', async () => {
    serve({
      game_get: () => detail(),
      game_play: () => {
        throw coreError('conflict', 'Stop Fallout Shelter and start Spooky\'s?');
      }
    });
    const ui = emptyState();
    ui.concurrency = ask;
    const c = new PlayControl({ ui: () => ui });
    expect(await c.play(game('steam:356670', "Spooky's"), { confirmed: true })).toBeNull();
    expect(c.errors['steam:356670']).toBeUndefined();
    c.keepRunning();
    expect(ui.concurrency).toBeNull();
  });

  it('Stop and Start stops what runs, waits for it, then plays', async () => {
    serve({ session_stop: () => null, game_play: () => ({ session: 's-2' }) });
    const ui = emptyState();
    ui.concurrency = ask;
    ui.sessions['s-1'] = { id: 's-1', game: 'steam:588430', title: 'Fallout Shelter', state: { state: 'running', gameMode: 'on' }, p50Milli: null, p99Milli: null, fallback: null };
    const c = new PlayControl({ ui: () => ui });
    const started = c.stopAndStart(ask, { pollMs: 1 });
    await new Promise((r) => setTimeout(r, 5));
    expect(called('session_stop')).toEqual([{ id: 's-1', mode: 'graceful' }]);
    expect(called('game_play')).toHaveLength(0);
    ui.sessions['s-1'].state = { state: 'exited', outcome: { outcome: 'stopped_by_user' } } as never;
    expect(await started).toBe('s-2');
    expect(called('game_play')).toEqual([{ id: 'steam:356670', options: {} }]);
    expect(ui.concurrency).toBeNull();
  });
});

describe('UpdateState', () => {
  it('asks only when told to, and hides a release put off with Later', async () => {
    const release = { version: '0.2.0', channel: 'stable', url: 'https://x.invalid/r', notes: 'n', published: '2026-11-20' };
    serve({
      update_check: () => release,
      open_release_page: () => true
    });
    const u = new UpdateState();
    expect(called('update_check')).toHaveLength(0);
    await u.check();
    expect(u.shown?.version).toBe('0.2.0');
    expect(await u.open()).toBe(true);
    u.later();
    expect(u.shown).toBeNull();
    expect(u.release?.version).toBe('0.2.0');
  });

  it('keeps an error and answers false when nothing opens', async () => {
    serve({
      update_check: () => {
        throw coreError('network', 'offline');
      },
      open_release_page: () => false
    });
    const u = new UpdateState();
    expect(await u.check()).toBeNull();
    expect(u.error?.kind).toBe('network');
    expect(u.checked).toBe(false);
    expect(await u.open()).toBe(false);
  });
});

describe('Warmer', () => {
  it('warms an installed game at most once a minute, only when the setting is on', async () => {
    let t = 0;
    let warmOn = true;
    serve({ settings_get: () => ({ speculativeWarm: warmOn }), game_warm: () => null });
    const w = new Warmer(() => t);
    const g = game('local:0a', 'hello64', { state: 'installed' });
    expect(await w.warm(g)).toBe(true);
    expect(await w.warm(g)).toBe(false);
    t += WARM_EVERY_MS;
    warmOn = false;
    expect(await w.warm(g)).toBe(false);
    expect(await w.warm(game('steam:2', 'x', { state: 'notInstalled' }))).toBe(false);
    w.enabled = false;
    t += WARM_EVERY_MS;
    expect(await w.warm(g)).toBe(false);
    expect(called('game_warm')).toHaveLength(1);
  });

  it('skips a game that needs the Windows Steam app while that app waits for the sign-in, without counting it', async () => {
    serve({ settings_get: () => ({ speculativeWarm: true }), game_warm: () => null });
    const w = new Warmer(() => 0);
    const steamworks = game('steam:588430', 'Fallout Shelter', { state: 'installed', needsSteamClient: true });
    const own = game('local:0a', 'hello64', { state: 'installed' });
    expect(await w.warm(steamworks, 'needsLogin')).toBe(false);
    expect(called('settings_get')).toHaveLength(0);
    expect(await w.warm(own, 'needsLogin')).toBe(true);
    // Not counted against the minute: the same instant, signed in (or stopped, or not known).
    expect(await w.warm(steamworks, 'ready')).toBe(true);
    expect(called('game_warm')).toEqual([{ id: 'local:0a' }, { id: 'steam:588430' }]);
    const w2 = new Warmer(() => 0);
    expect(await w2.warm(steamworks, 'stopped')).toBe(true);
    const w3 = new Warmer(() => 0);
    expect(await w3.warm(steamworks)).toBe(true);
  });
});
