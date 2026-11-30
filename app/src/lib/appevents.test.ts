import { afterEach, expect, it } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { Channel } from '@tauri-apps/api/core';
import type { AppEvent, MenuAction } from '#lib/bindings.ts';
import { AppEventStore } from './appevents.svelte.ts';
import { rustSend, tick } from './testing.ts';

afterEach(() => clearMocks());

function connectWith(pending: unknown[] = []): { channel: () => Channel<AppEvent> } {
  let ch: Channel<AppEvent> | null = null;
  mockIPC((cmd, args) => {
    if (cmd !== 'app_subscribe') throw new Error(`unexpected ${cmd}`);
    ch = (args as { onEvent: Channel<AppEvent> }).onEvent;
    return { pendingDeepLinks: pending };
  });
  return { channel: () => ch as unknown as Channel<AppEvent> };
}

it('queues links from the snapshot and the channel, in order', async () => {
  const m = connectWith([{ action: 'launch', target: 'steam:1' }]);
  const s = new AppEventStore();
  await s.connect();
  expect(s.current).toEqual({ action: 'launch', target: 'steam:1' });
  rustSend<AppEvent>(m.channel(), 0, { kind: 'deepLink', link: { action: 'repairExport', target: 'io.x' } });
  await tick();
  expect(s.pending).toHaveLength(2);
  s.done();
  expect(s.current).toEqual({ action: 'repairExport', target: 'io.x' });
  s.done();
  expect(s.current).toBeNull();
});

it('hands menu clicks to the handler in channel order, even when delivered out of order', async () => {
  const m = connectWith();
  const s = new AppEventStore();
  await s.connect();
  const got: MenuAction[] = [];
  const off = s.onMenu((a) => got.push(a));
  rustSend<AppEvent>(m.channel(), 1, { kind: 'menu', action: 'find' });
  rustSend<AppEvent>(m.channel(), 0, { kind: 'menu', action: 'settings' });
  rustSend<AppEvent>(m.channel(), 2, { kind: 'deepLink', link: { action: 'launch', target: 'steam:2' } });
  await tick();
  expect(got).toEqual(['settings', 'find']);
  expect(s.menuSeen).toEqual(['settings', 'find']);
  expect(s.current?.target).toBe('steam:2');
  off();
  rustSend<AppEvent>(m.channel(), 3, { kind: 'menu', action: 'refresh' });
  await tick();
  expect(got).toEqual(['settings', 'find']);
  expect(s.menuSeen.at(-1)).toBe('refresh');
});

it('survives a throwing menu handler', async () => {
  const m = connectWith();
  const s = new AppEventStore();
  await s.connect();
  s.onMenu(() => {
    throw new Error('boom');
  });
  const err = console.error;
  console.error = () => undefined;
  try {
    rustSend<AppEvent>(m.channel(), 0, { kind: 'menu', action: 'addGame' });
    await tick();
  } finally {
    console.error = err;
  }
  expect(s.menuSeen).toEqual(['addGame']);
});

it('keeps what the quit waits for (decision 25 (b)), which the layout shows', async () => {
  const m = connectWith();
  const s = new AppEventStore();
  await s.connect();
  expect(s.quitting).toBeNull();
  rustSend<AppEvent>(m.channel(), 0, { kind: 'quitting', step: 'steam' });
  await tick();
  expect(s.quitting).toBe('steam');
  expect(s.menuSeen).toEqual([]);
  expect(s.current).toBeNull();
});
