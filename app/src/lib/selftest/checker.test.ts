import { describe, expect, it } from 'vitest';
import { Checker, expectThat, waitFor, waitForAsync } from './checker.ts';

describe('Checker', () => {
  it('records passes, failures and timeouts without throwing', async () => {
    const c = new Checker();
    expect(await c.check('pass', async () => 'fine')).toBe(true);
    expect(
      await c.check('fail', async () => {
        expectThat(false, 'nope');
        return '';
      })
    ).toBe(false);
    expect(await c.check('slow', () => new Promise<string>(() => undefined), 30)).toBe(false);
    const r = c.report('ui');
    expect(r.ok).toBe(false);
    expect(r.checks.map((x) => [x.name, x.ok, x.detail])).toEqual([
      ['pass', true, 'fine'],
      ['fail', false, 'nope'],
      ['slow', false, 'slow did not finish within 30 ms']
    ]);
  });

  it('an empty report never passes', () => {
    expect(new Checker().report('ui').ok).toBe(false);
  });

  it('waitFor resolves or times out', async () => {
    let n = 0;
    await expect(waitFor(() => ++n > 2 && n, 1000, 'n')).resolves.toBe(3);
    await expect(waitFor(() => false, 30, 'never')).rejects.toThrow('waiting for never');
  });

  it('waitForAsync awaits each answer', async () => {
    let n = 0;
    await expect(waitForAsync(async () => ++n > 2 && n, 1000, 'n')).resolves.toBe(3);
    await expect(waitForAsync(async () => false, 30, 'never')).rejects.toThrow('waiting for never');
  });

  it('a suite budget caps each check and skips the rest once spent', async () => {
    const c = new Checker({ budgetMs: 40 });
    expect(await c.check('hangs', () => new Promise<string>(() => undefined), 10_000)).toBe(false);
    expect(c.remaining()).toBe(0);
    expect(await c.check('later', async () => 'never runs')).toBe(false);
    expect(c.checks.map((x) => [x.name, x.detail])).toEqual([
      ['hangs', 'hangs did not finish within 40 ms'],
      ['later', 'skipped: the suite ran out of time']
    ]);
    expect(new Checker().remaining()).toBe(Infinity);
  });
});

describe('suites', () => {
  it('serves the M3 and M4 suites, each within its watchdog', async () => {
    const { SUITES } = await import('./index.ts');
    const { SLICE_BUDGET_MS } = await import('./slice.ts');
    const { SMOKE_REAL_BUDGET_MS } = await import('./smokereal.ts');
    const { M4_BUDGET_MS } = await import('./m4.ts');
    expect(Object.keys(SUITES).sort()).toEqual(['notify-live', 'smoke', 'smoke-real', 'ui', 'ui-m4', 'ui-slice']);
    // app/src-tauri/src/selftest.rs WATCHDOG_SLICE is 105 s (ui-m4 too); the gates' alarm is 120 s.
    expect(SLICE_BUDGET_MS).toBeLessThan(105_000);
    expect(SMOKE_REAL_BUDGET_MS).toBeLessThan(105_000);
    expect(M4_BUDGET_MS).toBeLessThan(105_000);
  });

  it('ui-m4 refuses a real core and starts nothing', async () => {
    // A real core that connects: the suite must stop at its guard, before any Play (real Wine).
    const { clearMocks, mockIPC } = await import('@tauri-apps/api/mocks');
    const { appInfo, snapshot } = await import('#lib/testing.ts');
    const seen: string[] = [];
    mockIPC((cmd) => {
      seen.push(cmd);
      if (cmd === 'app_info') return appInfo({ fakeCore: false, dataKind: 'dev' });
      if (cmd === 'subscribe') return snapshot();
      throw new Error(`unexpected ${cmd}`);
    });
    try {
      const { m4Suite } = await import('./m4.ts');
      const r = await m4Suite({ suite: 'ui-m4', fakeCore: false }, { goto: async () => undefined });
      expect(r.ok).toBe(false);
      expect(r.suite).toBe('ui-m4');
      expect(r.checks).toHaveLength(1);
      expect(r.checks[0]?.detail).toContain('WINTOMAC_FAKE_CORE=1');
      expect(seen).toEqual(['app_info', 'subscribe']);
    } finally {
      clearMocks();
    }
  });

  it('smoke-real refuses FakeCore and starts nothing', async () => {
    const { smokeRealSuite } = await import('./smokereal.ts');
    const { warmer } = await import('#lib/warm.ts');
    warmer.enabled = true;
    const r = await smokeRealSuite({ suite: 'smoke-real', fakeCore: true }, { goto: async () => undefined });
    expect(r.ok).toBe(false);
    expect(r.checks[0]?.detail).toContain('real core');
    expect(warmer.enabled).toBe(false);
    warmer.enabled = true;
  });
});
