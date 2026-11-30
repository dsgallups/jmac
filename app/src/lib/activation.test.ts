// The bounded "check again" watch behind Install Rosetta (WP-4.5.2, G5): on activation, a short
// poll after macOS was asked, never two checks at once, and an end (a pass, the time bound or
// the remover).
import { afterEach, describe, expect, it, vi } from 'vitest';
import { RECHECK_FOR_MS, RECHECK_POLL_FOR_MS, RECHECK_POLL_MS, recheckUntil } from './activation.ts';

afterEach(() => {
  vi.useRealTimers();
});

const flush = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

describe('recheckUntil', () => {
  it('checks on activation and on a short poll, until it passes', async () => {
    vi.useFakeTimers();
    let pass = false;
    const check = vi.fn(async () => pass);
    const stop = recheckUntil(check);
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(check).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(RECHECK_POLL_MS);
    expect(check).toHaveBeenCalledTimes(2);
    pass = true;
    await vi.advanceTimersByTimeAsync(RECHECK_POLL_MS);
    expect(check).toHaveBeenCalledTimes(3);
    // Passed: nothing more, by poll or activation.
    await vi.advanceTimersByTimeAsync(RECHECK_POLL_MS * 3);
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(check).toHaveBeenCalledTimes(3);
    stop();
  });

  it('polls only for a few minutes, ends at its time bound, and never runs two checks at once', async () => {
    vi.useFakeTimers();
    let release: () => void = () => {};
    const check = vi.fn(
      () =>
        new Promise<boolean>((r) => {
          release = () => r(false);
        })
    );
    recheckUntil(check);
    window.dispatchEvent(new Event('focus'));
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(check).toHaveBeenCalledTimes(1);
    release();
    await flush();
    // The poll stops after RECHECK_POLL_FOR_MS.
    check.mockImplementation(async () => false);
    await vi.advanceTimersByTimeAsync(RECHECK_POLL_FOR_MS);
    const polled = check.mock.calls.length;
    expect(polled).toBeGreaterThan(1);
    await vi.advanceTimersByTimeAsync(RECHECK_POLL_MS * 3);
    expect(check.mock.calls.length).toBe(polled);
    // Activation still checks until the time bound, then nothing does.
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(check.mock.calls.length).toBe(polled + 1);
    await vi.advanceTimersByTimeAsync(RECHECK_FOR_MS);
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(check.mock.calls.length).toBe(polled + 1);
  });

  it('without a poll it waits for activation; the remover ends it', async () => {
    vi.useFakeTimers();
    const check = vi.fn(async () => false);
    const stop = recheckUntil(check, { pollMs: 0 });
    await vi.advanceTimersByTimeAsync(RECHECK_POLL_MS * 5);
    expect(check).not.toHaveBeenCalled();
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(check).toHaveBeenCalledTimes(1);
    stop();
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(check).toHaveBeenCalledTimes(1);
  });
});
