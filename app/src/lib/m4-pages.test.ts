// WP-4.8's screens against mocked IPC, with the shapes FakeCore's `m4` world sends (contracts C11):
// /game/[id] (a blocking flag instead of Play, "Needs attention", the hand-off, the learned winner,
// ProtonDB's summary, anti-cheat, "Needs <launcher>", a draft fix, and the settings tabs that send
// the whole layer back), library tiles' badges, the fallback toast, /storage (disks, folders, the
// low-space and disk-full banners), /settings (ProtonDB online, library folders), /diagnostics
// (canary matrix, frame chart), /engines' D3DMetal wizard, /controllers, and a `noSpace` error.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { Channel } from '@tauri-apps/api/core';
import type {
  EffectiveConfigView,
  GameDetail,
  GameSummary,
  InputEvent,
  LibraryFolderView,
  Pad,
  Settings,
  UserOverridesDto,
  UserOverridesView
} from './bindings.ts';
import { core } from './core.svelte.ts';
import { jobOrigins } from './joborigins.svelte.ts';
import { emptyOverrides } from './overrides.ts';
import { playControl } from './playcontrol.svelte.ts';
import { applyEvent, emptyState } from './reduce.ts';
import en from './strings/en.json';
import { game, rustSend, tick } from './testing.ts';
import { Toasts as ToastStore } from './toasts.svelte.ts';
import { warmer } from './warm.ts';
import DownloadQr from './components/DownloadQr.svelte';
import ErrorNotice from './components/ErrorNotice.svelte';
import GameView from './components/GameView.svelte';
import LibraryView from './components/LibraryView.svelte';
import Toasts from './components/Toasts.svelte';

vi.mock('$app/navigation', () => ({ goto: vi.fn(async () => undefined) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/game'), status: 200, error: null, params: {} } }));

const Storage = (await import('../routes/storage/+page.svelte')).default;
const SettingsPage = (await import('../routes/settings/+page.svelte')).default;
const Diagnostics = (await import('../routes/diagnostics/+page.svelte')).default;
const Engines = (await import('../routes/engines/+page.svelte')).default;
const Controllers = (await import('../routes/controllers/+page.svelte')).default;

const SHELTER = 'steam:588430';
const EXHAUSTED = 'steam:3000003';
const ANTICHEAT = 'steam:3000004';
const LINUX = 'steam:3000001';
const MAC = 'steam:3000005';

let calls: Array<[string, Record<string, unknown>]> = [];
let details: Record<string, GameDetail> = {};
let stored: UserOverridesView = emptyOverrides();
let confirmAnswer = true;
let picked: string | null = null;
let settings: Settings;
let folders: LibraryFolderView[] = [];
let pads: Pad[] = [];
let writeText = vi.fn(async (_t: string) => undefined);
let inputChannel: Channel<InputEvent> | null = null;
const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);

function summary(id: string, title: string, over: Partial<GameSummary> = {}): GameSummary {
  return game(id, title, over);
}

function detailOf(s: GameSummary, over: Partial<GameDetail> = {}): GameDetail {
  return {
    summary: s,
    builds: [{ platform: 'windows', arches: ['x86_64'], drm: { kind: 'steamworks' } }],
    scan: null,
    prefix: 'steam-5f3c2a10-67e29fb3',
    chain: ['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk'],
    gameMode: null,
    cloud: null,
    steamLaunch: 'direct',
    flags: [],
    lastSession: null,
    installDir: null,
    ...over
  };
}

const explain = (): EffectiveConfigView => ({
  game: SHELTER,
  prefix: null,
  runtime: 'runtime/sikarugir-11.0_1',
  chain: [],
  values: [
    { key: 'graphics.hud', value: 'true', layer: { kind: 'user' }, origin: { file: 'games/steam-588430/overrides.toml', key: 'graphics.hud' } },
    { key: 'graphics.max_fps', value: '60', layer: { kind: 'user' }, origin: { file: 'games/steam-588430/overrides.toml', key: 'graphics.max_fps' } },
    { key: 'graphics.chain', value: 'dxvk-macos-1.10.3,dxmt-0.80,wined3d-vk', layer: { kind: 'learned' }, origin: { file: 'games/steam-588430/learned.toml', key: 'graphics.chain' } },
    { key: 'runtime.retina', value: 'true', layer: { kind: 'recipe', value: { id: '588430', rev: '3' } }, origin: { file: 'recipes/steam/588430.toml', key: 'runtime.retina' } },
    { key: 'launch.args', value: '-screen-fullscreen 0 -logfile -', layer: { kind: 'recipe', value: { id: '588430', rev: '3' } }, origin: { file: 'recipes/steam/588430.toml', key: 'launch.args' } }
  ],
  rejections: []
});

function world() {
  const shelter = summary(SHELTER, 'Fallout Shelter', { renderer: 'dxvk-macos-1.10.3', launcher: null });
  details = {
    [SHELTER]: detailOf(shelter, {
      chain: ['dxvk-macos-1.10.3', 'dxmt-0.80', 'wined3d-vk'],
      learned: { renderer: 'dxvk-macos-1.10.3', wins: 1 },
      launchVariants: [
        { index: 0, description: 'Play Fallout Shelter', exe: 'FalloutShelter.exe', args: '' },
        { index: 1, description: 'Play in windowed mode', exe: 'FalloutShelter.exe', args: '-screen-fullscreen 0' }
      ]
    }),
    [EXHAUSTED]: detailOf(summary(EXHAUSTED, 'Fake Exhausted Game', { state: 'needsAttention', rating: 'bronze' }), {
      chain: [],
      attention: {
        attempts: [
          { renderer: 'dxmt-0.80', outcome: { kind: 'crash', code: -1073741819, signature: null }, at: '2026-11-09T10:00:00Z' },
          { renderer: 'dxvk-macos-1.10.3', outcome: { kind: 'crash', code: -1073741819, signature: null }, at: '2026-11-09T10:00:41Z' },
          { renderer: 'wined3d-vk', outcome: { kind: 'noWindow' }, at: '2026-11-09T10:01:52Z' }
        ],
        rejections: ['d3dmetal: not imported'],
        lastLog: 'fake:session-log/3000003'
      }
    }),
    [ANTICHEAT]: detailOf(
      summary(ANTICHEAT, 'Fake Anti-Cheat Game', { rating: 'silver', stale: true, anticheatSupport: 'notSupported', launcher: 'ubisoft-connect' }),
      {
        flags: ['anticheat-eac'],
        scan: { game: ANTICHEAT, api: 'd3d11', bitness: 'x64', engine: 'unreal4', drm: { kind: 'steamworks' }, anticheat: 'eac', launcher: 'ubisoft-connect', redists: [], manifestOnly: false },
        staleness: { badge: 'stale', label: 'Rated on an older macOS', testedOn: 'macOS 15.4' },
        flagViews: [
          { flag: 'anticheat-eac', severity: 'blocks', label: 'Easy Anti-Cheat', explanation: 'Its anti-cheat refuses to run.', source: 'anticheat-202610' },
          { flag: 'draft-recipe', severity: 'info', label: 'Fixes from umu-protonfixes', explanation: '', source: 'protonfixes' }
        ]
      }
    ),
    [LINUX]: detailOf(summary(LINUX, 'Fake Linux-only Game', { state: 'notInstalled', rating: 'untested', linuxOnly: true, handler: { kind: 'steamac', available: true } }), {
      builds: [{ platform: 'linux', arches: ['x86_64'], drm: { kind: 'none' } }],
      prefix: null
    }),
    [MAC]: detailOf(summary(MAC, 'Fake Mac-native Game', { state: 'notInstalled', rating: 'untested', macNative: true, handler: { kind: 'nativeSteam', available: true } }), {
      builds: [
        { platform: 'macos', arches: ['arm64'], drm: { kind: 'none' } },
        { platform: 'windows', arches: ['x86_64'], drm: { kind: 'none' } }
      ],
      prefix: null
    })
  };
}

function serve(over: Record<string, (a: Record<string, unknown>) => unknown> = {}) {
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push([cmd, a]);
    if (over[cmd]) return over[cmd](a);
    switch (cmd) {
      case 'game_get':
        return details[a.id as string];
      case 'games_list': {
        const games = Object.values(details).map((d) => d.summary);
        return { games, total: games.length, offset: 0 };
      }
      case 'protondb_hint':
        return a.appid === 3000004
          ? { appid: 3000004, tier: 'untested', reports: 2, snapshot: 'live', source: 'live', fetchedAt: '2026-11-09T08:00:00Z', pending: true }
          : { appid: a.appid, tier: 'gold', reports: 412, snapshot: '202610', source: 'sidecar', confidence: 'strong', bestTier: 'platinum', trendingTier: 'gold', oobRateMilli: 640 };
      case 'anticheat_hint':
        return a.appid === 3000004
          ? { appid: 3000004, support: 'notSupported', label: 'Kernel anti-cheat: not supported', anticheats: ['easy-anti-cheat'], flags: ['anticheat-eac'], snapshot: '202610' }
          : null;
      case 'snapshots_list':
        return [];
      case 'game_warm':
      case 'game_reset_learned':
      case 'reveal':
      case 'session_stop':
      case 'library_folder_remove':
      case 'open_known_page':
      case 'session_log_tail':
        return null;
      case 'game_overrides_get':
        return stored;
      case 'game_overrides_set': {
        stored = { ...emptyOverrides(), ...(a.overrides as UserOverridesDto) } as UserOverridesView;
        return explain();
      }
      case 'game_explain':
        return explain();
      case 'game_play':
        return { session: '01JC0000000000000000000009' };
      case 'game_open_external':
        return a.id === LINUX ? { handler: 'steamac', action: 'run', launched: true } : { handler: 'nativeSteam', action: 'install', launched: true };
      case 'diag_bundle':
      case 'steam_adopt':
      case 'storage_purge':
      case 'canaries_run':
        return { job: 31 };
      case 'confirm_destructive':
        return confirmAnswer;
      case 'pick_path':
        return picked;
      case 'settings_get':
        return settings;
      case 'settings_set':
        settings = { ...settings, ...Object.fromEntries(Object.entries(a.patch as object).filter(([, v]) => v !== null)) };
        return settings;
      case 'library_folders_list':
        return folders;
      case 'library_folder_add': {
        const f: LibraryFolderView = { id: 'lf-4', display: a.path as string, path: 'fake:lf-4', drive: 'v', connected: true, apps: 0, free: 1e12 };
        folders = [...folders, f];
        return f;
      }
      case 'storage_report':
        return {
          free: 7_000_000_000,
          reserve: 5_000_000_000,
          games: [{ game: SHELTER, title: 'Fallout Shelter', files: 812e6, prefix: 41e6, snapshots: 4e6 }],
          artifacts: 1.24e9,
          archives: 310e6,
          caches: 96e6,
          logs: 12e6,
          volumes: [
            { mount: 'fake:volume/Macintosh HD', free: 7_000_000_000, total: 994e9, dataRoot: true, folders: ['default'] },
            { mount: 'volume:/Volumes/Games', free: 412e9, total: 1863e9, dataRoot: false, folders: ['lf-2'] },
            { mount: 'volume:/System/Volumes/Data', free: 7_000_000_000, total: 994e9, dataRoot: false, folders: [] }
          ]
        };
      case 'doctor':
        return { checks: [{ id: 'rosetta', status: 'ok', message: 'Rosetta 2 is installed' }], installed: 3, leaks: [], stagingLeftovers: 0, reindexed: null, killed: null };
      case 'canary_reports':
        return [
          { case: 'd3d11tri', renderer: 'dxmt-0.80', runtime: 'runtime/sikarugir-11.0_1', verdict: 'pass', at: '2026-11-09T09:00:00Z' },
          { case: 'd3d12tri', renderer: 'vkd3d-wine', runtime: 'runtime/sikarugir-11.0_1', verdict: 'fail', at: '2026-11-09T09:00:00Z' }
        ];
      case 'session_frames':
        return {
          session: a.session,
          frames: 660,
          steadyFrom: 60,
          points: [
            { tMs: 1840, frameMilli: 33340 },
            { tMs: 2300, frameMilli: 16670 },
            { tMs: 3000, frameMilli: 8330 },
            { tMs: 7300, frameMilli: 8330 }
          ]
        };
      case 'artifacts_list':
        return [
          { id: 'runtime/sikarugir-11.0_1', kind: 'runtime', version: '11.0_1', state: 'installed', sha256: null, size: 1e9, licence: 'LGPL-2.1', redistributable: true, tier: null, onboarding: true, referents: 2 },
          { id: 'imported/d3dmetal-3.0', kind: 'imported', version: '3.0', state: 'userImported', sha256: null, size: 5e8, licence: 'Apple', redistributable: false, tier: null, onboarding: false, referents: 1 }
        ];
      case 'd3dmetal_detect':
        return null;
      case 'controllers_list':
        return pads;
      case 'controllers_set_raw_hid':
        pads = pads.map((p) => (p.id === a.pad ? { ...p, rawHid: a.rawHid as boolean | null } : p));
        return pads;
      case 'controllers_test':
        inputChannel = a.onEvent as Channel<InputEvent>;
        return { session: '01JC00000000000000000000T1' };
      default:
        throw new Error(`unexpected ${cmd}`);
    }
  });
}

beforeEach(() => {
  calls = [];
  stored = { ...emptyOverrides(), maxFps: 60, hud: true, launchVariant: 1 };
  confirmAnswer = true;
  picked = null;
  inputChannel = null;
  settings = {
    steamClientIdleTimeoutMin: 10,
    speculativeWarm: true,
    maxGuiSessions: 1,
    stopGamesOnQuit: true,
    pauseDownloadsWhilePlaying: true,
    verboseLogs: false,
    checkForUpdates: true,
    experimentalRenderers: false
  };
  folders = [
    { id: 'default', display: '~/Library/Application Support/jmac/steam/library', path: 'fake:lf-1', drive: 's', connected: true, apps: 2, free: 80e9 },
    { id: 'lf-2', display: '/Volumes/Games/SteamLibrary', path: 'fake:lf-2', drive: 't', connected: true, apps: 3, free: 412e9 },
    { id: 'lf-3', display: '/Volumes/Backup/SteamLibrary', path: 'fake:lf-3', drive: 'u', connected: false, apps: 1 }
  ];
  pads = [
    { id: '054c:0ce6', name: 'DualSense Wireless Controller', seenByMacos: true, seenByWine: true, batteryPercent: 80, duplicate: false, rawHid: true },
    { id: '045e:0b13', name: 'Xbox Wireless Controller', seenByMacos: true, seenByWine: true, batteryPercent: null, duplicate: true, rawHid: null }
  ];
  writeText = vi.fn(async (_t: string) => undefined);
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
  world();
  core.ui = emptyState();
  sessionStorage.clear();
  jobOrigins.clear();
  playControl.reset();
  warmer.enabled = false;
  serve();
});

afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

describe('/game/[id] in the m4 world', () => {
  it('a blocking flag replaces Play; anti-cheat, "Needs <launcher>", staleness and a draft fix that applies nothing', async () => {
    render(GameView, { id: ANTICHEAT });
    await screen.findByTestId('game-title');
    await tick();
    expect(screen.queryByTestId('play-button')).toBeNull();
    const blocked = screen.getByTestId('play-blocked');
    expect(blocked.textContent).toContain(en.game.blocked);
    expect(blocked.textContent).toContain('Easy Anti-Cheat');
    expect(screen.getByTestId('anticheat').textContent).toBe('Kernel anti-cheat: not supported');
    expect(screen.getByTestId('anticheat-support').dataset.support).toBe('notSupported');
    expect(screen.getByTestId('launcher').textContent).toBe('Needs Ubisoft Connect');
    expect(screen.getByTestId('staleness').textContent?.trim()).toBe('Rated on an older macOS');
    expect(screen.getByTestId('staleness').getAttribute('title')).toBe('Last tested on macOS 15.4');
    const draft = screen.getByTestId('draft-fix');
    expect(draft.textContent).toContain(en.game.draft);
    expect(draft.textContent).toContain(en.game.draftBody);
    // The blocking flag is not listed twice, and the bare flag gives way to the views.
    expect(screen.queryAllByTestId('flag-view')).toHaveLength(0);
    expect(screen.queryAllByTestId('issue')).toHaveLength(0);
    const pdb = screen.getByTestId('protondb');
    expect(pdb.dataset.source).toBe('live');
    expect(pdb.textContent).toContain('Too few Linux players have rated it yet (2 reports).');
    expect(pdb.textContent).toContain(en.game.protondbNotApplied);
  });

  it('"Needs attention": what was tried, Try Again, Forget What Was Learned, Copy Details, Show Log', async () => {
    render(GameView, { id: EXHAUSTED });
    const card = await screen.findByTestId('attention');
    expect(card.dataset.attempts).toBe('3');
    expect(screen.getAllByTestId('attention-attempt').map((a) => a.dataset.renderer)).toEqual(['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk']);
    expect(screen.getAllByTestId('attention-attempt')[2]?.textContent).toContain(en.game.outcome.noWindow);
    // The core's UTC time, shown in this Mac's time zone.
    expect(screen.getAllByTestId('attention-attempt')[1]?.textContent).toContain(
      new Date('2026-11-09T10:00:41Z').toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
    );
    expect(screen.getByTestId('attention-skipped').textContent).toContain('d3dmetal: not imported');
    await fireEvent.click(screen.getByTestId('attention-copy'));
    await tick();
    expect(writeText).toHaveBeenCalledOnce();
    expect(writeText.mock.calls[0]?.[0]).toContain('Fake Exhausted Game: This game needs attention');
    expect(screen.getByTestId('attention-note').textContent).toBe(en.game.attention.copied);
    await fireEvent.click(screen.getByTestId('attention-forget'));
    await tick();
    expect(called('game_reset_learned')).toEqual([{ id: EXHAUSTED }]);
    await fireEvent.click(screen.getByTestId('attention-log'));
    await tick();
    expect(called('reveal')).toEqual([{ path: 'fake:session-log/3000003' }]);
    await fireEvent.click(screen.getByTestId('attention-retry'));
    await tick();
    expect(called('game_play')).toEqual([{ id: EXHAUSTED, options: {} }]);
  });

  it('"Try Again" never stops a running game (review: it was the phase\'s main action, Stop)', async () => {
    const sid = '01JC0000000000000000000021';
    core.ui.sessions[sid] = { id: sid, game: EXHAUSTED, title: 'Fake Exhausted Game', state: { state: 'running', gameMode: 'on' }, p50Milli: null, p99Milli: null, fallback: null };
    render(GameView, { id: EXHAUSTED });
    await screen.findByTestId('attention');
    expect(screen.getByTestId('play-button').dataset.phase).toBe('running');
    const retry = screen.getByTestId('attention-retry') as HTMLButtonElement;
    expect(retry.disabled).toBe(true);
    await fireEvent.click(retry);
    await tick();
    expect(called('session_stop')).toEqual([]);
    expect(called('game_play')).toEqual([]);
    // Once it exited, Try Again plays it.
    core.ui.sessions[sid] = { ...core.ui.sessions[sid]!, state: { state: 'exited', outcome: { kind: 'cleanExit', code: 0 } } };
    await tick(5);
    expect((screen.getByTestId('attention-retry') as HTMLButtonElement).disabled).toBe(false);
    await fireEvent.click(screen.getByTestId('attention-retry'));
    await tick();
    expect(called('game_play')).toHaveLength(1);
    expect(called('session_stop')).toEqual([]);
  });

  it('a blocked game that is running keeps Stop on its page (review: the flag hid Stop and Cancel)', async () => {
    const sid = '01JC0000000000000000000022';
    core.ui.sessions[sid] = { id: sid, game: ANTICHEAT, title: 'Fake Anti-Cheat Game', state: { state: 'running', gameMode: 'on' }, p50Milli: null, p99Milli: null, fallback: null };
    render(GameView, { id: ANTICHEAT });
    await screen.findByTestId('game-title');
    await tick();
    expect(screen.queryByTestId('play-blocked')).toBeNull();
    const stop = screen.getByTestId('play-button');
    expect(stop.dataset.phase).toBe('running');
    await fireEvent.click(stop);
    await tick();
    expect(called('session_stop')).toEqual([{ id: sid, mode: 'graceful' }]);
    // Ended: the flag stands in for Play again.
    core.ui.sessions[sid] = { ...core.ui.sessions[sid]!, state: { state: 'exited', outcome: { kind: 'stoppedByUser' } } };
    await tick(5);
    expect(screen.getByTestId('play-blocked')).toBeTruthy();
    expect(screen.queryByTestId('play-button')).toBeNull();
  });

  it('a Linux-only title opens in steamac instead of Play', async () => {
    render(GameView, { id: LINUX });
    const handoff = await screen.findByTestId('handoff');
    expect(screen.queryByTestId('play-button')).toBeNull();
    expect(handoff.dataset.kind).toBe('steamac');
    expect(screen.getByTestId('handoff-button').textContent).toBe('Open in steamac');
    await fireEvent.click(screen.getByTestId('handoff-button'));
    await tick();
    expect(called('game_open_external')).toEqual([{ id: LINUX }]);
    expect(screen.getByTestId('handoff-note').textContent).toBe('Opened steamac.');
  });

  it('a Mac-native title plays in Steam for Mac, with no Get for its Windows build (review)', async () => {
    render(GameView, { id: MAC });
    await screen.findByTestId('handoff');
    await tick();
    expect(screen.queryByTestId('play-button')).toBeNull();
    const button = screen.getByTestId('handoff-button');
    expect(button.textContent).toBe('Play in Steam');
    expect(button.classList.contains('primary')).toBe(true);
    expect(called('game_overrides_get')).toEqual([{ id: MAC }]);
    await fireEvent.click(button);
    await tick();
    expect(screen.getByTestId('handoff-note').textContent).toBe('Opened Steam for Mac to install the game.');
    expect(called('steam_install')).toEqual([]);
  });

  it('a Mac-native title whose stored source is Windows offers Get, with Play in Steam beside it', async () => {
    stored = { ...emptyOverrides(), source: 'windows' };
    render(GameView, { id: MAC });
    await screen.findByTestId('handoff');
    await tick(5);
    expect(screen.getByTestId('play-button').textContent?.trim()).toBe(en.play.get);
    expect(screen.getByTestId('handoff-button').classList.contains('primary')).toBe(false);
  });

  it('an installed Mac-native title (its Windows build) keeps Play', async () => {
    details[MAC] = { ...details[MAC]!, summary: { ...details[MAC]!.summary, state: 'installed' } };
    render(GameView, { id: MAC });
    await screen.findByTestId('handoff');
    await tick();
    expect(screen.getByTestId('play-button').textContent?.trim()).toBe(en.play.play);
    expect(called('game_overrides_get')).toEqual([]);
  });

  it('shows the learned winner and a game-scoped diagnostics bundle', async () => {
    render(GameView, { id: SHELTER });
    const learned = await screen.findByTestId('learned');
    expect(learned.dataset.renderer).toBe('dxvk-macos-1.10.3');
    expect(learned.textContent).toContain('Vulkan: DXVK works best here.');
    expect(learned.textContent).toContain('Good runs with it: 1');
    await tick();
    expect(screen.getByTestId('protondb-details').textContent).toBe('Best report: Plays perfectly · 64% ran without changes · Confidence: strong');
    // The settings tabs read nothing until Advanced opens.
    expect(called('game_overrides_get')).toHaveLength(0);
    await fireEvent.click(screen.getByTestId('game-bundle'));
    await tick();
    expect(called('diag_bundle')).toEqual([{ scope: { kind: 'game', game: SHELTER } }]);
  });
});

describe('the settings tabs (D1)', () => {
  async function openSettings(id = SHELTER) {
    render(GameView, { id });
    const adv = (await screen.findByTestId('advanced')) as HTMLDetailsElement;
    adv.open = true;
    await fireEvent(adv, new Event('toggle'));
    await tick(5);
    return screen.getByTestId('game-settings');
  }
  const sent = () => called('game_overrides_set').map((a) => a.overrides as UserOverridesDto);

  it('shows each value with its layer, and a change sends the whole layer back', async () => {
    await openSettings();
    expect(called('game_overrides_get')).toEqual([{ id: SHELTER }]);
    expect((screen.getByTestId('setting-hud') as HTMLSelectElement).value).toBe('on');
    expect((screen.getByTestId('setting-maxFps') as HTMLSelectElement).value).toBe('60');
    const now = screen.getAllByTestId('setting-now').find((e) => e.dataset.key === 'runtime.retina');
    expect(now?.textContent).toBe('Now: true · Recipe for this game (revision 3)');
    await fireEvent.change(screen.getByTestId('setting-retina'), { target: { value: 'off' } });
    await tick();
    expect(sent()).toHaveLength(1);
    expect(sent()[0]).toMatchObject({ retina: false, maxFps: 60, hud: true, launchVariant: 1, chain: null });
    expect(screen.getByTestId('settings-note').textContent).toBe(en.game.settings.saved);
    // The game page reads the game again after a change.
    expect(called('game_get').length).toBeGreaterThanOrEqual(2);
    await fireEvent.change(screen.getByTestId('setting-maxFps'), { target: { value: '0' } });
    await tick();
    expect(sent()[1]).toMatchObject({ retina: false, maxFps: 0, hud: true });
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'input') as HTMLElement);
    await fireEvent.change(screen.getByTestId('setting-cursorClipping'), { target: { value: 'on' } });
    await tick();
    expect(sent()[2]).toMatchObject({ cursorClipping: true, retina: false });
  });

  it('reorders the chain with Move Up/Down and by drag and drop, then saves or resets it', async () => {
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'graphics') as HTMLElement);
    const order = () => screen.getAllByTestId('chain-step').map((s) => s.dataset.renderer);
    expect(order()).toEqual(['dxvk-macos-1.10.3', 'dxmt-0.80', 'wined3d-vk']);
    expect((screen.getByTestId('chain-save') as HTMLButtonElement).disabled).toBe(true);
    // The chain in effect, in display names (finding 17: the raw ids were on screen).
    const chainNow = screen.getAllByTestId('setting-now').find((e) => e.dataset.key === 'graphics.chain');
    expect(chainNow?.textContent).toBe('Now: Vulkan: DXVK, Metal: DXMT, Vulkan: Compatibility · Learned on this Mac');
    await fireEvent.click(screen.getAllByTestId('chain-up')[1] as HTMLElement);
    expect(order()).toEqual(['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk']);
    // Drag the last step onto the first.
    const steps = screen.getAllByTestId('chain-step');
    const data = new Map<string, string>();
    const dataTransfer = { setData: (k: string, v: string) => data.set(k, v), getData: (k: string) => data.get(k) ?? '' };
    await fireEvent.dragStart(steps[2] as HTMLElement, { dataTransfer });
    await fireEvent.dragOver(steps[0] as HTMLElement, { dataTransfer });
    await fireEvent.drop(steps[0] as HTMLElement, { dataTransfer });
    expect(order()).toEqual(['wined3d-vk', 'dxmt-0.80', 'dxvk-macos-1.10.3']);
    await fireEvent.click(screen.getByTestId('chain-save'));
    await tick();
    expect(sent()[0]).toMatchObject({ chain: ['wined3d-vk', 'dxmt-0.80', 'dxvk-macos-1.10.3'], maxFps: 60, hud: true });
    await fireEvent.click(screen.getByTestId('chain-reset'));
    await tick();
    expect(sent()[1]?.chain).toBeNull();
    // The learned winner, and forgetting it.
    expect(screen.getByTestId('settings-learned').textContent).toContain('Vulkan: DXVK');
    await fireEvent.click(screen.getByTestId('forget-learned'));
    await tick();
    expect(called('game_reset_learned')).toEqual([{ id: SHELTER }]);
  });

  it("Launch Options: PICS's entries, extra arguments, and the Steam launch option to copy", async () => {
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'launch') as HTMLElement);
    const variants = screen.getAllByTestId('launch-variant');
    expect(variants.map((v) => v.dataset.index)).toEqual(['0', '1']);
    expect((variants[1]?.querySelector('input') as HTMLInputElement).checked).toBe(true);
    await fireEvent.click(variants[0]?.querySelector('input') as HTMLInputElement);
    await tick();
    expect(sent()[0]).toMatchObject({ launchVariant: 0, maxFps: 60 });
    // The field shows what the game gets now, and says that typed arguments replace them.
    expect((screen.getByTestId('launch-args') as HTMLInputElement).placeholder).toBe('-screen-fullscreen 0 -logfile -');
    expect(screen.getByTestId('game-settings').textContent).toContain(en.game.settings.argsHint);
    await fireEvent.input(screen.getByTestId('launch-args'), { target: { value: '-windowed -name "My Save"' } });
    await fireEvent.click(screen.getByTestId('launch-args-save'));
    await tick();
    expect(sent()[1]?.args).toEqual(['-windowed', '-name', 'My Save']);
    // No line from the core (R3): nothing composed here to copy, whatever the arguments.
    expect((screen.getByTestId('steam-option-copy') as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByTestId('steam-option-text')).toBeNull();
    expect(screen.getByTestId('steam-option-hint').textContent).toBe(en.game.settings.steamOptionPending);
    // Clearing the arguments stores none.
    await fireEvent.input(screen.getByTestId('launch-args'), { target: { value: '  ' } });
    await fireEvent.click(screen.getByTestId('launch-args-save'));
    await tick();
    expect(sent()[2]?.args).toBeNull();
  });

  it('an argument with a quote is stored as it was, and Save stays off until it changes', async () => {
    stored = { ...emptyOverrides(), args: ["it's", '-cfg="x.cfg"'] };
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'launch') as HTMLElement);
    expect((screen.getByTestId('launch-args-save') as HTMLButtonElement).disabled).toBe(true);
  });

  it('Copy Steam Launch Option copies the line the core provides, and only that', async () => {
    details[SHELTER] = { ...details[SHELTER]!, steamLaunchOption: '"C:\\ProgramData\\wintomac\\wtm-relay.exe" %command%' } as GameDetail;
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'launch') as HTMLElement);
    const line = '"C:\\ProgramData\\wintomac\\wtm-relay.exe" %command%';
    expect(screen.getByTestId('steam-option-text').textContent).toBe(line);
    expect(screen.getByTestId('steam-option-hint').textContent).toBe(en.game.settings.steamOptionHint);
    await fireEvent.click(screen.getByTestId('steam-option-copy'));
    await tick();
    expect(writeText).toHaveBeenCalledWith(line);
    expect(screen.getByTestId('settings-note').textContent).toBe(en.game.settings.steamOptionCopied);
  });

  it('Compatibility: synchronisation, how a Steam game starts, and the version to play when there are several', async () => {
    // Advanced is there once the game is installed (here its Windows build).
    details[MAC] = { ...details[MAC]!, summary: { ...details[MAC]!.summary, state: 'installed' } };
    await openSettings(MAC);
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'compat') as HTMLElement);
    expect(screen.getByTestId('setting-sync')).toBeTruthy();
    expect(screen.getByTestId('setting-steamLaunch')).toBeTruthy();
    await fireEvent.change(screen.getByTestId('setting-source'), { target: { value: 'windows' } });
    await tick();
    expect(sent()[0]).toMatchObject({ source: 'windows' });
  });

  it("a failed game_explain keeps the stored values; a change still sends them (review: the layer was wiped)", async () => {
    stored = { ...emptyOverrides(), maxFps: 60, hud: true, launchVariant: 1, args: ['-windowed'], chain: ['dxmt-0.80'] };
    serve({
      game_explain: () => {
        throw { kind: 'conflict', message: 'sync differs from the prefix', detail: null, space: null, notImplemented: false };
      }
    });
    await openSettings();
    expect(screen.getByTestId('settings-explain-failed').textContent).toBe(en.game.settings.explainFailed);
    expect(screen.getByTestId('error-notice')).toBeTruthy();
    expect(screen.queryAllByTestId('setting-now')).toHaveLength(0);
    expect((screen.getByTestId('setting-hud') as HTMLSelectElement).value).toBe('on');
    expect((screen.getByTestId('setting-retina') as HTMLSelectElement).disabled).toBe(false);
    await fireEvent.change(screen.getByTestId('setting-retina'), { target: { value: 'on' } });
    await tick();
    expect(sent()[0]).toMatchObject({ retina: true, hud: true, maxFps: 60, launchVariant: 1, args: ['-windowed'], chain: ['dxmt-0.80'] });
  });

  it('a failed game_overrides_get leaves every control off and sends nothing; Retry reads it again', async () => {
    let fail = true;
    serve({
      game_overrides_get: () => {
        if (fail) throw { kind: 'timeout', message: 'the core did not answer', detail: null, space: null, notImplemented: false };
        return stored;
      }
    });
    await openSettings();
    for (const id of ['setting-retina', 'setting-hud', 'setting-maxFps']) expect((screen.getByTestId(id) as HTMLSelectElement).disabled).toBe(true);
    await fireEvent.change(screen.getByTestId('setting-retina'), { target: { value: 'on' } });
    await tick();
    expect(sent()).toHaveLength(0);
    fail = false;
    await fireEvent.click(screen.getByTestId('error-notice').querySelector('button') as HTMLButtonElement);
    await tick(5);
    expect((screen.getByTestId('setting-hud') as HTMLSelectElement).value).toBe('on');
    expect((screen.getByTestId('setting-retina') as HTMLSelectElement).disabled).toBe(false);
  });

  it('a set the core stored but could not explain is read back, so the next change keeps it (review)', async () => {
    serve({
      game_overrides_set: (a) => {
        stored = { ...emptyOverrides(), ...(a.overrides as UserOverridesDto) } as UserOverridesView;
        throw { kind: 'conflict', message: 'sync differs from the prefix', detail: null, space: null, notImplemented: false };
      }
    });
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'compat') as HTMLElement);
    await fireEvent.change(screen.getByTestId('setting-sync'), { target: { value: 'server' } });
    await tick(5);
    expect(screen.getByTestId('error-notice')).toBeTruthy();
    expect(called('game_overrides_get')).toHaveLength(2);
    expect((screen.getByTestId('setting-sync') as HTMLSelectElement).value).toBe('server');
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'display') as HTMLElement);
    await fireEvent.change(screen.getByTestId('setting-hud'), { target: { value: 'off' } });
    await tick(5);
    expect(sent()[1]).toMatchObject({ hud: false, sync: 'server', maxFps: 60 });
  });

  it('a change the core refused draws the control back to what is stored', async () => {
    serve({
      game_overrides_set: () => {
        throw { kind: 'invalidInput', message: 'no', detail: null, space: null, notImplemented: false };
      }
    });
    await openSettings();
    await fireEvent.change(screen.getByTestId('setting-hud'), { target: { value: 'off' } });
    await tick(5);
    expect((screen.getByTestId('setting-hud') as HTMLSelectElement).value).toBe('on');
  });

  it('a reorder or typed arguments not saved yet survive saving another setting and a library event (review)', async () => {
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'graphics') as HTMLElement);
    const order = () => screen.getAllByTestId('chain-step').map((x) => x.dataset.renderer);
    await fireEvent.click(screen.getAllByTestId('chain-down')[0] as HTMLElement);
    expect(order()).toEqual(['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk']);
    await fireEvent.change(screen.getByTestId('setting-experimental'), { target: { value: 'on' } });
    await tick(5);
    core.ui.libraryRev += 1;
    await tick(5);
    expect(order()).toEqual(['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk']);
    expect((screen.getByTestId('chain-save') as HTMLButtonElement).disabled).toBe(false);
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'launch') as HTMLElement);
    await fireEvent.input(screen.getByTestId('launch-args'), { target: { value: '-console' } });
    await fireEvent.click(screen.getAllByTestId('launch-variant')[0]?.querySelector('input') as HTMLInputElement);
    await tick(5);
    expect((screen.getByTestId('launch-args') as HTMLInputElement).value).toBe('-console');
  });

  it("the Graphics tab's Now: line follows a renderer learned while the page is open (finding: it kept the order Advanced opened with)", async () => {
    // Before the good run: the built-in order, DXMT first.
    let learnedYet = false;
    const chainValue = () =>
      learnedYet
        ? { key: 'graphics.chain', value: 'dxvk-macos-1.10.3,dxmt-0.80,wined3d-vk', layer: { kind: 'learned' as const }, origin: { file: 'games/steam-588430/learned.toml', key: 'graphics.chain' } }
        : { key: 'graphics.chain', value: 'dxmt-0.80,dxvk-macos-1.10.3,wined3d-vk', layer: { kind: 'global' as const }, origin: { file: 'catalog/selection.toml', key: 'graphics.chain' } };
    details[SHELTER] = { ...details[SHELTER]!, chain: ['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk'], learned: null };
    serve({ game_explain: () => ({ ...explain(), values: [...explain().values.filter((v) => v.key !== 'graphics.chain'), chainValue()] }) });
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'graphics') as HTMLElement);
    const order = () => screen.getAllByTestId('chain-step').map((x) => x.dataset.renderer);
    const chainNow = () => screen.getAllByTestId('setting-now').find((e) => e.dataset.key === 'graphics.chain')?.textContent;
    expect(order()).toEqual(['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk']);
    expect(chainNow()).toBe('Now: Metal: DXMT, Vulkan: DXVK, Vulkan: Compatibility · Built-in default');
    // A fallback then a good run: the core learns DXVK, and the session ends with the page open.
    learnedYet = true;
    details[SHELTER] = { ...details[SHELTER]!, chain: ['dxvk-macos-1.10.3', 'dxmt-0.80', 'wined3d-vk'], learned: { renderer: 'dxvk-macos-1.10.3', wins: 1 } };
    core.ui.sessionsEndedRev += 1;
    await tick(5);
    expect(order()).toEqual(['dxvk-macos-1.10.3', 'dxmt-0.80', 'wined3d-vk']);
    expect(chainNow()).toBe('Now: Vulkan: DXVK, Metal: DXMT, Vulkan: Compatibility · Learned on this Mac');
    // Only what is in effect is read again: the stored layer was read once, when Advanced opened.
    expect(called('game_overrides_get')).toHaveLength(1);
    expect(called('game_explain')).toHaveLength(2);
  });

  describe('a game with no graphics option (Clair Obscur: Expedition 33)', () => {
    // What the core sent for steam:1903340 before the Unreal fix: a scan with no API, so the plan
    // has no chain and explain no graphics.chain.
    const scan: NonNullable<GameDetail['scan']> = { game: SHELTER, api: null, bitness: 'x64', engine: null, drm: { kind: 'steam-stub' }, anticheat: null, launcher: null, redists: [], manifestOnly: false };
    const graphics = () => fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'graphics') as HTMLElement);
    const panel = () => screen.getByTestId('settings-panel');
    beforeEach(() => {
      details[SHELTER] = { ...details[SHELTER]!, chain: [], learned: null, scan };
      serve({ game_explain: () => ({ ...explain(), values: explain().values.filter((v) => v.key !== 'graphics.chain') }) });
    });

    it('no API: one sentence instead of the reorder hint and buttons over an empty list', async () => {
      await openSettings();
      await graphics();
      expect(screen.getByTestId('chain-empty').textContent).toBe(en.game.settings.chainNoApi);
      for (const gone of ['settings-chain', 'chain-step', 'chain-save', 'chain-reset']) expect(screen.queryByTestId(gone)).toBeNull();
      expect(panel().textContent).not.toContain(en.game.settings.chainHint);
      expect(panel().textContent).not.toContain(en.game.settings.saveOrder);
      expect(panel().textContent).not.toContain(en.game.settings.resetOrder);
      // The tab's other settings stay.
      expect(screen.getByTestId('setting-experimental')).toBeTruthy();
      // Once the game has a chain, the list is back.
      cleanup();
      details[SHELTER] = { ...details[SHELTER]!, chain: ['dxmt-0.80', 'dxvk-macos-1.10.3'], scan: { ...scan, api: 'd3d11' } };
      await openSettings();
      await graphics();
      expect(screen.queryByTestId('chain-empty')).toBeNull();
      expect(screen.getAllByTestId('chain-step').map((x) => x.dataset.renderer)).toEqual(['dxmt-0.80', 'dxvk-macos-1.10.3']);
      expect(panel().textContent).toContain(en.game.settings.chainHint);
    });

    it('an API but no option that fits: the other sentence, and a stored order that gives none can still be cleared', async () => {
      details[SHELTER] = { ...details[SHELTER]!, scan: { ...scan, api: 'd3d12' } };
      stored = { ...stored, chain: ['dxmt-0.80'] };
      await openSettings();
      await graphics();
      expect(screen.getByTestId('chain-empty').textContent).toBe(en.game.settings.chainNone);
      expect(screen.queryByTestId('settings-chain')).toBeNull();
      expect(screen.queryByTestId('chain-save')).toBeNull();
      await fireEvent.click(screen.getByTestId('chain-reset'));
      await tick();
      expect(called('game_overrides_set').map((a) => (a.overrides as UserOverridesDto).chain)).toEqual([null]);
      // With nothing stored, no button at all.
      await tick(5);
      expect(screen.getByTestId('chain-empty').textContent).toBe(en.game.settings.chainNone);
      expect(screen.queryByTestId('chain-reset')).toBeNull();
    });

    it('a plan that failed for another reason: no sentence (the error says why), and a stored order can still be cleared', async () => {
      // The empty chain is not the planner's: game_explain fails (an engine part not installed).
      stored = { ...stored, chain: ['dxmt-0.80'] };
      serve({
        game_explain: () => {
          throw { kind: 'notFound', message: 'the runtime is not installed', detail: null, space: null, notImplemented: false };
        }
      });
      await openSettings();
      await graphics();
      expect(screen.getByTestId('error-notice')).toBeTruthy();
      expect(screen.getByTestId('settings-explain-failed').textContent).toBe(en.game.settings.explainFailed);
      expect(screen.queryByTestId('chain-empty')).toBeNull();
      expect(panel().textContent).not.toContain(en.game.settings.chainNoApi);
      expect(panel().textContent).not.toContain(en.game.settings.chainNone);
      for (const gone of ['settings-chain', 'chain-step', 'chain-save']) expect(screen.queryByTestId(gone)).toBeNull();
      await fireEvent.click(screen.getByTestId('chain-reset'));
      await tick();
      expect(called('game_overrides_set').map((a) => (a.overrides as UserOverridesDto).chain)).toEqual([null]);
    });
  });

  it('the Saved line belongs to the tab whose save raised it (finding: it stayed under the other tabs)', async () => {
    await openSettings();
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'launch') as HTMLElement);
    await fireEvent.input(screen.getByTestId('launch-args'), { target: { value: '--frames 4200' } });
    await fireEvent.click(screen.getByTestId('launch-args-save'));
    await tick();
    expect(screen.getByTestId('settings-note').textContent).toBe(en.game.settings.saved);
    await fireEvent.click(screen.getAllByTestId('settings-tab').find((t) => t.dataset.tab === 'graphics') as HTMLElement);
    expect(screen.queryByTestId('settings-note')).toBeNull();
    // Back on Launch Options the save is done and its line gone; the arrow keys drop it too.
    await fireEvent.keyDown(screen.getByRole('tablist'), { key: 'ArrowRight' });
    expect(screen.getByTestId('settings-panel').dataset.tab).toBe('launch');
    expect(screen.queryByTestId('settings-note')).toBeNull();
    await fireEvent.input(screen.getByTestId('launch-args'), { target: { value: '--frames 10' } });
    await fireEvent.click(screen.getByTestId('launch-args-save'));
    await tick();
    expect(screen.getByTestId('settings-note').textContent).toBe(en.game.settings.saved);
    await fireEvent.keyDown(screen.getByRole('tablist'), { key: 'ArrowRight' });
    expect(screen.getByTestId('settings-panel').dataset.tab).toBe('compat');
    expect(screen.queryByTestId('settings-note')).toBeNull();
  });

  it('switches tabs with the arrow keys', async () => {
    await openSettings();
    const tablist = screen.getByRole('tablist');
    await fireEvent.keyDown(tablist, { key: 'ArrowRight' });
    expect(screen.getByTestId('settings-panel').dataset.tab).toBe('input');
    await fireEvent.keyDown(tablist, { key: 'ArrowLeft' });
    await fireEvent.keyDown(tablist, { key: 'ArrowLeft' });
    expect(screen.getByTestId('settings-panel').dataset.tab).toBe('compat');
  });
});

describe('library tiles (D2 badges)', () => {
  it('shows anti-cheat, launcher, stale and hand-off badges', async () => {
    render(LibraryView);
    const tiles = await screen.findAllByTestId('game-tile');
    const badges = (id: string) =>
      Array.from(tiles.find((t) => t.dataset.game === id)?.querySelectorAll<HTMLElement>('[data-testid="tile-badge"]') ?? []).map((b) => b.dataset.badge);
    expect(badges(ANTICHEAT)).toEqual(['anticheat', 'launcher', 'stale']);
    expect(badges(LINUX)).toEqual(['handler']);
    expect(badges(SHELTER)).toEqual([]);
    // The hand-off badge stands in for the bare "Linux version" chip.
    expect(tiles.find((t) => t.dataset.game === LINUX)?.textContent).not.toContain(en.library.linuxOnly);
  });
});

describe('the fallback toast', () => {
  it('shows what switched, links the game, and dismisses', async () => {
    const store = new ToastStore();
    render(Toasts, { store });
    const ui = emptyState();
    ui.sessions.s1 = { id: 's1', game: SHELTER, title: 'Fallout Shelter', state: { state: 'starting' }, p50Milli: null, p99Milli: null, fallback: null };
    store.take({ type: 'session', kind: 'fallbackAdvanced', session: 's1', from: 'dxmt-0.80', to: 'dxvk-macos-1.10.3', reason: 'DXMT failed to start; switched to DXVK', attempt: 1 }, ui);
    await tick();
    const toast = screen.getByTestId('toast');
    expect(screen.getByTestId('toast-title').textContent?.trim()).toBe('Switched to Vulkan: DXVK');
    expect(toast.querySelector('a')?.getAttribute('href')).toBe('/game/steam%3A588430');
    expect(screen.getByTestId('toast-detail').textContent).toBe('DXMT failed to start; switched to DXVK');
    expect(toast.textContent).toContain('Try 2');
    await fireEvent.click(screen.getByTestId('toast-dismiss'));
    expect(screen.queryByTestId('toast')).toBeNull();
    store.clear();
  });
});

describe('/storage', () => {
  it('shows the disks, the folders and their state, game links, and the low-space banner', async () => {
    render(Storage);
    const volumes = await screen.findAllByTestId('storage-volume');
    expect(volumes.map((v) => v.dataset.root)).toEqual(['true', 'false', 'false']);
    const names = volumes.map((v) => v.querySelector('strong')?.textContent);
    // FakeCore's spelling, an external disk by name, and the core's `volume:` path without it (R8).
    expect(names).toEqual(['Macintosh HD', 'Games', '/System/Volumes/Data']);
    expect(volumes[0]?.textContent).toContain(en.storage.dataRoot);
    expect(volumes[1]?.querySelector('[data-testid="volume-free"]')?.textContent).toBe('412 GB free of 1.9 TB');
    // A disk lists its folders by location, not by internal id (review).
    await tick(5);
    expect(screen.getAllByTestId('volume-folders').map((f) => f.textContent)).toEqual([
      'Library folders: ~/Library/Application Support/jmac/steam/library',
      'Library folders: /Volumes/Games/SteamLibrary'
    ]);
    // 7 GB free against a 5 GB reserve.
    expect(screen.getByTestId('storage-low').textContent).toContain('5.0 GB');
    await tick();
    const rows = screen.getAllByTestId('library-folder');
    expect(rows.map((r) => r.dataset.connected)).toEqual(['true', 'true', 'false']);
    expect(rows[2]?.querySelector('[data-testid="folder-disconnected"]')?.textContent).toBe(en.steam.folders.disconnected);
    expect(rows[1]?.querySelector('[data-testid="folder-free"]')?.textContent).toBe('412 GB free');
    // Read-only here: no folder actions on /storage.
    expect(screen.queryByTestId('folder-add')).toBeNull();
    expect(screen.getByTestId('storage-game-link').getAttribute('href')).toBe('/game/steam%3A588430');
    expect(screen.queryByTestId('storage-readonly')).toBeNull();
  });

  it('says the disk is full when the core turned read-only (m4-readonly), even once its notice is dismissed', async () => {
    applyEvent(core.ui, { type: 'notice', level: 'error', code: 'coreReadOnly', message: 'disk full' });
    render(Storage);
    expect((await screen.findByTestId('storage-readonly')).textContent).toBe(en.storage.readOnly);
    expect(screen.queryByTestId('storage-low')).toBeNull();
    // What the notice bar's Dismiss does (review: the banner went, and "low space" took its place).
    core.ui.notices.splice(0, core.ui.notices.length);
    await tick(5);
    expect(screen.getByTestId('storage-readonly')).toBeTruthy();
    expect(screen.queryByTestId('storage-low')).toBeNull();
  });
});

describe('/settings', () => {
  it('turns ProtonDB online on, adds a folder, adopts a library and removes a folder', async () => {
    render(SettingsPage);
    const box = (await screen.findByTestId('setting-protondbOnline')) as HTMLInputElement;
    expect(box.checked).toBe(false);
    await fireEvent.click(box);
    await tick();
    expect(called('settings_set')).toEqual([{ patch: { protondbOnline: true } }]);
    await tick();
    expect(screen.getAllByTestId('library-folder')).toHaveLength(3);
    // The default folder cannot be removed.
    expect(screen.getAllByTestId('library-folder')[0]?.querySelector('[data-testid="folder-remove"]')).toBeNull();
    picked = '/Volumes/New/SteamLibrary';
    await fireEvent.click(screen.getByTestId('folder-add'));
    await tick(5);
    expect(called('library_folder_add')).toEqual([{ path: '/Volumes/New/SteamLibrary' }]);
    expect(screen.getAllByTestId('library-folder')).toHaveLength(4);
    picked = '/Volumes/Old/SteamLibrary';
    await fireEvent.click(screen.getByTestId('folder-adopt'));
    await tick();
    expect(called('steam_adopt')).toEqual([{ path: '/Volumes/Old/SteamLibrary' }]);
    expect(screen.getByTestId('folders-note').textContent).toBe(en.game.started);
    confirmAnswer = false;
    await fireEvent.click(screen.getAllByTestId('folder-remove')[0] as HTMLElement);
    await tick();
    expect(called('library_folder_remove')).toEqual([]);
    confirmAnswer = true;
    await fireEvent.click(screen.getAllByTestId('folder-remove')[0] as HTMLElement);
    await tick();
    expect(called('library_folder_remove')).toEqual([{ id: 'lf-2' }]);
  });
});

describe('/diagnostics', () => {
  it('shows the canary matrix, a session with how it ended and its frame chart, and the Rosetta FAQ', async () => {
    const sid = '01JC0000000000000000000011';
    core.ui.sessions[sid] = {
      id: sid,
      game: SHELTER,
      title: 'Fallout Shelter',
      state: { state: 'exited', outcome: { kind: 'cleanExit', code: 0 } },
      p50Milli: 8330,
      p99Milli: 16670,
      fallback: { from: 'dxmt-0.80', to: 'dxvk-macos-1.10.3', reason: 'r' }
    };
    render(Diagnostics);
    const rows = await screen.findAllByTestId('canary-row');
    expect(rows.map((r) => [r.dataset.case, r.dataset.verdict])).toEqual([
      ['d3d11tri', 'pass'],
      ['d3d12tri', 'fail']
    ]);
    expect(rows[0]?.textContent).toContain('Metal: DXMT');
    expect(rows[0]?.textContent).toContain('sikarugir-11.0_1');
    const outcome = screen.getByTestId('diag-outcome').textContent ?? '';
    expect(outcome).toContain('Ended: quit normally');
    expect(outcome).toContain('Switched graphics from Metal: DXMT to Vulkan: DXVK.');
    await fireEvent.click(screen.getByTestId('diag-frames'));
    await tick();
    expect(called('session_frames')).toEqual([{ session: sid, maxPoints: 320 }]);
    const chart = screen.getByTestId('frame-chart');
    expect(chart.dataset.points).toBe('4');
    expect(chart.dataset.steady).toBe('true');
    expect(screen.getByTestId('frames-steady').textContent).toBe('· steady from frame 61 of 660');
    // Times are this Mac's.
    expect(rows[0]?.textContent).toContain(
      new Date('2026-11-09T09:00:00Z').toLocaleString(undefined, { year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })
    );
    expect(screen.getByTestId('frames-line').getAttribute('points')?.split(' ')).toHaveLength(4);
    // SVG attributes only: nothing in the chart carries a style attribute (CSP style-src 'self').
    expect(chart.querySelectorAll('[style]')).toHaveLength(0);
    await fireEvent.click(screen.getByTestId('diag-log'));
    await tick();
    expect(called('session_log_tail')[0]?.id).toBe(sid);
    expect(screen.getByTestId('rosetta-faq').querySelectorAll('[data-testid="faq-q"]')).toHaveLength(en.faq.rosetta.items.length);
  });
});

describe("/engines' D3DMetal wizard", () => {
  it("opens Apple's page, looks in Downloads, and lists the imports with what uses them", async () => {
    render(Engines);
    const imports = await screen.findAllByTestId('d3dmetal-import');
    expect(imports[0]?.textContent).toContain('Version 3.0');
    expect(imports[0]?.textContent).toContain('Used by 1');
    expect(screen.getAllByTestId('wizard-step')).toHaveLength(3);
    await fireEvent.click(screen.getByTestId('d3dmetal-open-apple'));
    await tick();
    expect(called('open_known_page')).toEqual([{ page: 'gptkDownload' }]);
    await fireEvent.click(screen.getByTestId('d3dmetal-look'));
    await tick();
    expect(screen.getByTestId('d3dmetal-not-found').textContent).toBe(en.engines.d3dmetalWizard.notFound);
    // Never a download: no command here fetches D3DMetal.
    expect(calls.map(([c]) => c).filter((c) => /install|download/.test(c))).toEqual([]);
  });
});

describe('/controllers', () => {
  it('lists pads, sets the connection, streams the test per Windows slot, stops, and lists again after the test', async () => {
    render(Controllers);
    const list = await screen.findAllByTestId('pad');
    expect(list.map((p) => [p.dataset.pad, p.dataset.raw])).toEqual([
      ['054c:0ce6', 'on'],
      ['045e:0b13', 'auto']
    ]);
    expect(screen.getByTestId('pad-duplicate').textContent).toBe(en.controllers.duplicate);
    expect(list[0]?.textContent).toContain('Battery 80%');
    await fireEvent.change(screen.getAllByTestId('pad-raw')[1] as HTMLElement, { target: { value: 'off' } });
    await tick();
    expect(called('controllers_set_raw_hid')).toEqual([{ pad: '045e:0b13', rawHid: false }]);
    expect(screen.getByTestId('pad-raw-note').textContent).toBe(en.controllers.rawHidNote);
    await fireEvent.click(screen.getByTestId('controllers-test'));
    await tick();
    expect(inputChannel).not.toBeNull();
    const sid = '01JC00000000000000000000T1';
    core.ui.sessions[sid] = { id: sid, game: null, title: 'inputtest', state: { state: 'running', gameMode: 'notEligible' }, p50Milli: null, p99Milli: null, fallback: null };
    expect(screen.getByTestId('slots-empty').textContent).toBe(en.controllers.noInput);
    // inputtest's vocabulary (WP-4.5 request 5): `pad` is the Windows API and slot, never a `Pad.id`;
    // DirectInput first in the stream, XInput first on screen.
    const send = (i: number, pad: string, control: string, valueMilli: number) =>
      rustSend<InputEvent>(inputChannel as Channel<InputEvent>, i, { pad, control, valueMilli });
    send(0, 'dinput-0', 'connected', 1000);
    send(1, 'dinput-0', 'button_1', 1000);
    send(2, 'dinput-0', 'pov_0', 90_000);
    send(3, 'xinput-0', 'connected', 1000);
    send(4, 'xinput-0', 'a', 1000);
    send(5, 'xinput-0', 'left_x', -500);
    await tick(5);
    const slots = screen.getAllByTestId('slot');
    expect(slots.map((s) => [s.dataset.slot, s.dataset.count])).toEqual([
      ['xinput-0', '2'],
      ['dinput-0', '2']
    ]);
    expect(slots[0]?.textContent).toContain('Xbox controller (XInput) 1');
    expect(slots[0]?.textContent).toContain('a: 1.00');
    expect(slots[0]?.textContent).toContain('left_x: -0.50');
    expect(slots[0]?.textContent).toContain(en.controllers.slotConnected);
    expect(slots[1]?.textContent).toContain('Controller (DirectInput) 1');
    expect(slots[1]?.textContent).toContain('button_1: 1.00');
    expect(slots[1]?.textContent).toContain('pov_0: 90°');
    send(6, 'dinput-0', 'pov_0', -1);
    send(7, 'xinput-0', 'connected', 0);
    await tick(5);
    expect(screen.getAllByTestId('slot')[1]?.textContent).toContain('pov_0: centred');
    expect(screen.getAllByTestId('slot-connected')[0]?.textContent).toBe(en.controllers.slotDisconnected);
    // No per-pad inputs: events never join a pad by id.
    expect(screen.queryAllByTestId('pad-inputs')).toEqual([]);
    await fireEvent.click(screen.getByTestId('controllers-stop'));
    await tick();
    expect(called('session_stop')).toEqual([{ id: sid, mode: 'graceful' }]);
    const before = called('controllers_list').length;
    core.ui.sessions[sid] = { ...core.ui.sessions[sid]!, state: { state: 'exited', outcome: { kind: 'stoppedByUser' } } };
    await tick(5);
    expect(called('controllers_list').length).toBe(before + 1);
    expect(screen.getByTestId('controllers-test')).toBeTruthy();
    // The last test's slots stay on screen after it ended.
    expect(screen.getAllByTestId('slot').length).toBe(2);
  });
});

describe('a noSpace error', () => {
  it("shows the core's numbers and opens Storage", () => {
    render(ErrorNotice, {
      error: { kind: 'noSpace', message: 'full', detail: null, space: { required: 5_490_000_000, available: 1_200_000_000 }, notImplemented: false },
      route: '/downloads'
    });
    expect(screen.getByTestId('error-space').textContent).toBe('This needs 5.5 GB, and 1.2 GB is free.');
    expect(screen.getByTestId('error-open-storage').getAttribute('href')).toBe('/storage');
  });

  it('has no Storage link on /storage itself', () => {
    render(ErrorNotice, { error: { kind: 'noSpace', message: 'full', detail: null, space: null, notImplemented: false }, route: '/storage' });
    expect(screen.queryByTestId('error-space')).toBeNull();
    expect(screen.queryByTestId('error-open-storage')).toBeNull();
  });
});

describe("DepotDownloader's QR panel", () => {
  it('shows while the core asks, counts down, and hides on request until a new code', async () => {
    render(DownloadQr);
    expect(screen.queryByTestId('download-qr')).toBeNull();
    core.ui.downloadQr = { svg: '<svg xmlns="http://www.w3.org/2000/svg"/>', expiresInS: 30, job: 7 };
    await tick();
    const panel = screen.getByTestId('download-qr');
    expect(panel.textContent).toContain(en.steam.downloadQr.title);
    expect(screen.getByTestId('download-qr-countdown').textContent).toContain('30');
    await fireEvent.click(screen.getByTestId('download-qr-hide'));
    expect(screen.queryByTestId('download-qr')).toBeNull();
    core.ui.downloadQr = { svg: '<svg xmlns="http://www.w3.org/2000/svg" id="2"/>', expiresInS: 30, job: 7 };
    await tick();
    expect(screen.getByTestId('download-qr')).toBeTruthy();
    core.ui.downloadQr = null;
    await tick();
    expect(screen.queryByTestId('download-qr')).toBeNull();
  });
});

describe('a copy on another drive (decision 28)', () => {
  const SPOOKY = 'steam:356670';
  const lf2 = { folder: 'lf-2', drive: 't', path: 'library-folder:lf-2' };

  it("the drive isn't connected: Not installed with a working Install, and one line naming the drive", async () => {
    details[SPOOKY] = detailOf(summary(SPOOKY, "Spooky's Jump Scare Mansion", { state: 'notInstalled', rating: 'untested' }), {
      prefix: null,
      chain: [],
      otherCopies: [{ ...lf2, connected: false }]
    });
    serve({ steam_install: () => ({ job: 77 }) });
    render(GameView, { id: SPOOKY });
    const line = await screen.findByTestId('copy-away');
    expect(line.textContent).toBe("A copy is on drive T:, which isn't connected. Connect it to play that copy, or install the game again.");
    expect(line.dataset.folder).toBe('lf-2');
    expect(screen.queryByTestId('copy-extra')).toBeNull();
    const button = screen.getByTestId('play-button') as HTMLButtonElement;
    expect(button.textContent?.trim()).toBe(en.play.get);
    expect(button.disabled).toBe(false);
    await fireEvent.click(button);
    await tick();
    // Into the default folder: no library named (the core never writes to the drive that is away).
    expect(called('steam_install')).toEqual([{ appid: 356670, options: {} }]);
  });

  it('an install interrupted on that drive still offers Resume (the core then installs into the default folder)', async () => {
    details[SPOOKY] = detailOf(summary(SPOOKY, "Spooky's Jump Scare Mansion", { state: 'notInstalled', rating: 'untested' }), {
      prefix: null,
      chain: [],
      otherCopies: [{ ...lf2, connected: false }]
    });
    applyEvent(core.ui, { type: 'job', kind: 'started', job: 40, jobKind: 'steamInstall', label: 'Install', title: 'Install', game: SPOOKY });
    applyEvent(core.ui, { type: 'job', kind: 'interrupted', job: 40, error: null });
    serve({ job_resume: () => null });
    render(GameView, { id: SPOOKY });
    await screen.findByTestId('copy-away');
    const button = screen.getByTestId('play-button') as HTMLButtonElement;
    expect(button.textContent?.trim()).toBe(en.play.resume);
    expect(button.disabled).toBe(false);
    await fireEvent.click(button);
    await tick();
    expect(called('job_resume')).toEqual([{ id: 40 }]);
  });

  it('back with a second copy: the extra copy with its size, and Delete asks first', async () => {
    const shelter = details[SHELTER]!;
    details[SHELTER] = { ...shelter, otherCopies: [{ ...lf2, connected: true, bytes: 320_000_000 }] };
    serve({ steam_uninstall_copy: () => ({ job: 78 }) });
    render(GameView, { id: SHELTER });
    const row = await screen.findByTestId('copy-extra');
    expect(row.dataset.folder).toBe('lf-2');
    expect(row.textContent).toContain('An extra copy is on drive T: (320 MB).');
    expect(screen.queryByTestId('copy-away')).toBeNull();
    expect(screen.getByTestId('play-button').textContent?.trim()).toBe(en.play.play);

    confirmAnswer = false;
    await fireEvent.click(screen.getByTestId('copy-delete'));
    await tick();
    expect(called('confirm_destructive')).toHaveLength(1);
    expect(called('steam_uninstall_copy')).toEqual([]);

    confirmAnswer = true;
    await fireEvent.click(screen.getByTestId('copy-delete'));
    await tick();
    const asked = called('confirm_destructive')[1]!.prompt as { title: string; message: string; confirm: string };
    expect(asked.title).toBe('Delete the extra copy of Fallout Shelter?');
    expect(asked.message).toContain('drive T: (320 MB)');
    expect(asked.message).toContain('lf-2');
    expect(asked.confirm).toBe(en.game.copyDeleteConfirm);
    expect(called('steam_uninstall_copy')).toEqual([{ appid: 588430, folder: 'lf-2', deleteFiles: true }]);
    expect(screen.getByTestId('game-note').textContent).toBe(en.game.started);
  });

  it('a page with no other copy shows neither line', async () => {
    render(GameView, { id: SHELTER });
    await screen.findByTestId('play-button');
    await tick();
    expect(screen.queryByTestId('copy-away')).toBeNull();
    expect(screen.queryByTestId('copy-extra')).toBeNull();
  });
});
