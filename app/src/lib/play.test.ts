// The Play state machine (ARCHITECTURE §16.2): every phase from the core's facts, and the whole
// sequence Get → Installing → Preparing → Play → Starting → Running (Stop) → Play driven by
// CoreEvents through the reducer, as the window sees them.
import { describe, expect, it } from 'vitest';
import type { CoreEvent, GameSummary, SessionState } from './bindings.ts';
import { JobOrigins } from './joborigins.svelte.ts';
import { actionable, busy, overallPercent, playPhase, type PlayInput } from './play.ts';
import { PlayControl, gameJobs, phaseLabel } from './playcontrol.svelte.ts';
import { applyEvent, emptyState, fromSnapshot, type SessionUi } from './reduce.ts';
import en from './strings/en.json';
import { coreError, game, jobUi, snapshot } from './testing.ts';

const G = 'steam:356670';

function input(over: Partial<PlayInput> = {}, g: Partial<GameSummary> = {}): PlayInput {
  return { game: game(G, 'Spooky', { state: 'notInstalled', ...g }), jobs: [], sessions: [], pending: null, ...over };
}

function session(id: string, state: SessionState): SessionUi {
  return { id, game: G, title: 'Spooky', state, p50Milli: null, p99Milli: null, fallback: null };
}

describe('playPhase', () => {
  it('starts at Get for a Steam title that is not installed, and refuses Linux-only ones', () => {
    expect(playPhase(input())).toEqual({ kind: 'get' });
    expect(playPhase(input({}, { linuxOnly: true }))).toEqual({ kind: 'unsupported' });
    expect(actionable({ kind: 'get' })).toBe(true);
    expect(actionable({ kind: 'unsupported' })).toBe(false);
  });

  it('shows Installing with the job percent, then Preparing for the post-download steps', () => {
    const downloading = jobUi(7, { kind: 'steamInstall', step: 2, of: 3, stepLabel: 'download', done: 25, total: 100 });
    expect(playPhase(input({ jobs: [downloading] }))).toEqual({ kind: 'installing', job: 7, percent: 41 });
    const verifying = jobUi(7, { kind: 'steamInstall', step: 3, of: 3, stepLabel: 'verify', done: 0, total: 100 });
    expect(playPhase(input({ jobs: [verifying] }))).toEqual({ kind: 'preparing', job: 7 });
    const redists = jobUi(7, { kind: 'steamInstall', step: 0, of: 0, stepLabel: '', phase: 'dependencies' });
    expect(playPhase(input({ jobs: [redists] }))).toEqual({ kind: 'preparing', job: 7 });
    const own = jobUi(9, { kind: 'installRedists' });
    expect(playPhase(input({ jobs: [own] }, { state: 'installed' }))).toEqual({ kind: 'preparing', job: 9 });
    expect(playPhase(input({ pending: 'install' }))).toEqual({ kind: 'installing', job: null, percent: null });
    expect(playPhase(input({}, { state: 'installing' }))).toEqual({ kind: 'installing', job: null, percent: null });
    expect(busy({ kind: 'installing', job: 7, percent: 41 })).toBe(true);
  });

  it('offers Resume after an interruption and Try Again after a failure', () => {
    const interrupted = jobUi(3, { kind: 'steamInstall', status: 'interrupted', error: coreError('network') });
    expect(playPhase(input({ jobs: [interrupted] }))).toEqual({ kind: 'interrupted', job: 3 });
    const failed = jobUi(4, { kind: 'steamInstall', status: 'failed', error: coreError('integrity') });
    expect(playPhase(input({ jobs: [interrupted, failed] }))).toEqual({ kind: 'failed', job: 4 });
    expect(actionable({ kind: 'failed', job: 4 })).toBe(true);
    // A finished install while the library still says "not installed": Preparing, never Get.
    const done = jobUi(5, { kind: 'steamInstall', status: 'succeeded' });
    expect(playPhase(input({ jobs: [failed, done] }))).toEqual({ kind: 'preparing', job: 5 });
  });

  it('plays, starts, runs and stops from sessions', () => {
    expect(playPhase(input({}, { state: 'installed' }))).toEqual({ kind: 'play', attention: false });
    expect(playPhase(input({}, { state: 'needsAttention' }))).toEqual({ kind: 'play', attention: true });
    expect(playPhase(input({ pending: 'play' }, { state: 'installed' }))).toEqual({ kind: 'starting', session: null });
    const s = 'S1';
    expect(playPhase(input({ sessions: [session(s, { state: 'starting' })] }, { state: 'installed' }))).toEqual({ kind: 'starting', session: s });
    expect(playPhase(input({ sessions: [session(s, { state: 'waitingWindow' })] }, { state: 'installed' }))).toEqual({ kind: 'starting', session: s });
    expect(playPhase(input({ sessions: [session(s, { state: 'running', gameMode: 'on' })] }, { state: 'installed' }))).toEqual({
      kind: 'running',
      session: s,
      gameMode: 'on'
    });
    expect(playPhase(input({ sessions: [session(s, { state: 'stopping' })] }, { state: 'installed' }))).toEqual({ kind: 'stopping', session: s });
    expect(playPhase(input({ sessions: [session(s, { state: 'exited', outcome: { kind: 'stoppedByUser' } })] }, { state: 'installed' }))).toEqual({
      kind: 'play',
      attention: false
    });
    // A speculative warm is not a launch.
    expect(playPhase(input({ sessions: [session(s, { state: 'warming' })] }, { state: 'installed' }))).toEqual({ kind: 'play', attention: false });
    // Running per the library, but no session this window saw: Stop has no target.
    const blind = playPhase(input({}, { state: 'running' }));
    expect(blind).toEqual({ kind: 'running', session: null, gameMode: null });
    expect(actionable(blind)).toBe(false);
    expect(actionable({ kind: 'running', session: s, gameMode: 'on' })).toBe(true);
    expect(playPhase(input({}, { state: 'unavailable' }))).toEqual({ kind: 'unavailable' });
  });

  it('computes overall percent across steps and labels every phase', () => {
    expect(overallPercent(jobUi(1, { step: 1, of: 2, done: 50, total: 100 }))).toBe(25);
    expect(overallPercent(jobUi(1, { step: 0, of: 0, done: 3, total: 4 }))).toBe(75);
    expect(overallPercent(jobUi(1, { step: 0, of: 0, total: null }))).toBeNull();
    expect(overallPercent(jobUi(1, { status: 'succeeded' }))).toBe(100);
    expect(overallPercent(jobUi(1, { step: 2, of: 2, done: 100, total: 100 }))).toBe(99);
    expect(phaseLabel({ kind: 'installing', job: 1, percent: 42 })).toBe('Installing 42%');
    expect(phaseLabel({ kind: 'installing', job: null, percent: null })).toBe(en.play.installingUnknown);
    expect(phaseLabel({ kind: 'preparing', job: null })).toBe(en.play.preparing);
    expect(phaseLabel({ kind: 'running', session: 's', gameMode: null })).toBe(en.play.stop);
    expect(phaseLabel({ kind: 'starting', session: null })).toBe(en.play.starting);
  });
});

describe('per-step progress', () => {
  it('never goes backwards across a step change', () => {
    const ui = emptyState();
    const pct: number[] = [];
    const ev = (e: CoreEvent) => {
      applyEvent(ui, e);
      const j = ui.jobs[1];
      if (j) pct.push(overallPercent(j) ?? -1);
    };
    ev({ type: 'job', kind: 'started', job: 1, jobKind: 'steamInstall', label: 'x', title: 'x' });
    for (const [step, label] of [[1, 'manifest'], [2, 'download'], [3, 'verify']] as const) {
      ev({ type: 'job', kind: 'step', job: 1, step, of: 3, label, title: '' });
      for (const done of [25, 50, 75, 100]) ev({ type: 'job', kind: 'progress', job: 1, done, total: 100, unit: 'items', phase: label });
    }
    for (let i = 1; i < pct.length; i++) expect(pct[i], `${pct.join(',')}`).toBeGreaterThanOrEqual(pct[i - 1] as number);
    expect(pct.at(-1)).toBe(99);
  });
});

describe('jobs the core names the game on', () => {
  const none = () => new JobOrigins();
  const origins = none();

  it('shows Resume for an interrupted install this window never started', () => {
    origins.clear();
    const ui = emptyState();
    // A journal row adopted after a restart, or a CLI job: no origin here, and the core names it.
    applyEvent(ui, { type: 'job', kind: 'started', job: 40, jobKind: 'steamInstall', label: 'Install', title: 'Install', game: G });
    applyEvent(ui, { type: 'job', kind: 'interrupted', job: 40, error: null });
    const pc = new PlayControl({ ui: () => ui, origins });
    expect(pc.phase(game(G, 'Spooky', { state: 'notInstalled' }))).toEqual({ kind: 'interrupted', job: 40 });
    expect(pc.phase(game('steam:1', 'Other', { state: 'notInstalled' })).kind).toBe('get');
  });

  it('keeps the prefix jobs this window started, which the core ties to no game', () => {
    origins.clear();
    const ui = emptyState();
    origins.record(41, { kind: 'prefixReset', game: G, keepSaves: true });
    applyEvent(ui, { type: 'job', kind: 'started', job: 41, jobKind: 'resetPrefix', label: 'Reset', title: 'Reset' });
    expect(gameJobs(ui, origins, G).map((j) => j.id)).toEqual([41]);
  });
});

describe('the whole sequence through the reducer', () => {
  it('Get → Installing 42% → Preparing… → Play → Starting… → Running (Stop) → Play', () => {
    const ui = emptyState();
    const origins = new JobOrigins();
    origins.clear();
    const pc = new PlayControl({ ui: () => ui, origins });
    let summary = game(G, 'Spooky', { state: 'notInstalled' });
    const seen: string[] = [];
    const look = () => {
      const p = pc.phase(summary);
      const label = phaseLabel(p);
      if (seen.at(-1) !== label) seen.push(label);
    };
    const ev = (e: CoreEvent) => {
      applyEvent(ui, e);
      look();
    };
    look();
    origins.record(11, { kind: 'steamInstall', game: G, appid: 356670 });
    ev({ type: 'job', kind: 'started', job: 11, jobKind: 'steamInstall', label: 'Installing Spooky', title: 'Installing Spooky' });
    ev({ type: 'job', kind: 'step', job: 11, step: 1, of: 2, label: 'download', title: '' });
    ev({ type: 'job', kind: 'progress', job: 11, done: 84, total: 100, unit: 'bytes', phase: 'download' });
    ev({ type: 'job', kind: 'step', job: 11, step: 2, of: 2, label: 'dependencies', title: '' });
    ev({ type: 'job', kind: 'finished', job: 11, elapsed: 900 });
    summary = { ...summary, state: 'installed' }; // the library refetch after `library changed`
    look();
    ev({ type: 'session', kind: 'state', session: 'S9', game: G, state: { state: 'starting' } });
    ev({ type: 'session', kind: 'state', session: 'S9', game: G, state: { state: 'waitingWindow' } });
    ev({ type: 'session', kind: 'state', session: 'S9', game: G, state: { state: 'running', gameMode: 'identified' } });
    ev({ type: 'session', kind: 'gameMode', session: 'S9', gameMode: 'on' });
    ev({ type: 'session', kind: 'exited', session: 'S9', outcome: { kind: 'stoppedByUser' } });
    expect(seen).toEqual(['Get', 'Installing…', 'Installing 0%', 'Installing 42%', 'Preparing…', 'Play', 'Starting…', 'Stop', 'Play']);
    const running = pc.phase(summary);
    expect(running.kind).toBe('play');
  });
});

describe('a session this window first saw in the snapshot', () => {
  // Regression documentation for fix/m3-app-quit, not the test of its fix: a session the restarted
  // app re-adopted arrives in the snapshot as Running, and its end only as events, and the page
  // leaves "Stop" when they come. This reducer already did that before the fix; the bug was that
  // no event came (the re-adopted session reported to a null sink). The fix is tested in Rust:
  // wintomac-core `the_app_s_core_takes_a_session_over_and_reports_its_stop` and wtm-supervisor
  // T1's re-adoption cases.
  it('Running (Stop) → Stopping… → Play from its state and exit events', () => {
    const S = '01M6Z7XTQG59E5Z0FC2PSW2CVD';
    const ui = fromSnapshot(
      snapshot({
        sessions: [{ id: S, game: G, title: 'Spooky', state: { state: 'running', gameMode: 'identified' }, renderer: null, prefix: null }]
      })
    );
    const origins = new JobOrigins();
    origins.clear();
    const pc = new PlayControl({ ui: () => ui, origins });
    const summary = game(G, 'Spooky', { state: 'installed' });
    expect(pc.phase(summary)).toEqual({ kind: 'running', session: S, gameMode: 'identified' });
    expect(phaseLabel(pc.phase(summary))).toBe('Stop');
    expect(pc.session(G)?.id).toBe(S);
    applyEvent(ui, { type: 'session', kind: 'state', session: S, game: G, state: { state: 'stopping' } });
    expect(pc.phase(summary)).toEqual({ kind: 'stopping', session: S });
    applyEvent(ui, { type: 'session', kind: 'state', session: S, game: G, state: { state: 'exited', outcome: { kind: 'stoppedByUser' } } });
    applyEvent(ui, { type: 'session', kind: 'exited', session: S, outcome: { kind: 'stoppedByUser' } });
    expect(pc.phase(summary)).toEqual({ kind: 'play', attention: false });
    expect(phaseLabel(pc.phase(summary))).toBe('Play');
    // The log tail keeps the ended session.
    expect(pc.session(G)?.state).toEqual({ state: 'exited', outcome: { kind: 'stoppedByUser' } });
  });

  it('leaves Running on the exit event alone (a game that quit by itself)', () => {
    const S = '01M6Z7XTQG59E5Z0FC2PSW2CVE';
    const ui = fromSnapshot(
      snapshot({ sessions: [{ id: S, game: G, title: 'Spooky', state: { state: 'running', gameMode: 'on' }, renderer: null, prefix: null }] })
    );
    const origins = new JobOrigins();
    origins.clear();
    const pc = new PlayControl({ ui: () => ui, origins });
    const summary = game(G, 'Spooky', { state: 'installed' });
    expect(pc.phase(summary).kind).toBe('running');
    applyEvent(ui, { type: 'session', kind: 'exited', session: S, outcome: { kind: 'cleanExit', code: 0 } });
    expect(pc.phase(summary)).toEqual({ kind: 'play', attention: false });
  });
});
