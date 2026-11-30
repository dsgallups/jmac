// UI self-tests inside the real WKWebView (ARCHITECTURE §16.3, S05 §3). With
// `WINTOMAC_SELFTEST=<suite>` the app hands the suite name to the page, the page runs it and sends
// the report back; Rust prints `SELFTEST {json}` and exits 0/1.
import { commands, type SelftestConfig, type SelftestReport } from '#lib/bindings.ts';
import { Checker } from './checker.ts';
import { smokeSuite } from './smoke.ts';
import { smokeRealSuite } from './smokereal.ts';
import { notifyLiveSuite } from './notifylive.ts';
import { m4Suite } from './m4.ts';
import { sliceSuite } from './slice.ts';
import { uiSuite } from './ui.ts';

export type Nav = { goto: (url: string) => Promise<void> };

/**
 * Suites by name: `ui` (M0/M1, FakeCore), `smoke` (any core), `ui-slice` (M3, FakeCore),
 * `smoke-real` (M3, the real core: local games only, no account action, no Wine), `notify-live`
 * (attended: posts one real notification), `ui-m4` (M4, FakeCore's `m4` and `m4-readonly` worlds).
 */
export const SUITES: Record<string, (cfg: SelftestConfig, nav: Nav) => Promise<SelftestReport>> = {
  ui: uiSuite,
  smoke: smokeSuite,
  'ui-slice': sliceSuite,
  'smoke-real': smokeRealSuite,
  'notify-live': notifyLiveSuite,
  'ui-m4': m4Suite
};

let started = false;

/** Runs the requested suite once, if the app was started with `WINTOMAC_SELFTEST`. */
export async function maybeRunSelftest(nav: Nav): Promise<void> {
  if (started) return;
  const cfg = await commands.selftestConfig().catch(() => null);
  if (!cfg || cfg.status !== 'ok' || !cfg.data) return;
  started = true;
  let report: SelftestReport;
  const suite = SUITES[cfg.data.suite];
  if (!suite) {
    const c = new Checker();
    await c.check('known-suite', async () => {
      throw new Error(`unknown suite "${cfg.data?.suite}" (known: ${Object.keys(SUITES).join(', ')})`);
    });
    report = c.report(cfg.data.suite);
  } else {
    try {
      report = await suite(cfg.data, nav);
    } catch (e) {
      report = { suite: cfg.data.suite, ok: false, checks: [], notes: [`suite threw: ${String(e)}`] };
    }
  }
  await commands.selftestReport(report);
}
