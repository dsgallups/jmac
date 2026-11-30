// The `ui-m4` suite run in jsdom against a scripted stand-in for FakeCore's `m4` and `m4-readonly`
// worlds (mocked IPC, events over the subscribe channel as Rust sends them, and a `nav` that renders
// each route's component). The real gate runs it in the app's WKWebView on FakeCore (MILESTONES
// WP-4.8 accept); this proves the suite's selectors, waits and flows against the pages as built,
// and that each scenario reports every check passing.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { Channel } from '@tauri-apps/api/core';
import type { Component } from 'svelte';
import type { CoreEvent, GameDetail, InputEvent, Notice, Pad, UserOverridesDto, UserOverridesView } from '#lib/bindings.ts';
import { emptyOverrides } from '#lib/overrides.ts';
import { appInfo, game, rustSend, snapshot, steamStatus } from '#lib/testing.ts';
import { toasts } from '#lib/toasts.svelte.ts';
import GameView from '#lib/components/GameView.svelte';
import LibraryView from '#lib/components/LibraryView.svelte';
import NoticeBar from '#lib/components/NoticeBar.svelte';
import Toasts from '#lib/components/Toasts.svelte';
import { core } from '#lib/core.svelte.ts';

vi.mock('$app/navigation', () => ({ goto: vi.fn(async () => undefined) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/library'), status: 200, error: null, params: {} } }));

const Storage = (await import('../../routes/storage/+page.svelte')).default;
const Settings = (await import('../../routes/settings/+page.svelte')).default;
const Diagnostics = (await import('../../routes/diagnostics/+page.svelte')).default;
const Engines = (await import('../../routes/engines/+page.svelte')).default;
const Controllers = (await import('../../routes/controllers/+page.svelte')).default;
const Downloads = (await import('../../routes/downloads/+page.svelte')).default;
const { m4Suite } = await import('./m4.ts');

const SHELTER = 'steam:588430';
const SID = '01JC00000000000000000000S1';
const TEST_SID = '01JC00000000000000000000T1';

let channel: Channel<CoreEvent> | null = null;
let index = 0;
let notices: Notice[] = [];
let details: Record<string, GameDetail> = {};
let overrides: Record<string, UserOverridesView> = {};
let pads: Pad[] = [];
let learned = false;

const emit = (ev: CoreEvent) => {
  if (channel) rustSend<CoreEvent>(channel, index++, ev);
};
const later = (fn: () => void, ms = 5) => setTimeout(fn, ms);

function detailOf(id: string, title: string, over: Partial<GameDetail> = {}): GameDetail {
  const s = game(id, title, over.summary ?? {});
  return {
    builds: [{ platform: 'windows', arches: ['x86_64'], drm: { kind: 'steamworks' } }],
    scan: null,
    prefix: 'steam-5f3c2a10-67e29fb3',
    chain: ['dxmt-0.80', 'dxvk-macos-1.10.3', 'wined3d-vk'],
    gameMode: null,
    cloud: 'via-api',
    steamLaunch: 'direct',
    flags: [],
    lastSession: null,
    installDir: null,
    ...over,
    summary: s
  };
}

function world() {
  learned = false;
  details = {
    [SHELTER]: detailOf(SHELTER, 'Fallout Shelter', {
      launchVariants: [
        { index: 0, description: 'Play Fallout Shelter', exe: 'FalloutShelter.exe', args: '' },
        { index: 1, description: 'Play in windowed mode', exe: 'FalloutShelter.exe', args: '-screen-fullscreen 0' }
      ]
    }),
    'steam:3000003': detailOf('steam:3000003', 'Fake Exhausted Game', {
      summary: game('steam:3000003', 'Fake Exhausted Game', { state: 'needsAttention' }),
      chain: [],
      attention: {
        attempts: [
          { renderer: 'dxmt-0.80', outcome: { kind: 'crash', code: 1, signature: null }, at: '2026-11-09T10:00:00Z' },
          { renderer: 'dxvk-macos-1.10.3', outcome: { kind: 'crash', code: 1, signature: null }, at: '2026-11-09T10:00:41Z' },
          { renderer: 'wined3d-vk', outcome: { kind: 'noWindow' }, at: '2026-11-09T10:01:52Z' }
        ],
        rejections: ['d3dmetal: not imported'],
        lastLog: 'fake:session-log/3000003'
      }
    }),
    'steam:3000004': detailOf('steam:3000004', 'Fake Anti-Cheat Game', {
      summary: game('steam:3000004', 'Fake Anti-Cheat Game', { stale: true, anticheatSupport: 'notSupported', launcher: 'ubisoft-connect' }),
      staleness: { badge: 'stale', label: 'Rated on an older macOS', testedOn: 'macOS 15.4' },
      flagViews: [{ flag: 'anticheat-eac', severity: 'blocks', label: 'Easy Anti-Cheat', explanation: 'Its anti-cheat refuses to run.', source: 'anticheat-202610' }]
    }),
    'steam:3000001': detailOf('steam:3000001', 'Fake Linux-only Game', {
      summary: game('steam:3000001', 'Fake Linux-only Game', { state: 'notInstalled', linuxOnly: true, handler: { kind: 'steamac', available: true } })
    }),
    'steam:3000005': detailOf('steam:3000005', 'Fake Mac-native Game', {
      summary: game('steam:3000005', 'Fake Mac-native Game', { state: 'notInstalled', macNative: true, handler: { kind: 'nativeSteam', available: true } })
    })
  };
  overrides = { [SHELTER]: { ...emptyOverrides(), maxFps: 60, hud: true, launchVariant: 1 } };
  pads = [
    { id: '054c:0ce6', name: 'DualSense Wireless Controller', seenByMacos: true, seenByWine: true, batteryPercent: 80, duplicate: false, rawHid: true },
    { id: '045e:0b13', name: 'Xbox Wireless Controller', seenByMacos: true, seenByWine: true, batteryPercent: null, duplicate: true, rawHid: null }
  ];
}

/** Fallout Shelter's scripted Play in `m4`: one fallback, then the Game Mode edges, then the end. */
function playShelter() {
  const state = (s: Extract<CoreEvent, { type: 'session'; kind: 'state' }>['state']): CoreEvent => ({
    type: 'session',
    kind: 'state',
    session: SID,
    game: SHELTER,
    state: s
  });
  const mode = (gameMode: 'on' | 'paused'): CoreEvent => ({ type: 'session', kind: 'gameMode', session: SID, gameMode });
  later(() => {
    emit(state({ state: 'starting' }));
    emit({ type: 'session', kind: 'fallbackAdvanced', session: SID, from: 'dxmt-0.80', to: 'dxvk-macos-1.10.3', reason: 'DXMT failed to start; switched to DXVK', attempt: 1 });
    later(() => {
      emit(state({ state: 'waitingWindow' }));
      emit(state({ state: 'running', gameMode: 'on' }));
      emit(mode('on'));
      emit(mode('paused'));
      emit(state({ state: 'running', gameMode: 'paused' }));
      emit(mode('on'));
      emit(state({ state: 'running', gameMode: 'on' }));
      later(() => {
        const d = details[SHELTER]!;
        details[SHELTER] = { ...d, chain: ['dxvk-macos-1.10.3', 'dxmt-0.80', 'wined3d-vk'], learned: { renderer: 'dxvk-macos-1.10.3', wins: 1 } };
        learned = true;
        emit(state({ state: 'exited', outcome: { kind: 'cleanExit', code: 0 } }));
        emit({ type: 'session', kind: 'exited', session: SID, outcome: { kind: 'cleanExit', code: 0 } });
      }, 40);
    }, 40);
  });
}

function serve(readOnly: boolean) {
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case 'app_info':
        return appInfo();
      case 'subscribe':
        channel = a.onEvent as Channel<CoreEvent>;
        index = 0;
        return snapshot({ steam: steamStatus(), notices });
      case 'games_list': {
        const games = Object.values(details).map((d) => d.summary);
        return { games, total: games.length, offset: 0 };
      }
      case 'game_get':
        return details[a.id as string];
      case 'protondb_hint':
        return a.appid === 3000004 ? { appid: 3000004, tier: 'untested', reports: 2, snapshot: 'live', source: 'live', fetchedAt: '2026-11-09T08:00:00Z', pending: true } : null;
      case 'anticheat_hint':
        return a.appid === 3000004 ? { appid: 3000004, support: 'notSupported', label: 'Kernel anti-cheat: not supported', anticheats: ['easy-anti-cheat'], flags: [], snapshot: '202610' } : null;
      case 'snapshots_list':
        return [];
      case 'game_warm':
      case 'game_reset_learned':
      case 'session_log_tail':
      case 'open_known_page':
      case 'session_stop':
        return null;
      case 'game_open_external':
        return { handler: a.id === 'steam:3000001' ? 'steamac' : 'nativeSteam', action: 'run', launched: true };
      case 'game_play':
        playShelter();
        return { session: SID };
      case 'game_overrides_get':
        return overrides[a.id as string] ?? emptyOverrides();
      case 'game_overrides_set':
        overrides[a.id as string] = { ...emptyOverrides(), ...(a.overrides as UserOverridesDto) } as UserOverridesView;
        return { game: a.id, prefix: null, runtime: null, chain: [], values: [], rejections: [] };
      case 'game_explain':
        return { game: a.id, prefix: null, runtime: null, chain: [], values: [], rejections: [] };
      case 'storage_report':
        return {
          free: 80e9,
          reserve: 5e9,
          games: [],
          artifacts: 1e9,
          archives: 0,
          caches: 0,
          logs: 0,
          volumes: [
            { mount: 'fake:volume/Macintosh HD', free: 80e9, total: 994e9, dataRoot: true, folders: ['default'] },
            { mount: 'fake:volume/Games', free: 412e9, total: 1863e9, dataRoot: false, folders: ['lf-2'] }
          ]
        };
      case 'library_folders_list':
        return [
          { id: 'default', display: '~/x', path: 'fake:1', drive: 's', connected: true, apps: 2, free: 80e9 },
          { id: 'lf-2', display: '/Volumes/Games/SteamLibrary', path: 'fake:2', drive: 't', connected: true, apps: 3, free: 412e9 },
          { id: 'lf-3', display: '/Volumes/Backup/SteamLibrary', path: 'fake:3', drive: 'u', connected: false, apps: 1 }
        ];
      case 'settings_get':
        return {
          steamClientIdleTimeoutMin: 10,
          speculativeWarm: false,
          maxGuiSessions: 1,
          stopGamesOnQuit: true,
          pauseDownloadsWhilePlaying: true,
          verboseLogs: false,
          checkForUpdates: false,
          experimentalRenderers: false
        };
      case 'doctor':
        return { checks: [], installed: 3, leaks: [], stagingLeftovers: 0, reindexed: null, killed: null };
      case 'canary_reports':
        return [{ case: 'd3d11tri', renderer: 'dxmt-0.80', runtime: 'runtime/sikarugir-11.0_1', verdict: 'pass', at: '2026-11-09T09:00:00Z' }];
      case 'session_frames':
        return {
          session: a.session,
          frames: 660,
          steadyFrom: 60,
          points: [
            { tMs: 1840, frameMilli: 33340 },
            { tMs: 3000, frameMilli: 8330 }
          ]
        };
      case 'artifacts_list':
        return [];
      case 'd3dmetal_detect':
        return null;
      case 'controllers_list':
        return pads;
      case 'controllers_test': {
        const ch = a.onEvent as Channel<InputEvent>;
        rustSend<InputEvent>(ch, 0, { pad: 'xinput-0', control: 'a', valueMilli: 1000 });
        rustSend<InputEvent>(ch, 1, { pad: 'dinput-0', control: 'button_1', valueMilli: 1000 });
        later(() => {
          emit({ type: 'session', kind: 'state', session: TEST_SID, game: null, state: { state: 'starting' } });
          later(() => emit({ type: 'session', kind: 'state', session: TEST_SID, game: null, state: { state: 'exited', outcome: { kind: 'cleanExit', code: 0 } } }), 30);
        });
        return { session: TEST_SID };
      }
      case 'steam_library_refresh':
        later(() => {
          emit({ type: 'job', kind: 'started', job: 40, jobKind: 'steamRefreshLibrary', label: 'Refresh the Steam library', title: 'Refresh the Steam library' });
          emit({ type: 'job', kind: 'interrupted', job: 40, error: { kind: 'noSpace', message: 'read-only', detail: null, space: null } });
        });
        return { job: 40 };
      default:
        throw new Error(`unexpected ${cmd} (readOnly=${readOnly})`);
    }
  });
}

/** Renders the route's component, as the app's router would. */
let page: { unmount: () => void } | null = null;
const nav = {
  goto: async (url: string) => {
    page?.unmount();
    let c: Component<Record<string, unknown>>;
    let props: Record<string, unknown> = {};
    if (url.startsWith('/game/')) {
      c = GameView as unknown as Component<Record<string, unknown>>;
      props = { id: decodeURIComponent(url.slice('/game/'.length)) };
    } else {
      const routes: Record<string, unknown> = {
        '/library': LibraryView,
        '/storage': Storage,
        '/settings': Settings,
        '/diagnostics': Diagnostics,
        '/engines': Engines,
        '/controllers': Controllers,
        '/downloads': Downloads
      };
      c = routes[url] as Component<Record<string, unknown>>;
      if (!c) throw new Error(`no route ${url}`);
    }
    page = render(c, props);
  }
};

beforeEach(() => {
  world();
  notices = [];
  channel = null;
  page = null;
  toasts.clear();
  // jsdom lays nothing out; the chart check reads the line's box.
  (SVGElement.prototype as unknown as { getBBox: () => DOMRect }).getBBox = () => ({ x: 0, y: 0, width: 640, height: 160 }) as DOMRect;
});

afterEach(() => {
  cleanup();
  clearMocks();
});

describe('ui-m4 against a scripted FakeCore', () => {
  it('passes every check in the m4 world', async () => {
    serve(false);
    await core.reconnect();
    // The layout's part: the toasts core events raise (`+layout.svelte`).
    const off = core.onEvent((ev) => void toasts.take(ev, core.ui));
    render(Toasts);
    const report = await m4Suite({ suite: 'ui-m4', fakeCore: true }, nav);
    const failed = report.checks.filter((c) => !c.ok).map((c) => `${c.name}: ${c.detail}`);
    expect(failed).toEqual([]);
    expect(report.notes).toContain('scenario: m4');
    expect(report.checks.map((c) => c.name)).toEqual([
      'core-connected',
      'library-badges',
      'blocked-game',
      'needs-attention',
      'hand-off',
      'fallback-toast-gamemode-learned',
      'settings-tabs',
      'storage-and-folders',
      'diagnostics',
      'engines-wizard',
      'controllers'
    ]);
    expect(report.ok).toBe(true);
    expect(learned).toBe(true);
    expect(overrides[SHELTER]).toMatchObject({ cursorClipping: true, hud: true, maxFps: 60, launchVariant: 1, chain: null });
    off();
  }, 60_000);

  it('passes every check in the m4-readonly world', async () => {
    notices = [{ level: 'error', code: 'coreReadOnly', message: 'jmac is read-only because the disk is full.' }];
    serve(true);
    // Each scenario is its own app start: a fresh connection and snapshot.
    await core.reconnect();
    const bar = render(NoticeBar, { notices, ondismiss: () => undefined });
    const report = await m4Suite({ suite: 'ui-m4', fakeCore: true }, nav);
    const failed = report.checks.filter((c) => !c.ok).map((c) => `${c.name}: ${c.detail}`);
    expect(failed).toEqual([]);
    expect(report.notes).toContain('scenario: m4-readonly');
    expect(report.checks.map((c) => c.name)).toEqual(['core-connected', 'readonly-notice', 'readonly-refuses-writes']);
    bar.unmount();
    expect(core.ui.jobs[40]?.status).toBe('interrupted');
  }, 60_000);
});
