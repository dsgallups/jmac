<!-- The app shell (ARCHITECTURE §16.1–16.4): sidebar + content under the overlay title bar, the
     root error boundary, the core connection, the app-event channel (deep links, native menu
     clicks, the quit's "Quitting: stopping Steam…" line), the toasts core events raise (a renderer
     fallback), ⌘. = Stop, and the self-test hook. -->
<script lang="ts">
  import '../app.css';
  import { onMount, untrack, type Snippet } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { commands } from '#lib/bindings.ts';
  import Sidebar from '#lib/components/Sidebar.svelte';
  import RootBoundary from '#lib/components/RootBoundary.svelte';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';
  import NoticeBar from '#lib/components/NoticeBar.svelte';
  import BoomProbe from '#lib/components/BoomProbe.svelte';
  import CloudAsk from '#lib/components/CloudAsk.svelte';
  import ConcurrencyAsk from '#lib/components/ConcurrencyAsk.svelte';
  import DownloadQr from '#lib/components/DownloadQr.svelte';
  import MoveSheet from '#lib/components/MoveSheet.svelte';
  import Toasts from '#lib/components/Toasts.svelte';
  import UpdateNotice from '#lib/components/UpdateNotice.svelte';
  import { appEvents } from '#lib/appevents.svelte.ts';
  import { core } from '#lib/core.svelte.ts';
  import { installGlobalErrorHandlers } from '#lib/boundary.svelte.ts';
  import { performMenu } from '#lib/menu.ts';
  import { move } from '#lib/move.svelte.ts';
  import { onboarding } from '#lib/onboarding.svelte.ts';
  import { activeJobs } from '#lib/reduce.ts';
  import { shell } from '#lib/shell.svelte.ts';
  import { maybeRunSelftest } from '#lib/selftest/index.ts';
  import { strings } from '#lib/strings/index.ts';
  import { toasts } from '#lib/toasts.svelte.ts';
  import { updates } from '#lib/update.svelte.ts';

  let { children }: { children: Snippet } = $props();

  const route = () => page.url.pathname;
  const nav = (url: string) => goto(url);
  let busy = $derived(activeJobs(core.ui).length);
  let setup = $derived(onboarding.artifacts !== null && !onboarding.engineReady);

  onMount(() => {
    const uninstall = installGlobalErrorHandlers(route);
    const offMenu = appEvents.onMenu((action) => void performMenu(action, { goto: nav, route }));
    // The core's "a newer wintomac exists" notice: fetch the release to show it (§24).
    const offNotice = core.onEvent((ev) => {
      if (ev.type === 'notice' && ev.code === 'updateAvailable' && !updates.release) void updates.check();
    });
    // A renderer fallback (and any later toast kind) shows over the content.
    const offToasts = core.onEvent((ev) => void toasts.take(ev, core.ui));
    void core.connect();
    void move.load();
    void appEvents.connect().catch(() => undefined);
    void maybeRunSelftest({ goto: nav });
    return () => {
      offToasts();
      offNotice();
      offMenu();
      uninstall();
    };
  });

  // macOS 26's Liquid Glass (§16.1): the chrome's own class, from the version the core reports.
  $effect(() => {
    const major = Number.parseInt(core.info?.macos ?? '', 10);
    document.documentElement.classList.toggle('liquid-glass', major >= 26);
  });

  // Whether setup is finished (the sidebar's "Get Started"), again after every artifact change.
  $effect(() => {
    void core.ui.artifactsRev;
    untrack(() => void onboarding.load());
  });

  // A deep link always lands on the confirmation screen first (§16.4).
  $effect(() => {
    if (appEvents.current && page.url.pathname !== '/confirm') void goto('/confirm');
  });

  /** Dismisses the i-th notice the bar shows (the bar hides an update notice the banner shows). */
  function dismissNotice(i: number) {
    const shown = core.ui.notices.filter((n) => n.code !== 'updateAvailable' || !updates.shown);
    const n = shown[i];
    const at = n ? core.ui.notices.indexOf(n) : -1;
    if (at >= 0) core.ui.notices.splice(at, 1);
  }

  // ⌘. = Stop (§16.1 "Keys"): the newest game that is still running.
  function onkeydown(e: KeyboardEvent) {
    if (!e.metaKey || e.key !== '.' || e.altKey || e.ctrlKey) return;
    const live = Object.values(core.ui.sessions).filter((s) => s.state.state !== 'exited' && s.state.state !== 'stopping');
    const last = live.at(-1);
    if (!last) return;
    e.preventDefault();
    void commands.sessionStop(last.id, 'graceful').then((r) => {
      if (r.status === 'error') shell.error = r.error;
    });
  }
</script>

<svelte:window {onkeydown} />

<RootBoundary info={core.info} {route}>
  <BoomProbe />
  <div class="shell">
    <Sidebar route={page.url.pathname} activeJobs={busy} fakeCore={core.info?.fakeCore ?? false} {setup} />
    <main class="content">
      <div class="toolbar-drag" data-tauri-drag-region></div>
      {#if !core.contractOk}
        <section class="blocking" role="alert" data-testid="contract-mismatch">
          <h1>{strings.contractMismatch.title}</h1>
          <p>{strings.contractMismatch.body}</p>
        </section>
      {:else}
        {#if core.status === 'failed' && core.error}
          <div class="banner">
            <ErrorNotice error={core.error} info={core.info} route={page.url.pathname} onretry={() => core.reconnect()} />
          </div>
        {/if}
        {#if shell.error}
          <div class="banner" data-testid="shell-error">
            <ErrorNotice error={shell.error} info={core.info} route={page.url.pathname} />
          </div>
        {/if}
        {#if appEvents.quitting === 'steam'}
          <p class="banner message" role="status" data-testid="quitting">{strings.app.quittingSteam}</p>
        {/if}
        {#if shell.message}
          <p class="banner message" role="status" data-testid="shell-message">{shell.message}</p>
        {/if}
        {#if move.prompt}
          <div class="banner"><MoveSheet prompt={move.prompt} route={page.url.pathname} /></div>
        {/if}
        {#if updates.shown}
          <div class="banner">
            <UpdateNotice release={updates.shown} onopen={() => void updates.open()} onlater={() => updates.later()} />
          </div>
        {/if}
        <NoticeBar notices={core.ui.notices.filter((n) => n.code !== 'updateAvailable' || !updates.shown)} ondismiss={(i) => dismissNotice(i)} />
        {@render children()}
        <CloudAsk />
        <ConcurrencyAsk />
        <DownloadQr />
        <Toasts />
      {/if}
    </main>
  </div>
</RootBoundary>

<style>
  .shell {
    display: grid;
    grid-template-columns: 210px 1fr;
    height: 100vh;
  }
  .content {
    position: relative;
    background: var(--content-bg);
    overflow: auto;
  }
  .toolbar-drag {
    position: absolute;
    inset: 0 0 auto 0;
    height: 28px;
  }
  .banner {
    padding: 3.25rem 1.5rem 0;
  }
  .message {
    margin: 0;
    color: var(--text-2);
  }
  .blocking {
    max-width: 30rem;
    margin: 20vh auto 0;
    text-align: center;
  }
</style>
