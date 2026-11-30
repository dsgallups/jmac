// `smoke`: works on the real Core and on FakeCore. The app starts, the core answers with the
// expected contract, the event bus subscribes, and errors arrive typed (on the M0 Core a stubbed
// command reports `notImplemented`).
import { CONTRACT_VERSION, commands, type SelftestConfig, type SelftestReport } from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { CommandError, call } from '#lib/ipc.ts';
import { Checker, expectThat, waitFor } from './checker.ts';
import type { Nav } from './index.ts';

export async function smokeSuite(cfg: SelftestConfig, _nav: Nav): Promise<SelftestReport> {
  const c = new Checker();
  await c.check('core-connected', async () => {
    void core.connect();
    await waitFor(() => core.status === 'ready' || core.status === 'failed', 8000, 'the core connection');
    expectThat(core.status === 'ready', `connect failed: ${core.error?.kind}: ${core.error?.message}`);
    return `snapshot with ${core.ui.jobOrder.length} jobs`;
  });
  await c.check('contract-version', async () => {
    const info = core.info;
    expectThat(info, 'no app_info');
    expectThat(info.contractVersion === CONTRACT_VERSION, `core ${info.contractVersion} != ui ${CONTRACT_VERSION}`);
    expectThat(info.fakeCore === cfg.fakeCore, `fakeCore ${info.fakeCore}, expected ${cfg.fakeCore}`);
    return `contract ${info.contractVersion}, ${info.build}, data ${info.dataKind}`;
  });
  await c.check('typed-errors', async () => {
    try {
      const page = await call(commands.gamesList({ search: null, filters: [], offset: 0, limit: 0 }));
      expectThat(cfg.fakeCore, 'games_list answered on the real M0 core');
      return `${page.total} games`;
    } catch (e) {
      expectThat(e instanceof CommandError, `not a CommandError: ${String(e)}`);
      expectThat(!cfg.fakeCore && e.error.notImplemented, `unexpected ${e.error.kind}: ${e.error.message}`);
      return `games_list: notImplemented (${e.error.kind})`;
    }
  });
  return c.report('smoke');
}
