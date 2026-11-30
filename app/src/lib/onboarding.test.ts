// The /welcome flow against mocked IPC, with job states reduced from channel events by a real
// CoreStore: the happy path, every failure path's one action, adoption after a reload, Steam and
// D3DMetal.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { Channel } from '@tauri-apps/api/core';
import type { ArtifactView, CoreEvent, DoctorReport } from '#lib/bindings.ts';
import { CoreStore } from './core.svelte.ts';
import { installRosetta, Onboarding, showRosettaHelp, stopRosettaWatch } from './onboarding.svelte.ts';
import en from './strings/en.json';
import { appInfo, artifact, coreError, doctorReport, rustSend, snapshot, steamStatus, tick } from './testing.ts';

afterEach(() => clearMocks());

type Handler = (args: Record<string, unknown>) => unknown;

function harness(over: Record<string, Handler> = {}) {
  const calls: Array<[string, Record<string, unknown>]> = [];
  let channel: Channel<CoreEvent> | null = null;
  let index = 0;
  let nextJob = 1;
  const state = {
    artifacts: [
      artifact('runtime/sikarugir-11.0_1', { onboarding: true, size: 300 }),
      artifact('renderer/dxmt-0.80', { onboarding: true, size: 100, state: 'available' }),
      artifact('renderer/moltenvk-1.4.2', { onboarding: true, size: 100, state: 'available' }),
      artifact('component/depotdownloader-3.4.0', { state: 'available' })
    ] as ArtifactView[],
    doctor: doctorReport() as DoctorReport
  };
  const base: Record<string, Handler> = {
    app_info: () => appInfo(),
    subscribe: (a) => {
      channel = a.onEvent as Channel<CoreEvent>;
      return snapshot({ steam: steamStatus() });
    },
    doctor: () => state.doctor,
    artifacts_list: () => state.artifacts,
    onboard: () => ({ job: nextJob++ }),
    canaries_run: () => ({ job: nextJob++ }),
    job_resume: () => null,
    storage_report: () => ({ free: 1_000, reserve: 5_000, games: [], artifacts: 0, archives: 0, caches: 0, logs: 0 }),
    update_check: () => null,
    steam_signin_begin: () => ({ svg: '<svg/>', expiresInS: 30 }),
    steam_signin_cancel: () => null,
    d3dmetal_detect: () => null,
    d3dmetal_import: () => ({ job: nextJob++ }),
    pick_path: () => null
  };
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push([cmd, a]);
    const h = over[cmd] ?? base[cmd];
    if (!h) throw new Error(`unexpected ${cmd}`);
    return h(a);
  });
  const store = new CoreStore();
  const send = async (...evs: CoreEvent[]) => {
    for (const ev of evs) rustSend<CoreEvent>(channel as unknown as Channel<CoreEvent>, index++, ev);
    await tick();
  };
  const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);
  return { store, send, calls, called, state };
}

const started = (job: number, jobKind: 'onboard' | 'installArtifact' | 'runCanaries' | 'importGptk' = 'onboard'): CoreEvent => ({
  type: 'job',
  kind: 'started',
  job,
  jobKind,
  label: `job ${job}`,
  title: `Job ${job}`
});
const finished = (job: number): CoreEvent => ({ type: 'job', kind: 'finished', job, elapsed: 1 });
const nav = () => ({ goto: vi.fn(async (_url: string) => undefined) });

describe('Onboarding: the happy path', () => {
  it('check → one onboarding job, its template step being the graphics check, all from core answers and events', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    expect(w.steps.check).toBe('pending');
    await w.check();
    expect(w.steps).toMatchObject({ check: 'done', engine: 'pending', graphics: 'pending', steam: 'pending', d3dmetal: 'pending' });
    expect(w.engine?.missing.map((a) => a.id)).toEqual(['renderer/dxmt-0.80', 'renderer/moltenvk-1.4.2']);
    expect(w.canFinish).toBe(false);

    await w.installEngine();
    expect(h.called('onboard')).toHaveLength(1);
    expect(h.called('artifact_install')).toHaveLength(0);
    expect(w.engineJobs).toEqual([{ id: 1, weight: 1 }]);
    await h.send(started(1), { type: 'job', kind: 'step', job: 1, step: 1, of: 4, label: 'renderer/dxmt-0.80', title: '' });
    await h.send({ type: 'job', kind: 'progress', job: 1, done: 50, total: 100, unit: 'bytes', phase: 'fetch' });
    expect(w.steps.engine).toBe('active');
    expect(w.steps.graphics).toBe('pending');
    expect(w.enginePercent).toBe(13); // half of the first of four steps: one bar across the job

    h.state.artifacts = h.state.artifacts.map((a) => ({ ...a, state: 'installed' as const }));
    await w.load();
    expect(w.steps.engine).toBe('done');
    expect(w.canFinish).toBe(true);
    await h.send({ type: 'job', kind: 'step', job: 1, step: 3, of: 4, label: 'template', title: '' });
    expect(w.steps.graphics).toBe('active');
    await h.send({ type: 'job', kind: 'step', job: 1, step: 4, of: 4, label: 'canaries', title: '' });
    expect(w.steps.graphics).toBe('active');
    await h.send(finished(1));
    expect(w.steps.graphics).toBe('done');
    expect(h.called('canaries_run')).toHaveLength(0);
  });

  it('checks graphics on request for an engine it did not install', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.checkGraphics();
    expect(h.called('canaries_run')).toEqual([
      { scope: { kind: 'matrix', runtime: null, renderer: null, fullscreen: false, full: false } }
    ]);
    expect(w.graphicsJob).toBe(1);
    await h.send(started(1, 'runCanaries'));
    expect(w.steps.graphics).toBe('active');
    await h.send(finished(1));
    expect(w.steps.graphics).toBe('done');
  });

  it('adopts the onboarding jobs still running after a reload', async () => {
    const h = harness();
    await h.store.connect();
    await h.send(started(4), started(5, 'runCanaries'), started(6, 'importGptk'), finished(4));
    const w = new Onboarding({ ui: () => h.store.ui });
    w.adopt();
    expect(w.engineJobs).toEqual([]);
    expect(w.graphicsJob).toBe(5);
    expect(w.importJob).toBe(6);
    expect(w.steps.graphics).toBe('active');
    expect(w.steps.d3dmetal).toBe('active');
  });
});

describe('Onboarding: failure paths, each with one action', () => {
  it('macOS too old and no APFS: refusals; the action checks again', async () => {
    for (const [id, kind] of [
      ['macos', 'macos'],
      ['apfs', 'apfs']
    ] as const) {
      const h = harness();
      h.state.doctor = doctorReport({ [id]: 'refused' });
      await h.store.connect();
      const w = new Onboarding({ ui: () => h.store.ui });
      await w.check();
      expect(w.steps.check).toBe('failed');
      expect(w.failure).toMatchObject({ kind, job: null, detail: 'refused' });
      const n = nav();
      await w.act(w.failure!, n);
      expect(h.called('doctor')).toHaveLength(2);
      expect(n.goto).not.toHaveBeenCalled();
    }
  });

  it('Rosetta missing: "Install Rosetta" asks macOS (rosetta_install) by default, keeps the Terminal steps as the fallback and checks again when the app is active again (WP-4.5.2)', async () => {
    const h = harness({ rosetta_install: () => null });
    h.state.doctor = doctorReport({ rosetta: 'Rosetta 2 is not installed' });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    expect(w.failure?.kind).toBe('rosetta');
    await w.act(w.failure!, nav());
    expect(h.called('rosetta_install')).toHaveLength(1);
    expect(w.error).toBeNull();
    expect(w.rosettaHelp).toBe(true);
    expect(w.note).toBe(en.recovery.rosetta.asked);
    expect(h.called('doctor')).toHaveLength(2);
    // Back from macOS's window, still missing: checked again, the steps stay.
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(h.called('doctor')).toHaveLength(3);
    expect(w.rosettaHelp).toBe(true);
    // Installed now: the next activation passes, and the watch ends with it.
    h.state.doctor = doctorReport();
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(h.called('doctor')).toHaveLength(4);
    expect(w.failure).toBeNull();
    expect(w.rosettaHelp).toBe(false);
    expect(w.note).toBeNull();
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(h.called('doctor')).toHaveLength(4);
  });

  it('Rosetta missing and no helper to open (a dev build): the Terminal steps, no error', async () => {
    const h = harness({
      rosetta_install: () => {
        throw coreError('notFound', "This copy of jmac can't open macOS's Rosetta installer");
      }
    });
    h.state.doctor = doctorReport({ rosetta: 'Rosetta 2 is not installed' });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui, rosetta: installRosetta });
    await w.check();
    await w.act(w.failure!, nav());
    expect(h.called('rosetta_install')).toHaveLength(1);
    expect(w.error).toBeNull();
    expect(w.rosettaHelp).toBe(true);
    expect(w.note).toBe(en.recovery.rosetta.noWindow);
    expect(h.called('doctor')).toHaveLength(2);
    // Back from Terminal: checked again; a page that goes away ends the watch.
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(h.called('doctor')).toHaveLength(3);
    stopRosettaWatch(w);
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(h.called('doctor')).toHaveLength(3);

    // Another action still runs as given.
    const rosetta = vi.fn(async () => undefined);
    const w2 = new Onboarding({ ui: () => h.store.ui, rosetta });
    await w2.check();
    await w2.act(w2.failure!, nav());
    expect(rosetta).toHaveBeenCalledOnce();
    expect(rosetta).toHaveBeenCalledWith(w2);
    expect(w2.error).toBeNull();
  });

  it('the Rosetta help (showRosettaHelp, the fallback): shows how, checks again, and hides once it passes', async () => {
    const h = harness();
    h.state.doctor = doctorReport({ rosetta: 'Rosetta 2 is not installed' });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui, rosetta: showRosettaHelp });
    await w.check();
    expect(w.rosettaHelp).toBe(false);
    await w.act(w.failure!, nav());
    expect(w.error).toBeNull();
    expect(w.rosettaHelp).toBe(true);
    expect(h.called('doctor')).toHaveLength(2);
    h.state.doctor = doctorReport();
    await w.check();
    expect(w.failure).toBeNull();
    expect(w.rosettaHelp).toBe(false);
  });

  it('low space from the check: required vs free, and the action opens Storage', async () => {
    const h = harness();
    h.state.doctor = doctorReport({ space: '1.0 KB free' });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    expect(h.called('storage_report')).toHaveLength(1);
    // Missing engine (200) plus the reserve (5,000) against 1,000 free.
    expect(w.failure).toMatchObject({ kind: 'lowSpace', required: 5_200, available: 1_000 });
    const n = nav();
    await w.act(w.failure!, n);
    expect(n.goto).toHaveBeenCalledWith('/storage');
  });

  it('low space during the install: the core numbers, and Storage', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    await w.installEngine();
    await h.send(started(1), {
      type: 'job',
      kind: 'interrupted',
      job: 1,
      error: coreError('noSpace', 'disk full', { space: { required: 9_000, available: 10 } })
    });
    expect(w.steps.engine).toBe('failed');
    expect(w.failure).toMatchObject({ kind: 'lowSpace', required: 9_000, available: 10, job: 1 });
  });

  it('a dropped connection: Retry resumes the interrupted download', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    await w.installEngine();
    await h.send(started(1), { type: 'job', kind: 'interrupted', job: 1, error: coreError('network', 'connection reset') });
    expect(w.failure).toMatchObject({ kind: 'network', job: 1 });
    await w.act(w.failure!, nav());
    expect(h.called('job_resume')).toEqual([{ id: 1 }]);
    // The resumed job reports again: the step is back to running.
    await h.send({ type: 'job', kind: 'step', job: 1, step: 1, of: 3, label: 'fetch', title: '' });
    expect(w.failure).toBeNull();
    expect(w.steps.engine).toBe('active');
  });

  it('no network for a failed install: Retry starts the job again', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    await w.installEngine();
    await h.send(started(1), {
      type: 'job',
      kind: 'failed',
      job: 1,
      error: coreError('network', 'offline'),
      retryable: true
    });
    await w.act(w.failure!, nav());
    expect(h.called('onboard')).toHaveLength(2);
    expect(w.engineJobs).toEqual([{ id: 2, weight: 1 }]);
  });

  it('a failed template with every artifact installed: Retry still starts the job', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    await w.installEngine();
    await h.send(started(1), {
      type: 'job',
      kind: 'failed',
      job: 1,
      error: coreError('network', 'offline'),
      retryable: true
    });
    h.state.artifacts = h.state.artifacts.map((a) => ({ ...a, state: 'installed' as const }));
    await w.act(w.failure!, nav());
    expect(h.called('onboard')).toHaveLength(2);
  });

  it('no network at the check: Retry checks again', async () => {
    const h = harness();
    h.state.doctor = doctorReport({}, [{ id: 'network', status: 'fail', message: 'offline' }]);
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    expect(w.failure).toMatchObject({ kind: 'network', job: null });
    await w.act(w.failure!, nav());
    expect(h.called('doctor')).toHaveLength(2);
  });

  it('a pruned upstream asset: "Check for Updates" asks the update check', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    await w.installEngine();
    await h.send(started(1), {
      type: 'job',
      kind: 'failed',
      job: 1,
      error: coreError('integrity', 'sha256 mismatch on every URL'),
      retryable: false
    });
    expect(w.failure).toMatchObject({ kind: 'pruned', job: 1 });
    await w.act(w.failure!, nav());
    expect(h.called('update_check')).toHaveLength(1);
    expect(w.note).toBe(en.welcome.updateNone);

    const h2 = harness({
      update_check: () => ({ version: '0.2.0', channel: 'stable', url: 'https://example.invalid', notes: '', published: '2026-11-02' })
    });
    await h2.store.connect();
    const w2 = new Onboarding({ ui: () => h2.store.ui });
    await w2.act({ kind: 'pruned', detail: '', required: null, available: null, job: null }, nav());
    expect(w2.note).toContain('0.2.0');
  });

  it('"Check for Updates" with no answer is its own failure, and its retry checks for updates again', async () => {
    let answer: () => unknown = () => {
      throw coreError('notFound', "Couldn't check for updates: no published release list was found");
    };
    const h = harness({ update_check: () => answer() });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    const doctor = h.called('doctor').length;
    await w.act({ kind: 'pruned', detail: '', required: null, available: null, job: 1 }, nav());
    expect(w.updateError).toMatchObject({ kind: 'notFound' });
    // Not the page-wide error, whose Try Again would run the system check.
    expect(w.error).toBeNull();
    expect(w.note).toBeNull();
    answer = () => null;
    await w.retryUpdateCheck();
    expect(h.called('update_check')).toHaveLength(2);
    expect(h.called('doctor')).toHaveLength(doctor);
    expect(w.updateError).toBeNull();
    expect(w.note).toBe(en.welcome.updateNone);
  });

  it('an error no path covers shows the generic copy instead', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    await w.installEngine();
    await h.send(started(1), { type: 'job', kind: 'failed', job: 1, error: coreError('internal', 'boom'), retryable: false });
    expect(w.failure).toBeNull();
    expect(w.engineError).toMatchObject({ kind: 'internal', message: 'boom', notImplemented: false });
    expect(w.steps.engine).toBe('failed');
  });

  it('a failed command lands in `error`', async () => {
    const h = harness({
      doctor: () => {
        throw { kind: 'internal', message: 'core down', detail: null, space: null, notImplemented: false };
      }
    });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.check();
    expect(w.error).toMatchObject({ kind: 'internal', message: 'core down' });
    expect(w.checking).toBe(false);
  });
});

describe('Onboarding: optional steps', () => {
  it('Steam: the QR code arrives as an event, then the sign-in', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    expect(w.steps.steam).toBe('pending');
    await w.signInSteam();
    expect(h.called('steam_signin_begin')).toHaveLength(1);
    await h.send({ type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30 });
    expect(w.steps.steam).toBe('active');
    await h.send({ type: 'steam', kind: 'signedIn', persona: 'Player' });
    expect(w.steps.steam).toBe('done');
    expect(h.store.ui.steam?.persona).toBe('Player');
  });

  it('Steam: Show Code waits on its own, and a failure stays on the card', async () => {
    let answer: (v: unknown) => void = () => undefined;
    let fail = false;
    const h = harness({
      steam_signin_begin: () => {
        if (fail) throw { kind: 'network', message: 'Steam did not answer', detail: null, space: null, notImplemented: false };
        return new Promise((r) => (answer = r));
      }
    });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    const pending = w.signInSteam();
    await tick();
    expect(w.steamBusy).toBe(true);
    expect(w.busy).toBe(false);
    answer({ svg: '<svg/>', expiresInS: 30 });
    await pending;
    expect(w.steamBusy).toBe(false);
    fail = true;
    await w.signInSteam();
    expect(w.steamError).toMatchObject({ kind: 'network', message: 'Steam did not answer' });
    expect(w.error).toBeNull();
    expect(w.steamBusy).toBe(false);
  });

  it('Steam can be skipped (cancelling a shown code)', async () => {
    const h = harness();
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.signInSteam();
    await h.send({ type: 'steam', kind: 'qrChallenge', svg: '<svg/>', expiresInS: 30 });
    await w.skipSteam();
    expect(h.called('steam_signin_cancel')).toHaveLength(1);
  });

  it('D3DMetal: a found disk image, a picked one, or nothing', async () => {
    const h = harness({
      d3dmetal_detect: () => ({ path: '/Users/x/Downloads/GPTK.dmg', name: 'GPTK.dmg', size: 1_000 })
    });
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.detectD3dMetal();
    expect(w.candidate?.name).toBe('GPTK.dmg');
    await w.importD3dMetal();
    expect(h.called('pick_path')).toEqual([{ kind: 'dmg' }]);
    expect(h.called('d3dmetal_import')).toHaveLength(0);
    await w.importD3dMetal(w.candidate?.path);
    expect(h.called('d3dmetal_import')).toEqual([{ dmg: '/Users/x/Downloads/GPTK.dmg' }]);
    expect(w.steps.d3dmetal).toBe('active');
    await h.send(started(1, 'importGptk'), finished(1));
    expect(w.steps.d3dmetal).toBe('done');
    w.skipD3dMetal();
    expect(w.steps.d3dmetal).toBe('done');
  });

  it('an imported D3DMetal artifact counts as done', async () => {
    const h = harness();
    h.state.artifacts = [...h.state.artifacts, artifact('imported/d3dmetal-3.0', { kind: 'imported', state: 'userImported' })];
    await h.store.connect();
    const w = new Onboarding({ ui: () => h.store.ui });
    await w.load();
    expect(w.steps.d3dmetal).toBe('done');
  });
});
