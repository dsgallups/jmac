import { describe, expect, it } from 'vitest';
import { CommandError, call, normalizeError } from './ipc.ts';

describe('normalizeError', () => {
  it('keeps a command error', () => {
    const e = normalizeError({ kind: 'notFound', message: 'gone', detail: 'd', space: null, notImplemented: false });
    expect(e).toEqual({ kind: 'notFound', message: 'gone', detail: 'd', space: null, notImplemented: false });
  });

  it('fills missing fields and refuses unknown kinds', () => {
    expect(normalizeError({ kind: 'weird', message: 'x' })).toMatchObject({ kind: 'internal', detail: null, notImplemented: false });
    expect(normalizeError({ kind: 'unsupported', message: 'stub', notImplemented: true }).notImplemented).toBe(true);
  });

  it('maps Tauri framework strings', () => {
    expect(normalizeError('invalid args `id` for command `game_get`: bad id').kind).toBe('invalidInput');
    expect(normalizeError('command foo not found').kind).toBe('internal');
  });

  it('maps thrown Errors with their stack', () => {
    const e = normalizeError(new TypeError('boom'));
    expect(e.kind).toBe('internal');
    expect(e.message).toBe('boom');
    expect(e.detail).toContain('TypeError');
  });
});

describe('call', () => {
  it('returns data or throws a CommandError', async () => {
    await expect(call(Promise.resolve({ status: 'ok' as const, data: 5 }))).resolves.toBe(5);
    const err = { kind: 'busy' as const, message: 'b', detail: null, space: null, notImplemented: false };
    await expect(call(Promise.resolve({ status: 'error' as const, error: err }))).rejects.toBeInstanceOf(CommandError);
    await expect(call(Promise.reject(new Error('js')))).rejects.toMatchObject({ error: { kind: 'internal', message: 'js' } });
  });
});
