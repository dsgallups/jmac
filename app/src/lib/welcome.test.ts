// The /welcome failure paths (ARCHITECTURE §16.2) as pure decisions.
import { describe, expect, it } from 'vitest';
import en from './strings/en.json';
import { failureCopy } from './strings/index.ts';
import { artifact, coreError, doctorReport, jobUi } from './testing.ts';
import {
  FAILURE_ACTION,
  combinedPercent,
  doctorFailure,
  engineReady,
  engineSet,
  errorFailure,
  jobFailure,
  otherFailures,
  type FailureKind
} from './welcome.ts';

describe('doctorFailure', () => {
  it('passes a clean report and ignores warnings', () => {
    expect(doctorFailure(doctorReport())).toBeNull();
    const warned = doctorReport();
    warned.checks[3]!.status = 'warn';
    expect(doctorFailure(warned)).toBeNull();
  });

  it.each([
    ['macos', 'macos'],
    ['rosetta', 'rosetta'],
    ['apfs', 'apfs'],
    ['space', 'lowSpace']
  ] as const)('maps a failed %s check to the %s path', (id, kind) => {
    const f = doctorFailure(doctorReport({ [id]: `${id} failed` }));
    expect(f).toEqual({ kind, detail: `${id} failed`, required: null, available: null, job: null });
  });

  it('maps a failed network check and reports refusals first', () => {
    const net = doctorReport({}, [{ id: 'network', status: 'fail', message: 'offline' }]);
    expect(doctorFailure(net)?.kind).toBe('network');
    const many = doctorReport({ space: 'low', rosetta: 'missing', macos: '14.6' });
    expect(doctorFailure(many)?.kind).toBe('macos');
    expect(doctorFailure(doctorReport({ space: 'low', rosetta: 'missing' }))?.kind).toBe('rosetta');
  });

  it('lists failing checks no path covers, without blocking', () => {
    const r = doctorReport({}, [{ id: 'runtime', status: 'fail', message: 'runtime broken' }]);
    expect(doctorFailure(r)).toBeNull();
    expect(otherFailures(r)).toEqual(['runtime broken']);
  });
});

describe('errorFailure and jobFailure', () => {
  it('maps job errors to the failure paths', () => {
    const space = { required: 5_000, available: 1_000 };
    expect(errorFailure(coreError('noSpace', 'full', { space }), 3, false)).toEqual({
      kind: 'lowSpace',
      detail: 'full',
      required: 5_000,
      available: 1_000,
      job: 3
    });
    expect(errorFailure(coreError('network'), 1, false)?.kind).toBe('network');
    expect(errorFailure(coreError('timeout'), 1, false)?.kind).toBe('network');
    expect(errorFailure(coreError('integrity', 'sha mismatch'), 1, false)?.kind).toBe('pruned');
    expect(errorFailure(coreError('notFound', '404 on every URL'), 1, false)?.kind).toBe('pruned');
    expect(errorFailure(coreError('internal'), 1, false)).toBeNull();
    expect(errorFailure(coreError('internal'), 1, true)?.kind).toBe('interrupted');
    expect(errorFailure(null, 2, true)).toMatchObject({ kind: 'interrupted', job: 2 });
    expect(errorFailure(null, 2, false)).toBeNull();
  });

  it('only failed and interrupted jobs have a failure', () => {
    expect(jobFailure(jobUi(1))).toBeNull();
    expect(jobFailure(jobUi(1, { status: 'succeeded' }))).toBeNull();
    expect(jobFailure(jobUi(1, { status: 'cancelled' }))).toBeNull();
    expect(jobFailure(jobUi(1, { status: 'failed', error: coreError('network') }))?.kind).toBe('network');
    expect(jobFailure(jobUi(1, { status: 'interrupted', error: coreError('noSpace') }))?.kind).toBe('lowSpace');
  });

  it('every path has copy and exactly one action', () => {
    const kinds = Object.keys(FAILURE_ACTION) as FailureKind[];
    expect(kinds.sort()).toEqual(Object.keys(en.welcome.failure).sort());
    for (const k of kinds) {
      expect(failureCopy[k].title && failureCopy[k].body && failureCopy[k].action, k).toBeTruthy();
    }
    expect(failureCopy.lowSpace.body).toContain('{required}');
    expect(failureCopy.lowSpace.body).toContain('{available}');
  });
});

describe('engineSet', () => {
  const list = [
    artifact('runtime/sikarugir-11.0_1', { onboarding: true, size: 160, licence: 'LGPL-2.1-or-later' }),
    artifact('renderer/dxmt-0.80', { onboarding: true, size: 20, state: 'available' }),
    artifact('renderer/moltenvk-1.4.2', { onboarding: true, size: 60, licence: 'Apache-2.0', state: 'broken' }),
    artifact('component/depotdownloader-3.4.0', { size: 30, state: 'available' })
  ];

  it('is the onboarding artifacts, with what is missing', () => {
    const s = engineSet(list);
    expect(s.items.map((a) => a.id)).toEqual(['runtime/sikarugir-11.0_1', 'renderer/dxmt-0.80', 'renderer/moltenvk-1.4.2']);
    expect(s.missing.map((a) => a.id)).toEqual(['renderer/dxmt-0.80', 'renderer/moltenvk-1.4.2']);
    expect(s.size).toBe(240);
    expect(s.missingSize).toBe(80);
    expect(s.licences).toEqual(['Apache-2.0', 'LGPL-2.1-or-later', 'MIT']);
    expect(engineReady(list)).toBe(false);
  });

  it('is ready when every onboarding artifact is installed, never when the set is empty', () => {
    expect(engineReady(list.map((a) => ({ ...a, state: 'installed' as const })))).toBe(true);
    expect(engineReady([])).toBe(false);
    expect(engineReady([artifact('component/x')])).toBe(false);
  });

  it('does not wait for a component the job fetches best effort (SteamSetup)', () => {
    const installed = list.map((a) => ({ ...a, state: 'installed' as const }));
    const setup = artifact('component/steamsetup-20240520', { onboarding: true, size: 2, state: 'available' });
    const s = engineSet([...installed, setup]);
    expect(s.items.map((a) => a.id)).toContain('component/steamsetup-20240520');
    expect(s.missing.map((a) => a.id)).toEqual(['component/steamsetup-20240520']);
    expect(engineReady([...installed, setup])).toBe(true);
    expect(engineReady([artifact('component/x', { onboarding: true })])).toBe(false);
    const runtimeMissing = installed.map((a) => (a.kind === 'runtime' ? { ...a, state: 'available' as const } : a));
    expect(engineReady([...runtimeMissing, { ...setup, state: 'installed' as const }])).toBe(false);
  });

  it('combines job progress by size', () => {
    expect(combinedPercent([])).toBeNull();
    expect(combinedPercent([{ job: jobUi(1), weight: 100 }])).toBeNull();
    expect(
      combinedPercent([
        { job: jobUi(1, { status: 'succeeded' }), weight: 300 },
        { job: jobUi(2, { done: 50, total: 100 }), weight: 100 }
      ])
    ).toBe(87);
    expect(combinedPercent([{ job: undefined, weight: 10 }, { job: jobUi(2, { status: 'succeeded' }), weight: 10 }])).toBe(50);
  });
});
