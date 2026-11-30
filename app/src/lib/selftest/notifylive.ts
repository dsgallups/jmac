// `notify-live` (attended, docs/ATTENDED_QUEUE.md): the one self-test that posts a real native
// notification. On FakeCore it installs a scripted game and checks that the notifier handed the
// "Ready to play" note to macOS (`delivered`). The first notification of an app makes macOS ask
// for permission, so it runs only in a window the user approved; the user confirms the banner.
import { commands, type SelftestConfig, type SelftestReport } from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { call } from '#lib/ipc.ts';
import { Checker, expectThat, waitFor, waitForAsync } from './checker.ts';
import type { Nav } from './index.ts';

export async function notifyLiveSuite(cfg: SelftestConfig, _nav: Nav): Promise<SelftestReport> {
  const c = new Checker({ budgetMs: 60_000 });
  await c.check('notification-delivered', async () => {
    expectThat(cfg.fakeCore, 'notify-live needs WINTOMAC_FAKE_CORE=1');
    void core.connect();
    await waitFor(() => core.status === 'ready', 8000, 'the core connection');
    const before = (await call(commands.selftestProbe())).notifications.length;
    const { job } = await call(commands.steamInstall(356670, {}));
    await waitFor(() => core.ui.jobs[job]?.status === 'succeeded', 10_000, `install job ${job}`);
    const p = await waitForAsync(
      async () => {
        const x = await call(commands.selftestProbe());
        return x.notifications.length > before ? x : null;
      },
      5000,
      'the notification'
    );
    const n = p.notifications.at(-1);
    expectThat(n?.status === 'delivered', `status ${n?.status}`);
    return `"${n.title}: ${n.body}" delivered; the user confirms the banner`;
  });
  return c.report('notify-live');
}
