import { afterEach, describe, expect, it } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { Channel } from '@tauri-apps/api/core';
import type { CoreEvent } from '#lib/bindings.ts';
import { CoreStore } from './core.svelte.ts';
import { appInfo, rustSend, snapshot, tick } from './testing.ts';

afterEach(() => clearMocks());

describe('CoreStore', () => {
  it('subscribes, applies the snapshot, then events in channel order', async () => {
    let channel: Channel<CoreEvent> | null = null;
    mockIPC((cmd, args) => {
      if (cmd === 'app_info') return appInfo();
      if (cmd === 'subscribe') {
        channel = (args as { onEvent: Channel<CoreEvent> }).onEvent;
        return snapshot({
          jobs: [{ id: 3, kind: 'scanGame', label: 'Scanning', title: 'Scanning', state: { state: 'queued' } }]
        });
      }
      throw new Error(`unexpected ${cmd}`);
    });
    const core = new CoreStore();
    await core.connect();
    expect(core.status).toBe('ready');
    expect(core.contractOk).toBe(true);
    expect(core.ui.jobs[3]?.status).toBe('queued');
    const ch = channel as unknown as Channel<CoreEvent>;
    // Out of order on the wire; the Channel re-orders by index.
    rustSend<CoreEvent>(ch, 0, { type: 'job', kind: 'started', job: 3, jobKind: 'scanGame', label: 'Scanning', title: 'Scanning' });
    rustSend<CoreEvent>(ch, 2, { type: 'job', kind: 'finished', job: 3, elapsed: 9 });
    rustSend<CoreEvent>(ch, 1, { type: 'job', kind: 'progress', job: 3, done: 1, total: 2, unit: 'bytes', phase: 'pe' });
    await tick();
    expect(core.ui.jobs[3]).toMatchObject({ status: 'succeeded', done: 2, total: 2, elapsedMs: 9 });
    expect(core.ui.events).toBe(3);
  });

  it('replays events that arrive before the snapshot', async () => {
    mockIPC((cmd, args) => {
      if (cmd === 'app_info') return appInfo();
      if (cmd === 'subscribe') {
        const ch = (args as { onEvent: Channel<CoreEvent> }).onEvent;
        rustSend<CoreEvent>(ch, 0, { type: 'library', kind: 'changed', ids: [] });
        rustSend<CoreEvent>(ch, 1, { type: 'job', kind: 'started', job: 5, jobKind: 'export', label: 'Exporting', title: 'Exporting' });
        return snapshot();
      }
      throw new Error(`unexpected ${cmd}`);
    });
    const core = new CoreStore();
    const seen: string[] = [];
    core.onEvent((ev) => seen.push(ev.type));
    await core.connect();
    expect(core.ui.libraryRev).toBe(1);
    expect(core.ui.jobs[5]?.label).toBe('Exporting');
    expect(seen).toEqual(['library', 'job']);
  });

  it('flags a contract mismatch', async () => {
    mockIPC((cmd) => {
      if (cmd === 'app_info') return appInfo({ contractVersion: 999 });
      if (cmd === 'subscribe') return snapshot({ contractVersion: 999 });
      throw new Error(`unexpected ${cmd}`);
    });
    const core = new CoreStore();
    await core.connect();
    expect(core.contractOk).toBe(false);
  });

  it('reports a failed connection with a typed error and can reconnect', async () => {
    let fail = true;
    mockIPC((cmd) => {
      if (cmd === 'app_info') {
        if (fail) throw { kind: 'internal', message: 'core down', detail: null, space: null, notImplemented: false };
        return appInfo();
      }
      if (cmd === 'subscribe') return snapshot();
      throw new Error(`unexpected ${cmd}`);
    });
    const core = new CoreStore();
    await core.connect();
    expect(core.status).toBe('failed');
    expect(core.error).toMatchObject({ kind: 'internal', message: 'core down' });
    fail = false;
    await core.reconnect();
    expect(core.status).toBe('ready');
    expect(core.error).toBeNull();
  });
});

describe('CoreStore: out-of-order channel delivery', () => {
  function connected(): { core: CoreStore; ch: () => Channel<CoreEvent>; ready: Promise<void> } {
    let channel: Channel<CoreEvent> | null = null;
    mockIPC((cmd, args) => {
      if (cmd === 'app_info') return appInfo();
      if (cmd === 'subscribe') {
        channel = (args as { onEvent: Channel<CoreEvent> }).onEvent;
        return snapshot();
      }
      throw new Error(`unexpected ${cmd}`);
    });
    const core = new CoreStore();
    return { core, ch: () => channel as unknown as Channel<CoreEvent>, ready: core.connect() };
  }

  it('applies interleaved jobs in index order whatever the arrival order', async () => {
    const { core, ch, ready } = connected();
    await ready;
    const seen: string[] = [];
    core.onEvent((ev) => seen.push(ev.type === 'job' ? `${ev.job}:${ev.kind}` : ev.type));
    const evs: CoreEvent[] = [
      { type: 'job', kind: 'started', job: 1, jobKind: 'installArtifact', label: 'A', title: 'A' },
      { type: 'job', kind: 'started', job: 2, jobKind: 'steamInstall', label: 'B', title: 'B' },
      { type: 'job', kind: 'progress', job: 1, done: 50, total: 100, unit: 'bytes', phase: 'fetch' },
      { type: 'job', kind: 'failed', job: 2, error: { kind: 'network', message: 'x', detail: null, space: null }, retryable: true },
      { type: 'job', kind: 'finished', job: 1, elapsed: 3 }
    ];
    for (const i of [3, 0, 4, 2, 1]) rustSend<CoreEvent>(ch(), i, evs[i]!);
    await tick();
    expect(seen).toEqual(['1:started', '2:started', '1:progress', '2:failed', '1:finished']);
    expect(core.ui.jobs[1]).toMatchObject({ status: 'succeeded', done: 100 });
    expect(core.ui.jobs[2]).toMatchObject({ status: 'failed', retryable: true });
    expect(core.ui.jobOrder).toEqual([1, 2]);
  });

  it('holds later events until the missing one arrives', async () => {
    const { core, ch, ready } = connected();
    await ready;
    rustSend<CoreEvent>(ch(), 1, { type: 'job', kind: 'finished', job: 7, elapsed: 1 });
    rustSend<CoreEvent>(ch(), 2, { type: 'library', kind: 'changed', ids: [] });
    await tick();
    expect(core.ui.events).toBe(0);
    expect(core.ui.jobs[7]).toBeUndefined();
    rustSend<CoreEvent>(ch(), 0, { type: 'job', kind: 'started', job: 7, jobKind: 'scanGame', label: 'Scan', title: 'Scan' });
    await tick();
    expect(core.ui.events).toBe(3);
    expect(core.ui.jobs[7]).toMatchObject({ status: 'succeeded', label: 'Scan' });
    expect(core.ui.libraryRev).toBe(1);
  });

  it('replays out-of-order events that raced the snapshot on top of it', async () => {
    mockIPC((cmd, args) => {
      if (cmd === 'app_info') return appInfo();
      if (cmd === 'subscribe') {
        const ch = (args as { onEvent: Channel<CoreEvent> }).onEvent;
        rustSend<CoreEvent>(ch, 1, { type: 'job', kind: 'finished', job: 3, elapsed: 2 });
        rustSend<CoreEvent>(ch, 0, { type: 'job', kind: 'progress', job: 3, done: 9, total: 10, unit: 'bytes', phase: 'x' });
        return snapshot({
          jobs: [{ id: 3, kind: 'export', label: 'Exporting', title: 'Exporting', state: { state: 'running', step: 1, of: 1, progress: { done: 1, total: 10, unit: 'items', phase: 'x' } } }]
        });
      }
      throw new Error(`unexpected ${cmd}`);
    });
    const core = new CoreStore();
    await core.connect();
    expect(core.ui.jobs[3]).toMatchObject({ status: 'succeeded', done: 10, label: 'Exporting', unit: 'items' });
    expect(core.ui.events).toBe(2);
  });

  it('a re-subscribe after a reload starts from the new snapshot', async () => {
    let n = 0;
    mockIPC((cmd) => {
      if (cmd === 'app_info') return appInfo();
      if (cmd === 'subscribe') {
        n += 1;
        return n === 1
          ? snapshot({ jobs: [{ id: 1, kind: 'scanGame', label: 'a', title: 'a', state: { state: 'queued' } }] })
          : snapshot({ jobs: [{ id: 1, kind: 'scanGame', label: 'a', title: 'a', state: { state: 'succeeded' } }] });
      }
      throw new Error(`unexpected ${cmd}`);
    });
    const core = new CoreStore();
    await core.connect();
    expect(core.ui.jobs[1]?.status).toBe('queued');
    await core.reconnect();
    expect(core.ui.jobs[1]?.status).toBe('succeeded');
    expect(n).toBe(2);
  });
});
