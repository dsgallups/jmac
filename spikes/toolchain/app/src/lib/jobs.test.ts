import { afterEach, describe, expect, it } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { Channel } from '@tauri-apps/api/core';
import type { CoreEvent } from './bindings';
import { applyEvent, jobs, startJob } from './jobs.svelte';

// Deliver a message the way Rust's Channel::send does: runCallback(channelId, { index, message }).
function rustSend(ch: Channel<CoreEvent>, index: number, message: CoreEvent) {
  (window as any).__TAURI_INTERNALS__.runCallback(ch.id, { index, message });
}

afterEach(() => {
  clearMocks();
  for (const k of Object.keys(jobs)) delete jobs[Number(k)];
});

describe('job store', () => {
  it('reduces core events', () => {
    applyEvent({ type: 'job', kind: 'started', job: 1, label: 'x', total: 4 });
    applyEvent({ type: 'job', kind: 'progress', job: 1, done: 2, total: 4, message: 'half' });
    expect(jobs[1]).toMatchObject({ done: 2, total: 4, status: 'running', events: 2 });
    applyEvent({ type: 'job', kind: 'finished', job: 1, elapsedMs: 10 });
    expect(jobs[1].status).toBe('finished');
  });

  it('streams progress from start_fake_job over a Channel, in order', async () => {
    let calls = 0;
    mockIPC((cmd, args) => {
      if (cmd !== 'start_fake_job') throw new Error(`unexpected ${cmd}`);
      calls++;
      const a = args as { spec: { steps: number; stepMs: number }; onEvent: Channel<CoreEvent> };
      expect(a.spec).toMatchObject({ steps: 3, stepMs: 5 });
      const ch = a.onEvent;
      // Out-of-order delivery must be re-ordered by the Channel's index.
      setTimeout(() => {
        rustSend(ch, 0, { type: 'job', kind: 'started', job: 9, label: 't', total: 3 });
        rustSend(ch, 2, { type: 'job', kind: 'progress', job: 9, done: 3, total: 3, message: 'm3' });
        rustSend(ch, 1, { type: 'job', kind: 'progress', job: 9, done: 1, total: 3, message: 'm1' });
        rustSend(ch, 3, { type: 'job', kind: 'finished', job: 9, elapsedMs: 15 });
      }, 0);
      return 9;
    });
    const id = await startJob({ label: 't', steps: 3, stepMs: 5, failAt: null });
    expect(id).toBe(9);
    expect(calls).toBe(1);
    await new Promise((r) => setTimeout(r, 10));
    expect(jobs[9]).toMatchObject({ done: 3, status: 'finished', events: 4, message: 'done in 15 ms' });
  });

  it('surfaces the typed IpcError', async () => {
    mockIPC(() => {
      throw { kind: 'invalidInput', message: 'steps must be > 0' };
    });
    await expect(startJob({ label: 't', steps: 0, stepMs: 1, failAt: null })).rejects.toThrow(
      'invalidInput: steps must be > 0'
    );
  });
});
