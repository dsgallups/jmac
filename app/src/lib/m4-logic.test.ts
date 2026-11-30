// WP-4.8's pure parts: the per-game settings (the whole layer sent back, the chain reorder, the
// launch arguments and the Steam launch option), the game facts (launcher names, blocking and draft
// flags, ProtonDB's summary, the hand-off, tile badges), the fallback toast, the frame chart's
// geometry, and the finished wording of a Done job.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CoreEvent, FlagView, FrameSeries, GameDetail, UserOverridesView } from './bindings.ts';
import { finishedLabel, jobTitle, jobWhere } from './downloads.ts';
import { frameChart } from './frames.ts';
import {
  attentionText,
  blockingFlag,
  gameLauncher,
  handOffDone,
  handOffHint,
  handOffLabel,
  isDraftFlag,
  launcherName,
  learnedLine,
  listedFlags,
  protondbLines,
  tileBadges
} from './gamefacts.ts';
import {
  BOOL_SETTINGS,
  TABS,
  emptyOverrides,
  explained,
  formatArgs,
  fromTri,
  moveStep,
  parseArgs,
  sameChain,
  toDto,
  tri,
  withValue
} from './overrides.ts';
import { applyEvent, emptyState, fromSnapshot } from './reduce.ts';
import en from './strings/en.json';
import { game } from './testing.ts';
import { MAX_TOASTS, TOAST_MS, Toasts, toastFor } from './toasts.svelte.ts';

const flag = (over: Partial<FlagView>): FlagView => ({
  flag: 'anticheat-eac',
  severity: 'warns',
  label: 'Easy Anti-Cheat',
  explanation: 'Its anti-cheat refuses to run.',
  source: 'anticheat-202610',
  ...over
});

function detail(over: Partial<GameDetail> = {}): GameDetail {
  return {
    summary: game('steam:588430', 'Fallout Shelter'),
    builds: [],
    scan: null,
    prefix: null,
    chain: ['dxmt-0.80', 'dxvk-macos-1.10.3'],
    gameMode: null,
    cloud: null,
    steamLaunch: null,
    flags: [],
    lastSession: null,
    installDir: null,
    ...over
  };
}

describe('per-game settings (D1: the whole layer goes back)', () => {
  it('sends every field, with only the changed one different', () => {
    const stored: UserOverridesView = { ...emptyOverrides(), maxFps: 60, hud: true, launchVariant: 1, env: [{ key: 'A', value: '1' }] };
    const dto = toDto(withValue(stored, 'cursorClipping', true));
    expect(Object.keys(dto).sort()).toEqual(Object.keys(emptyOverrides()).sort());
    expect(dto).toMatchObject({ maxFps: 60, hud: true, launchVariant: 1, cursorClipping: true, env: [{ key: 'A', value: '1' }] });
    expect(dto.chain).toBeNull();
    // Not shared with the stored view: an edit of the DTO never changes what the page holds.
    dto.env?.push({ key: 'B', value: '2' });
    expect(stored.env).toHaveLength(1);
  });

  it('maps the three choices of a boolean setting', () => {
    expect([tri(true), tri(false), tri(null), tri(undefined)]).toEqual(['on', 'off', 'default', 'default']);
    expect([fromTri('on'), fromTri('off'), fromTri('default')]).toEqual([true, false, null]);
  });

  it('puts each setting on one tab, with E9 explain keys', () => {
    for (const s of BOOL_SETTINGS) expect(TABS).toContain(s.tab);
    expect(BOOL_SETTINGS.find((s) => s.field === 'retina')?.key).toBe('runtime.retina');
    expect(BOOL_SETTINGS.find((s) => s.field === 'cursorClipping')?.key).toBe('input.cursor_clipping');
    expect(BOOL_SETTINGS.filter((s) => s.d3dmetal).map((s) => s.field)).toEqual(['dxr', 'd3dmetalMtl4']);
    const view = { game: 'g', prefix: null, runtime: null, chain: [], rejections: [], values: [{ key: 'graphics.hud', value: 'true', layer: { kind: 'user' as const }, origin: { file: 'f', key: 'k' } }] };
    expect(explained(view, 'graphics.hud')?.value).toBe('true');
    expect(explained(view, 'graphics.max_fps')).toBeNull();
    expect(explained(null, 'graphics.hud')).toBeNull();
  });

  it('reorders the chain (drag and drop, Move Up/Down) without changing the input', () => {
    const chain = ['a', 'b', 'c'];
    expect(moveStep(chain, 2, 0)).toEqual(['c', 'a', 'b']);
    expect(moveStep(chain, 0, 1)).toEqual(['b', 'a', 'c']);
    expect(moveStep(chain, 1, 1)).toEqual(chain);
    expect(moveStep(chain, -1, 0)).toEqual(chain);
    expect(moveStep(chain, 0, 3)).toEqual(chain);
    expect(chain).toEqual(['a', 'b', 'c']);
    expect(sameChain(['a', 'b'], ['a', 'b'])).toBe(true);
    expect(sameChain(['a', 'b'], ['b', 'a'])).toBe(false);
    expect(sameChain(null, null)).toBe(true);
    expect(sameChain(['a'], null)).toBe(false);
  });

  it('splits launch arguments like a shell and writes them back the same way', () => {
    expect(parseArgs('  -windowed   -name "My Save" \'x y\' ')).toEqual(['-windowed', '-name', 'My Save', 'x y']);
    expect(parseArgs('-a ""')).toEqual(['-a', '']);
    expect(parseArgs('')).toEqual([]);
    expect(parseArgs('-open "unclosed quote')).toEqual(['-open', 'unclosed quote']);
    for (const text of ['-windowed -name "My Save"', '-screen-fullscreen 0', '-a ""', `-q 'say "hi"'`]) {
      expect(parseArgs(formatArgs(parseArgs(text)))).toEqual(parseArgs(text));
    }
  });

  it('formatArgs is the inverse of parseArgs, quotes included (review: a quote in a bare word was dropped)', () => {
    const cases: string[][] = [
      ["it's"],
      ['a"b'],
      ['-cfg="x.cfg"'],
      [`a"b'c`],
      [`"`, `'`, `""`, `''`],
      ['say "hi" it\'s me'],
      ['', '-x', 'two words'],
      ['-windowed', '-w', '{display.width}']
    ];
    for (const args of cases) expect(parseArgs(formatArgs(args))).toEqual(args);
    expect(formatArgs(["it's"])).toBe(`"it's"`);
    expect(formatArgs(['a"b'])).toBe(`'a"b'`);
    expect(formatArgs(['-windowed', '-w', '1280'])).toBe('-windowed -w 1280');
  });
});

describe('game facts (D2–D4, D7)', () => {
  it('names launchers from the catalog ids', () => {
    expect(launcherName('ubisoft-connect')).toBe('Ubisoft Connect');
    expect(launcherName('battle-net')).toBe('Battle.net');
    expect(launcherName('some-new_launcher')).toBe('Some New Launcher');
    expect(gameLauncher(game('g', 'G', { launcher: 'ea-app' }))).toBe('ea-app');
    expect(gameLauncher(game('g', 'G'), detail({ flags: ['needs-launcher:rockstar'] }))).toBe('rockstar');
    expect(gameLauncher(game('g', 'G'), detail())).toBeNull();
  });

  it('lets a blocking flag replace Play, and lists the others', () => {
    const views = [flag({ severity: 'blocks' }), flag({ flag: 'needs-32bit', severity: 'info', source: 'recipe' })];
    expect(blockingFlag(views)?.severity).toBe('blocks');
    expect(blockingFlag([flag({})])).toBeNull();
    expect(blockingFlag(undefined)).toBeNull();
    expect(listedFlags(views).map((v) => v.flag)).toEqual(['needs-32bit']);
  });

  it('tells imported draft fixes (U4) apart', () => {
    expect(isDraftFlag(flag({ flag: 'draft-recipe', severity: 'info', source: 'recipe' }))).toBe(true);
    expect(isDraftFlag(flag({ flag: 'x', source: 'protonfixes' }))).toBe(true);
    expect(isDraftFlag(flag({}))).toBe(false);
  });

  it("summarises ProtonDB's hint without promising anything", () => {
    const sidecar = protondbLines({
      appid: 1,
      tier: 'gold',
      reports: 412,
      snapshot: '202610',
      source: 'sidecar',
      confidence: 'strong',
      bestTier: 'platinum',
      trendingTier: 'gold',
      oobRateMilli: 640
    });
    expect(sidecar.headline).toContain('Plays well');
    expect(sidecar.headline).toContain('412');
    expect(sidecar.details).toEqual(['Best report: Plays perfectly', '64% ran without changes', 'Confidence: strong']);
    expect(sidecar.source).toContain('202610');
    const live = protondbLines({ appid: 2, tier: 'untested', reports: 2, snapshot: 'live', source: 'live', fetchedAt: '2026-11-09T08:00:00Z', pending: true });
    expect(live.headline).toBe('Too few Linux players have rated it yet (2 reports).');
    expect(live.source).toContain('2026-11-09');
    // M3 hints (no M4 fields) still read.
    expect(protondbLines({ appid: 3, tier: 'silver', reports: 5, snapshot: '202610' }).details).toEqual([]);
  });

  it('says what the learned winner is', () => {
    expect(learnedLine(detail({ learned: { renderer: 'dxvk-macos-1.10.3', wins: 1 } }))).toBe('Learned on this Mac: Vulkan: DXVK works best here.');
    expect(learnedLine(detail())).toBeNull();
  });

  it('labels the hand-off by handler and availability', () => {
    expect(handOffLabel({ kind: 'steamac', available: true })).toBe('Open in steamac');
    expect(handOffLabel({ kind: 'steamac', available: false })).toBe('Get steamac');
    expect(handOffLabel({ kind: 'nativeSteam', available: true })).toBe('Play in Steam');
    expect(handOffLabel({ kind: 'nativeSteam', available: false })).toBe('Get Steam for Mac');
    expect(handOffHint({ kind: 'steamac', available: false })).toContain('Install steamac');
    expect(handOffDone({ handler: 'steamac', action: 'run', launched: true })).toBe('Opened steamac.');
    expect(handOffDone({ handler: 'nativeSteam', action: 'installHandler', launched: true })).toBe('Opened the download page of Steam for Mac.');
  });

  it('puts the anti-cheat, launcher, stale and hand-off badges on a tile', () => {
    const g = game('steam:1', 'G', { anticheatSupport: 'notSupported', launcher: 'ubisoft-connect', stale: true, handler: { kind: 'steamac', available: true } });
    expect(tileBadges(g).map((b) => [b.id, b.text, b.warn])).toEqual([
      ['anticheat', 'Anti-cheat blocks it', true],
      ['launcher', 'Needs Ubisoft Connect', true],
      ['stale', 'Rating may be out of date', false],
      ['handler', 'Opens in steamac', false]
    ]);
    expect(tileBadges(game('steam:2', 'H'))).toEqual([]);
    expect(tileBadges(game('steam:3', 'I', { handler: { kind: 'nativeSteam', available: false } }))).toEqual([]);
  });

  it('copies what was tried for a game that needs attention', () => {
    const text = attentionText(
      'Fake Exhausted Game',
      {
        attempts: [
          { renderer: 'dxmt-0.80', outcome: { kind: 'crash', code: 1, signature: null }, at: '2026-11-09T10:00:00Z' },
          { renderer: 'wined3d-vk', outcome: { kind: 'noWindow' }, at: '2026-11-09T10:01:52Z' }
        ],
        rejections: ['d3dmetal: not imported'],
        lastLog: null
      },
      (k) => (en.game.outcome as Record<string, string>)[k] ?? k
    );
    expect(text.split('\n')).toEqual([
      'Fake Exhausted Game: This game needs attention',
      '- Metal: DXMT (dxmt-0.80): quit unexpectedly at 2026-11-09T10:00:00Z',
      "- Vulkan: Compatibility (wined3d-vk): didn't open a window at 2026-11-09T10:01:52Z",
      '- Not tried: d3dmetal: not imported'
    ]);
  });
});

describe('the fallback toast (§10.5, A2)', () => {
  const fallback = (attempt?: number | null): CoreEvent => ({
    type: 'session',
    kind: 'fallbackAdvanced',
    session: 's1',
    from: 'dxmt-0.80',
    to: 'dxvk-macos-1.10.3',
    reason: 'DXMT failed to start; switched to DXVK',
    attempt
  });

  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('says what failed, what runs now and that a good run is learned', () => {
    const ui = emptyState();
    ui.sessions.s1 = { id: 's1', game: 'steam:588430', title: 'Fallout Shelter', state: { state: 'starting' }, p50Milli: null, p99Milli: null, fallback: null };
    const t = toastFor(fallback(1), ui);
    expect(t).toMatchObject({
      kind: 'fallback',
      game: 'steam:588430',
      title: 'Switched to Vulkan: DXVK',
      detail: 'DXMT failed to start; switched to DXVK',
      attempt: 'Try 2'
    });
    expect(t?.body).toContain("Metal: DXMT didn't work for Fallout Shelter");
    expect(t?.body).toContain('next time');
    // A session the store has not seen yet, and no attempt number.
    expect(toastFor(fallback(), emptyState())).toMatchObject({ game: null, attempt: null });
    expect(toastFor(fallback(null), emptyState())?.body).toContain('this game');
    expect(toastFor({ type: 'session', kind: 'gameMode', session: 's1', gameMode: 'on' }, ui)).toBeNull();
    expect(toastFor({ type: 'library', kind: 'artReady', id: 'g' }, ui)).toBeNull();
  });

  it('keeps at most three, and dismisses each after a while or on request', () => {
    const store = new Toasts();
    const ids = [1, 2, 3, 4].map(() => store.take(fallback(1), emptyState()));
    expect(ids.every((id) => id !== null)).toBe(true);
    expect(store.items.map((t) => t.id)).toEqual(ids.slice(-MAX_TOASTS));
    store.dismiss(store.items[0]!.id);
    expect(store.items).toHaveLength(2);
    vi.advanceTimersByTime(TOAST_MS + 1);
    expect(store.items).toHaveLength(0);
    expect(store.take({ type: 'session', kind: 'gameMode', session: 's1', gameMode: 'on' }, emptyState())).toBeNull();
  });

  // A session started after the snapshot came by event and has no title (row 48: "for this game").
  const flush = async () => {
    for (let i = 0; i < 10; i++) await Promise.resolve();
  };
  const live = () => {
    const ui = emptyState();
    applyEvent(ui, { type: 'session', kind: 'state', session: 's1', game: 'local:d3d11tri', state: { state: 'starting' } });
    return ui;
  };

  it("names a live session's game from the core before it shows", async () => {
    const ui = live();
    expect(ui.sessions.s1?.title).toBe('');
    const titleOf = vi.fn(async (_game: string) => 'd3d11tri');
    const store = new Toasts(titleOf);
    const id = store.take(fallback(1), ui);
    expect(id).not.toBeNull();
    expect(store.items).toHaveLength(0);
    await flush();
    expect(titleOf).toHaveBeenCalledWith('local:d3d11tri');
    expect(store.items[0]?.id).toBe(id);
    expect(store.items[0]?.body).toContain("Metal: DXMT didn't work for d3d11tri");
    // The name is kept: the next toast for this game shows at once.
    store.take(fallback(2), ui);
    expect(store.items).toHaveLength(2);
    expect(store.items[1]?.body).toContain('for d3d11tri');
    expect(titleOf).toHaveBeenCalledTimes(1);
  });

  it('falls back to "this game" when the core has no title, and drops a lookup cleared meanwhile', async () => {
    const asked = vi.fn(async (_game: string) => null);
    const none = new Toasts(asked);
    none.take(fallback(1), live());
    expect(none.items).toHaveLength(0);
    await flush();
    expect(asked).toHaveBeenCalledWith('local:d3d11tri');
    expect(none.items[0]?.body).toContain(en.toast.fallback.game);
    const failing = new Toasts(async () => {
      throw new Error('x');
    });
    failing.take(fallback(1), live());
    expect(failing.items).toHaveLength(0);
    await flush();
    expect(failing.items[0]?.body).toContain(en.toast.fallback.game);
    const cleared = new Toasts(async () => 'd3d11tri');
    cleared.take(fallback(1), live());
    expect(cleared.items).toHaveLength(0);
    cleared.clear();
    await flush();
    expect(cleared.items).toHaveLength(0);
    // Dismissing an id that is not shown yet keeps it from showing.
    const dismissed = new Toasts(async () => 'd3d11tri');
    const id = dismissed.take(fallback(1), live());
    expect(dismissed.items).toHaveLength(0);
    dismissed.dismiss(id!);
    await flush();
    expect(dismissed.items).toHaveLength(0);
  });

  it('shows deferred toasts in the order their events came, whatever order the lookups answer in', async () => {
    const answers: Array<(name: string) => void> = [];
    const store = new Toasts(() => new Promise<string | null>((r) => answers.push(r)));
    const ui = live();
    applyEvent(ui, { type: 'session', kind: 'state', session: 's2', game: 'local:other', state: { state: 'starting' } });
    const titled = emptyState();
    titled.sessions.s1 = { id: 's1', game: 'steam:588430', title: 'Fallout Shelter', state: { state: 'starting' }, p50Milli: null, p99Milli: null, fallback: null };
    store.take(fallback(1), ui);
    store.take({ ...fallback(2), session: 's2' } as CoreEvent, ui);
    store.take(fallback(3), titled);
    await flush();
    expect(store.items).toHaveLength(0);
    // Only the first lookup runs until it answers; then the second; the titled one waits its turn.
    expect(answers).toHaveLength(1);
    answers[0]!('d3d11tri');
    await flush();
    expect(answers).toHaveLength(2);
    answers[1]!('Other');
    await flush();
    expect(store.items.map((t) => t.attempt)).toEqual(['Try 2', 'Try 3', 'Try 4']);
    expect(store.items.map((t) => t.body.includes('d3d11tri'))).toEqual([true, false, false]);
    expect(store.items[1]?.body).toContain('for Other');
    expect(store.items[2]?.body).toContain('for Fallout Shelter');
  });
});

describe('the frame-time chart (D9)', () => {
  const series = (frames: number[], steadyFrom: number | null): FrameSeries => ({
    session: 's1',
    frames: frames.length,
    steadyFrom,
    points: frames.map((frameMilli, i) => ({ tMs: 1000 + i * 10, frameMilli }))
  });

  it('spans the box, keeps hitches visible and reports where the steady part starts', () => {
    const c = frameChart(series([33_340, 8_330, 16_670, 8_330, 8_330], 2), 400, 100);
    const pts = c.points.split(' ').map((p) => p.split(',').map(Number));
    expect(pts).toHaveLength(5);
    expect(pts[0]?.[0]).toBe(0);
    expect(pts.at(-1)?.[0]).toBe(400);
    // Higher on the chart (smaller y) is slower; the slowest frame stays inside the box.
    expect(pts[0]![1]).toBeLessThan(pts[1]![1]!);
    expect(Math.min(...pts.map((p) => p[1]!))).toBeGreaterThanOrEqual(0);
    expect(c.maxMilli).toBe(33_340);
    expect(c.topMilli).toBeGreaterThan(33_340);
    expect(c.steadyFrom).toBe(2);
    expect(c.refs.map((r) => r.milli)).toEqual([16_667, 33_333]);
  });

  it('draws no steady mark on the time axis (review: slow start-up frames put it far too early)', () => {
    // 60 frames at 33.3 ms (2 s), then 600 at 8.3 ms (5 s); frame 60 is at 2 s of 7, not 60/660
    // of the width. An index cannot be placed on a downsampled time axis, so nothing is drawn.
    const slow = Array.from({ length: 60 }, (_, i) => ({ tMs: 1000 + Math.round(i * 33.3), frameMilli: 33_300 }));
    const fast = Array.from({ length: 600 }, (_, i) => ({ tMs: 3000 + Math.round(i * 8.33), frameMilli: 8_330 }));
    const c = frameChart({ session: 's1', frames: 660, steadyFrom: 60, points: [...slow, ...fast] }, 700, 100);
    expect(c).not.toHaveProperty('steadyX');
    expect(c.steadyFrom).toBe(60);
    expect(frameChart({ session: 's1', frames: 10, steadyFrom: 99, points: [] }).steadyFrom).toBe(9);
  });

  it('handles no points, one point, and a session that never got steady', () => {
    expect(frameChart(series([], null)).points).toBe('');
    expect(frameChart(series([], null)).steadyFrom).toBeNull();
    const one = frameChart(series([8_330], null), 200, 50);
    // Centred; 8.33 ms is half of the axis, whose top is one 60 Hz refresh.
    expect(one.topMilli).toBe(16_667);
    expect(one.points).toBe('100,25');
    expect(one.refs.map((r) => r.milli)).toEqual([16_667]);
  });
});

describe('a Done job says what was done (M3 sitting: "Installing…" on a Done row)', () => {
  it('puts the first word in its finished form', () => {
    expect(finishedLabel('Installing the game engine')).toBe('Installed the game engine');
    expect(finishedLabel('Install Steam app 588430')).toBe('Installed Steam app 588430');
    expect(finishedLabel('Refresh the Steam library')).toBe('Refreshed the Steam library');
    expect(finishedLabel('Rolling back x')).toBe('Rolled back x');
    expect(finishedLabel('Setting up')).toBe('Set up');
    expect(finishedLabel('Installing…')).toBe('Installed');
    expect(finishedLabel('Something else')).toBe('Something else');
    expect(finishedLabel('')).toBe('');
  });

  it('applies only to a job that succeeded', () => {
    expect(jobTitle({ title: 'Installing the game engine', status: 'succeeded' })).toBe('Installed the game engine');
    for (const status of ['running', 'failed', 'cancelled', 'interrupted', 'queued'] as const) {
      expect(jobTitle({ title: 'Installing the game engine', status })).toBe('Installing the game engine');
    }
    // No title yet (an event raced `started`): plain words, never the job's kind.
    expect(jobTitle({ title: '', status: 'running' })).toBe(en.downloads.untitled);
    expect(finishedLabel('Saving a restore point of Alpha')).toBe('Saved a restore point of Alpha');
    expect(finishedLabel('Moving the saves of Alpha to Steam')).toBe('Moved the saves of Alpha to Steam');
    expect(finishedLabel('Forgetting the extra copy of Alpha')).toBe('Forgot the extra copy of Alpha');
  });

  it("a row's step is the core's words or a phase's, never a key (M4.5 polish item 1)", () => {
    expect(jobWhere({ stepTitle: 'Sikarugir 11.0 engine', phase: 'fetch' })).toBe('Sikarugir 11.0 engine');
    expect(jobWhere({ stepTitle: '', phase: 'fetch' })).toBe(en.downloads.phases.fetch);
    expect(jobWhere({ stepTitle: '', phase: 'extract' })).toBe('Unpacking');
    expect(jobWhere({ stepTitle: '', phase: 'd3d11-triangle pass' })).toBe('');
    expect(jobWhere({ stepTitle: '  ', phase: '' })).toBe('');
  });
});

describe("DepotDownloader's QR (D6)", () => {
  it('is not a sign-in: it has its own state, and goes when the Steam download ends', () => {
    const st = emptyState();
    applyEvent(st, { type: 'job', kind: 'started', job: 7, jobKind: 'steamInstall', label: 'Install Steam app 356670', title: 'Install Steam app 356670' });
    applyEvent(st, { type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30, source: 'depotDownloader' });
    expect(st.downloadQr).toEqual({ svg: '<svg/>', expiresInS: 30, job: 7 });
    expect(st.qr).toBeNull();
    // Another job ending leaves it; the download's end takes it away.
    applyEvent(st, { type: 'job', kind: 'started', job: 8, jobKind: 'scanGame', label: 'Scan x', title: 'Scan x' });
    applyEvent(st, { type: 'job', kind: 'finished', job: 8, elapsed: 1 });
    expect(st.downloadQr).not.toBeNull();
    applyEvent(st, { type: 'job', kind: 'failed', job: 7, error: { kind: 'network', message: 'x', detail: null, space: null }, retryable: true });
    expect(st.downloadQr).toBeNull();
    // The sign-in QR (no source, or null) is unchanged.
    applyEvent(st, { type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30, source: null });
    expect(st.qr).toEqual({ svg: '<svg/>', expiresInS: 30 });
    expect(st.downloadQr).toBeNull();
  });

  const started = (job: number, jobKind: 'steamInstall' | 'steamVerify' | 'steamUpdate') =>
    ({ type: 'job', kind: 'started', job, jobKind, label: `job ${job}`, title: `Job ${job}` }) as const;
  const qr = { type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30, source: 'depotDownloader' } as const;

  it("goes when its own download is interrupted or paused (review: it stayed over every page)", () => {
    const st = emptyState();
    applyEvent(st, started(7, 'steamInstall'));
    applyEvent(st, qr);
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 7, error: { kind: 'noSpace', message: 'x', detail: null, space: null } });
    expect(st.downloadQr).toBeNull();
  });

  it("another title's download ending leaves it; its own ending takes it (review: any Steam download cleared it)", () => {
    const st = emptyState();
    applyEvent(st, started(7, 'steamInstall'));
    applyEvent(st, qr);
    expect(st.downloadQr?.job).toBe(7);
    // A second download starts after the QR came, then is cancelled, then a verify ends.
    applyEvent(st, started(9, 'steamUpdate'));
    applyEvent(st, { type: 'job', kind: 'cancelled', job: 9 });
    applyEvent(st, started(10, 'steamVerify'));
    applyEvent(st, { type: 'job', kind: 'finished', job: 10, elapsed: 1 });
    expect(st.downloadQr).not.toBeNull();
    // A rotated QR keeps its job.
    applyEvent(st, { ...qr, svg: '<svg id="2"/>' });
    expect(st.downloadQr).toEqual({ svg: '<svg id="2"/>', expiresInS: 30, job: 7 });
    applyEvent(st, { type: 'job', kind: 'finished', job: 7, elapsed: 1 });
    expect(st.downloadQr).toBeNull();
  });

  it('with two downloads running it names no job, and goes once none is left', () => {
    const st = emptyState();
    applyEvent(st, started(7, 'steamInstall'));
    applyEvent(st, started(8, 'steamInstall'));
    applyEvent(st, qr);
    expect(st.downloadQr?.job).toBeNull();
    applyEvent(st, { type: 'job', kind: 'finished', job: 7, elapsed: 1 });
    expect(st.downloadQr).not.toBeNull();
    applyEvent(st, { type: 'job', kind: 'failed', job: 8, error: { kind: 'network', message: 'x', detail: null, space: null }, retryable: true });
    expect(st.downloadQr).toBeNull();
  });

  it('a new snapshot drops it', () => {
    const st = emptyState();
    applyEvent(st, started(7, 'steamInstall'));
    applyEvent(st, qr);
    expect(fromSnapshot({ contractVersion: st.contractVersion, jobs: [], sessions: [], steam: null, notices: [] }).downloadQr).toBeNull();
  });
});

describe('the read-only state (C9)', () => {
  it('follows the snapshot and the notice, not the notice bar (review: dismissing the notice hid the /storage banner)', () => {
    const notice = { level: 'error', code: 'coreReadOnly', message: 'The disk is full' } as const;
    const st = fromSnapshot({ contractVersion: 1, jobs: [], sessions: [], steam: null, notices: [notice] });
    expect(st.readOnly).toBe(true);
    st.notices.splice(0, 1);
    expect(st.readOnly).toBe(true);
    const fresh = emptyState();
    expect(fresh.readOnly).toBe(false);
    applyEvent(fresh, { type: 'notice', ...notice });
    expect(fresh.readOnly).toBe(true);
    applyEvent(fresh, { type: 'notice', level: 'warning', code: 'crashedLastRun', message: 'x' });
    expect(fresh.readOnly).toBe(true);
    expect(fromSnapshot({ contractVersion: 1, jobs: [], sessions: [], steam: null, notices: [] }).readOnly).toBe(false);
  });
});
