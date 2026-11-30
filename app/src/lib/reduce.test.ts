import { describe, expect, it } from 'vitest';
import type { CoreError, SteamStatus } from '#lib/bindings.ts';
import { MAX_NOTICES, activeJobs, applyEvent, emptyState, fromSnapshot, jobList, jobPercent } from './reduce.ts';
import { snapshot } from './testing.ts';

const steam: SteamStatus = {
  signedIn: false,
  persona: null,
  clientState: 'stopped',
  downloader: 'steamroom',
  keychainService: 'svc',
  libraryFolders: 0,
  apps: []
};

describe('fromSnapshot', () => {
  it('maps job states and sessions', () => {
    const err: CoreError = { kind: 'noSpace', message: 'full', detail: null, space: { required: 10, available: 5 } };
    const st = fromSnapshot(
      snapshot({
        jobs: [
          { id: 1, kind: 'installArtifact', label: 'a', title: 'A', state: { state: 'running', step: 2, of: 3, progress: { done: 5, total: 10, unit: 'bytes', phase: 'fetch' } } },
          { id: 2, kind: 'steamInstall', label: 'b', title: 'B', state: { state: 'interrupted', error: err }, game: 'steam:1' },
          { id: 3, kind: 'scanGame', label: 'c', title: 'C', state: { state: 'queued' } }
        ],
        sessions: [{ id: 's-1', game: 'steam:1', title: 'G', state: { state: 'starting' }, renderer: null, prefix: null }],
        steam
      })
    );
    expect(st.jobOrder).toEqual([1, 2, 3]);
    expect(st.jobs[1]).toMatchObject({ status: 'running', step: 2, of: 3, done: 5, total: 10, unit: 'bytes', phase: 'fetch' });
    expect(st.jobs[1]?.game).toBeNull();
    expect(st.jobs[2]).toMatchObject({ status: 'interrupted', retryable: true, error: err, game: 'steam:1' });
    expect(activeJobs(st).map((j) => j.id)).toEqual([1, 3]);
    expect(st.sessions['s-1']?.title).toBe('G');
    expect(st.steam?.signedIn).toBe(false);
  });
});

describe('applyEvent', () => {
  it('runs a job through its lifecycle', () => {
    const st = emptyState();
    applyEvent(st, { type: 'job', kind: 'started', job: 7, jobKind: 'steamRefreshLibrary', label: 'Refreshing', title: 'Refreshing' });
    applyEvent(st, { type: 'job', kind: 'step', job: 7, step: 1, of: 2, label: 'owned', title: '' });
    applyEvent(st, { type: 'job', kind: 'progress', job: 7, done: 3, total: 4, unit: 'bytes', phase: 'owned' });
    expect(st.jobs[7]).toMatchObject({ status: 'running', kind: 'steamRefreshLibrary', step: 1, of: 2, done: 3, total: 4 });
    expect(activeJobs(st)).toHaveLength(1);
    applyEvent(st, { type: 'job', kind: 'finished', job: 7, elapsed: 120 });
    expect(st.jobs[7]).toMatchObject({ status: 'succeeded', done: 4, elapsedMs: 120 });
    expect(activeJobs(st)).toHaveLength(0);
    expect(st.events).toBe(4);
  });

  it("keeps the core's title and step words beside its label and step key (M4.5 polish item 1)", () => {
    const st = emptyState();
    applyEvent(st, { type: 'job', kind: 'started', job: 8, jobKind: 'onboard', label: 'Installing the game engine', title: 'Installing the game engine' });
    applyEvent(st, { type: 'job', kind: 'step', job: 8, step: 1, of: 9, label: 'runtime/sikarugir-11.0_1', title: 'Sikarugir 11.0 engine' });
    expect(st.jobs[8]).toMatchObject({ stepLabel: 'runtime/sikarugir-11.0_1', stepTitle: 'Sikarugir 11.0 engine' });
    applyEvent(st, { type: 'job', kind: 'step', job: 8, step: 8, of: 9, label: 'template', title: 'Preparing the game engine' });
    expect(st.jobs[8]).toMatchObject({ stepLabel: 'template', stepTitle: 'Preparing the game engine' });
    applyEvent(st, { type: 'job', kind: 'finished', job: 8, elapsed: 1 });
    expect(st.jobs[8]).toMatchObject({ stepLabel: '', stepTitle: '', title: 'Installing the game engine' });
    applyEvent(st, { type: 'job', kind: 'started', job: 9, jobKind: 'installArtifact', label: 'Installing renderer/dxmt-0.80', title: 'Installing DXMT 0.80' });
    expect(st.jobs[9]).toMatchObject({ label: 'Installing renderer/dxmt-0.80', title: 'Installing DXMT 0.80' });
    const snap = fromSnapshot(snapshot({ jobs: [{ id: 3, kind: 'resetPrefix', label: 'Resetting g-a-67e29fb3', title: 'Resetting the settings of A', state: { state: 'queued' } }] }));
    expect(snap.jobs[3]).toMatchObject({ label: 'Resetting g-a-67e29fb3', title: 'Resetting the settings of A' });
  });

  it('records failures, cancellation and interruption', () => {
    const st = emptyState();
    const error: CoreError = { kind: 'network', message: 'offline', detail: null, space: null };
    applyEvent(st, { type: 'job', kind: 'failed', job: 1, error, retryable: true });
    applyEvent(st, { type: 'job', kind: 'cancelled', job: 2 });
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 3, error: null });
    expect(st.jobs[1]).toMatchObject({ status: 'failed', retryable: true, error });
    expect(st.jobs[2]?.status).toBe('cancelled');
    expect(st.jobs[3]).toMatchObject({ status: 'interrupted', retryable: true });
    expect(st.jobOrder).toEqual([1, 2, 3]);
  });

  it('follows a pause for a running game until the job runs again (decision 17)', () => {
    const st = fromSnapshot(
      snapshot({
        jobs: [
          { id: 1, kind: 'steamUpdate', label: 'a', title: 'A', state: { state: 'interrupted', error: null }, held: true },
          { id: 2, kind: 'steamInstall', label: 'b', title: 'B', state: { state: 'interrupted', error: null } }
        ]
      })
    );
    expect(st.jobs[1]).toMatchObject({ status: 'interrupted', held: true });
    expect(st.jobs[2]).toMatchObject({ status: 'interrupted', held: false });
    applyEvent(st, { type: 'job', kind: 'step', job: 1, step: 1, of: 2, label: 'fetch', title: '' });
    expect(st.jobs[1]).toMatchObject({ status: 'running', held: false });
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 1, error: null, held: true });
    expect(st.jobs[1]).toMatchObject({ status: 'interrupted', held: true });
    // `unhold`, or a pause by hand: the same event without `held`.
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 1, error: null });
    expect(st.jobs[1]?.held).toBe(false);
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 1, error: null, held: true });
    applyEvent(st, { type: 'job', kind: 'cancelled', job: 1 });
    expect(st.jobs[1]).toMatchObject({ status: 'cancelled', held: false });
  });

  it('tracks sessions to their outcome', () => {
    const st = emptyState();
    applyEvent(st, { type: 'session', kind: 'state', session: 's-1', game: 'steam:9', state: { state: 'running', gameMode: 'identified' } });
    applyEvent(st, { type: 'session', kind: 'gameMode', session: 's-1', gameMode: 'on' });
    expect(st.sessions['s-1']?.state).toEqual({ state: 'running', gameMode: 'on' });
    applyEvent(st, { type: 'session', kind: 'frame', session: 's-1', p50Milli: 8330, p99Milli: 16660 });
    applyEvent(st, { type: 'session', kind: 'exited', session: 's-1', outcome: { kind: 'cleanExit', code: 0 } });
    expect(st.sessions['s-1']).toMatchObject({ game: 'steam:9', p50Milli: 8330, state: { state: 'exited', outcome: { kind: 'cleanExit', code: 0 } } });
  });

  it('counts session ends for pages that show the last session', () => {
    const st = emptyState();
    applyEvent(st, { type: 'session', kind: 'state', session: 's-1', game: 'local:drmexit', state: { state: 'starting' } });
    applyEvent(st, { type: 'session', kind: 'state', session: 's-1', game: null, state: { state: 'exited', outcome: { kind: 'steamNotReady' } } });
    expect(st.sessionsEndedRev).toBe(0);
    applyEvent(st, { type: 'session', kind: 'exited', session: 's-1', outcome: { kind: 'steamNotReady' } });
    expect(st.sessionsEndedRev).toBe(1);
    expect(st.libraryRev).toBe(0);
    expect(fromSnapshot(snapshot()).sessionsEndedRev).toBe(0);
  });

  it('bumps revisions and follows Steam', () => {
    const st = fromSnapshot(snapshot({ steam: structuredClone(steam) }));
    applyEvent(st, { type: 'library', kind: 'changed', ids: ['steam:1'] });
    applyEvent(st, { type: 'artifact', kind: 'removed', artifact: 'renderer/dxmt-0.80' });
    expect(st.libraryRev).toBe(1);
    expect(st.artifactsRev).toBe(1);
    applyEvent(st, { type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30 });
    expect(st.qr).toEqual({ svg: '<svg/>', expiresInS: 30 });
    applyEvent(st, { type: 'steam', kind: 'signedIn', persona: 'Player' });
    expect(st.qr).toBeNull();
    expect(st.steam).toMatchObject({ signedIn: true, persona: 'Player' });
    applyEvent(st, { type: 'steam', kind: 'clientState', state: 'ready' });
    expect(st.steam?.clientState).toBe('ready');
    applyEvent(st, { type: 'steam', kind: 'signInFailed', reason: 'declined on the phone' });
    expect(st.qr).toBeNull();
    expect(st.signInError).toBe('declined on the phone');
    expect(st.steam?.signedIn).toBe(true);
    applyEvent(st, { type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30 });
    expect(st.signInError).toBeNull();
    applyEvent(st, { type: 'steam', kind: 'needsReauth' });
    expect(st.steam?.signedIn).toBe(false);
  });

  it('signs out (the event was dropped before fix/m3-ui-events)', () => {
    const st = fromSnapshot(snapshot({ steam: { ...structuredClone(steam), signedIn: true, persona: 'Player' } }));
    applyEvent(st, { type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30 });
    applyEvent(st, { type: 'steam', kind: 'signedOut' });
    expect(st.steam).toMatchObject({ signedIn: false, persona: null });
    expect(st.qr).toBeNull();
  });

  it('a job that ended has no current step, as a snapshot taken then shows it (block 7 of the M3 sitting)', () => {
    const st = emptyState();
    for (const [job, end] of [
      [1, { type: 'job', kind: 'finished', job: 1, elapsed: 9 }],
      [2, { type: 'job', kind: 'cancelled', job: 2 }],
      [3, { type: 'job', kind: 'failed', job: 3, error: { kind: 'internal', message: 'x', detail: null, space: null }, retryable: false }]
    ] as const) {
      applyEvent(st, { type: 'job', kind: 'started', job, jobKind: 'steamRepairClient', label: 'Rebuilding the Steam client', title: 'Rebuilding the Steam client' });
      applyEvent(st, { type: 'job', kind: 'step', job, step: 3, of: 4, label: 'first client start (pinned)', title: '' });
      applyEvent(st, { type: 'job', kind: 'progress', job, done: 1, total: 2, unit: 'items', phase: 'wait' });
      applyEvent(st, end);
      expect(st.jobs[job], `job ${job}`).toMatchObject({ step: 0, of: 0, stepLabel: '', phase: '' });
    }
    expect(jobPercent(st.jobs[1]!)).toBe(100);
    // An interrupted job keeps where it stopped (Resume continues it).
    applyEvent(st, { type: 'job', kind: 'step', job: 4, step: 2, of: 8, label: 'fetch', title: '' });
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 4, error: null });
    expect(st.jobs[4]).toMatchObject({ status: 'interrupted', step: 2, of: 8, stepLabel: 'fetch' });
  });

  it('keeps the newest notices only', () => {
    const st = emptyState();
    for (let i = 0; i < MAX_NOTICES + 5; i++) {
      applyEvent(st, { type: 'notice', level: 'info', code: 'shaderWarmup', message: `n${i}` });
    }
    expect(st.notices).toHaveLength(MAX_NOTICES);
    expect(st.notices.at(-1)?.message).toBe(`n${MAX_NOTICES + 4}`);
  });
});

describe('applyEvent: resume, artifacts, sessions', () => {
  it('brings an interrupted job back on its next step or progress (job_resume emits no started)', () => {
    const st = emptyState();
    const err: CoreError = { kind: 'network', message: 'offline', detail: null, space: null };
    applyEvent(st, { type: 'job', kind: 'started', job: 4, jobKind: 'installArtifact', label: 'Installing', title: 'Installing' });
    applyEvent(st, { type: 'job', kind: 'progress', job: 4, done: 40, total: 100, unit: 'bytes', phase: 'fetch' });
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 4, error: err });
    expect(st.jobs[4]).toMatchObject({ status: 'interrupted', retryable: true, error: err });
    expect(activeJobs(st)).toHaveLength(0);
    applyEvent(st, { type: 'job', kind: 'step', job: 4, step: 1, of: 3, label: 'fetch', title: '' });
    expect(st.jobs[4]).toMatchObject({ status: 'running', error: null, retryable: false, stepLabel: 'fetch' });
    applyEvent(st, { type: 'job', kind: 'interrupted', job: 4, error: null });
    applyEvent(st, { type: 'job', kind: 'progress', job: 4, done: 60, total: 100, unit: 'bytes', phase: 'fetch' });
    expect(st.jobs[4]?.status).toBe('running');
    applyEvent(st, { type: 'job', kind: 'finished', job: 4, elapsed: 5 });
    expect(jobPercent(st.jobs[4]!)).toBe(100);
  });

  it('never revives a finished job', () => {
    const st = emptyState();
    applyEvent(st, { type: 'job', kind: 'cancelled', job: 1 });
    applyEvent(st, { type: 'job', kind: 'failed', job: 2, error: { kind: 'internal', message: 'x', detail: null, space: null }, retryable: false });
    expect(jobList(st).map((j) => j.status)).toEqual(['cancelled', 'failed']);
  });

  it('keeps validation reports and integrity problems', () => {
    const st = emptyState();
    const runtime = { id: 'runtime/sikarugir-11.0_1', version: '11.0_1', sha256: 'ab' };
    applyEvent(st, {
      type: 'artifact',
      kind: 'validated',
      report: { runtime, template: 'tmpl-1', profile_rev: 1, ready: true, results: [] }
    });
    expect(st.validations['tmpl-1']?.ready).toBe(true);
    applyEvent(st, { type: 'artifact', kind: 'integrityProblem', artifact: 'renderer/dxmt-0.80', detail: 'sha mismatch' });
    expect(st.integrity['renderer/dxmt-0.80']).toBe('sha mismatch');
    applyEvent(st, { type: 'artifact', kind: 'installed', artifact: { id: 'renderer/dxmt-0.80', version: '0.80', sha256: 'cd' } });
    expect(st.integrity['renderer/dxmt-0.80']).toBeUndefined();
    expect(st.artifactsRev).toBe(3);
  });

  it('records renderer fallbacks and art separately from library changes', () => {
    const st = emptyState();
    applyEvent(st, { type: 'session', kind: 'fallbackAdvanced', session: 's-2', from: 'dxmt-0.80', to: 'wined3d-vk', reason: 'crash' });
    expect(st.sessions['s-2']?.fallback).toEqual({ from: 'dxmt-0.80', to: 'wined3d-vk', reason: 'crash' });
    applyEvent(st, { type: 'library', kind: 'artReady', id: 'steam:1' });
    expect(st.artRev).toBe(1);
    expect(st.libraryRev).toBe(0);
  });

  it('a concurrency prompt names no session of its own', () => {
    const st = emptyState();
    applyEvent(st, {
      type: 'session',
      kind: 'concurrencyPrompt',
      running: ['s-1'],
      runningTitles: ['Fallout Shelter'],
      wanted: 'steam:356670',
      wantedTitle: "Spooky's Jump Scare Mansion",
      limit: 1
    });
    expect(st.sessions).toEqual({});
    expect(st.concurrency).toEqual({
      running: ['s-1'],
      runningTitles: ['Fallout Shelter'],
      wanted: 'steam:356670',
      wantedTitle: "Spooky's Jump Scare Mansion"
    });
  });

  it('job percent needs a total', () => {
    const st = emptyState();
    applyEvent(st, { type: 'job', kind: 'progress', job: 9, done: 3, total: null, unit: 'bytes', phase: '' });
    expect(jobPercent(st.jobs[9]!)).toBeNull();
    applyEvent(st, { type: 'job', kind: 'progress', job: 9, done: 3, total: 4, unit: 'bytes', phase: '' });
    expect(jobPercent(st.jobs[9]!)).toBe(75);
  });
});
