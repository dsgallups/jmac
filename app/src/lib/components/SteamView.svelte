<!-- `/steam` (ARCHITECTURE §16.2): the QR panel (the code rotates; a countdown, then "Get a New
     Code"), the signed-in identity, the Windows Steam app's state with Show Steam Window, Stop,
     Repair and Rebuild…, the downloader, the library folders with "Add Existing Steam Library…", and
     Sign Out with how to revoke the device (§12.2 step 13). jmac never asks for a Steam password
     (§12.1): the QR is scanned with the Steam app, and Valve's own window handles the client login.
     Destructive actions confirm with a native alert (§16.1). -->
<script lang="ts">
  import { onMount } from 'svelte';
  import {
    commands,
    type AppInfo,
    type IpcError,
    type JobId,
    type LibraryFolderView,
    type SteamStatus
  } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { jobOrigins } from '#lib/joborigins.svelte.ts';
  import { isActive } from '#lib/reduce.ts';
  import { shell } from '#lib/shell.svelte.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';
  import QrCode from './QrCode.svelte';

  let { route = '', info = null }: { route?: string; info?: AppInfo | null } = $props();

  const t = strings.steam;
  let status = $state<SteamStatus | null>(null);
  let folders = $state<LibraryFolderView[] | null>(null);
  let error = $state<IpcError | null>(null);
  let note = $state<string | null>(null);
  let removeClient = $state(false);
  let repairJob = $state<JobId | null>(null);
  /** The QR code shown, its lifetime, and when it arrived (it rotates: a new one resets this). */
  let qr = $state<{ svg: string; expiresInS: number; since: number } | null>(null);
  let now = $state(Date.now());
  let signingIn = $state(false);

  let signedIn = $derived(status?.signedIn ?? false);
  let client = $derived(status?.clientState ?? 'absent');
  let repair = $derived(repairJob !== null ? core.ui.jobs[repairJob] : undefined);
  let left = $derived(qr ? Math.max(0, Math.ceil(qr.expiresInS - Math.max(0, now - qr.since) / 1000)) : 0);

  async function refresh() {
    try {
      const s = await call(commands.steamStatus());
      status = { ...s, apps: [...s.apps] };
      // The core's answer is the truth: the store follows it (some changes raise no event). Its
      // own copy, so the reducer's updates and this page's never share an object.
      core.ui.steam = { ...s, apps: [...s.apps] };
    } catch (e) {
      error = normalizeError(e);
    }
    const f = await commands.libraryFoldersList().catch(() => null);
    folders = f && f.status === 'ok' ? f.data : null;
  }

  // The core's Steam events (sign-in, client state, QR rotation) and the repair job's end.
  $effect(() => {
    const s = core.ui.steam;
    if (s && status && (s.signedIn !== status.signedIn || s.persona !== status.persona || s.clientState !== status.clientState)) {
      status = { ...status, signedIn: s.signedIn, persona: s.persona, clientState: s.clientState };
    }
  });
  $effect(() => {
    const q = core.ui.qr;
    if (q && (!qr || q.svg !== qr.svg)) qr = { svg: q.svg, expiresInS: q.expiresInS, since: Date.now() };
    if (!q && (signedIn || core.ui.signInError)) {
      qr = null;
      signingIn = false;
    }
  });
  $effect(() => {
    if (repair && !isActive(repair)) void refresh();
  });

  onMount(() => {
    void refresh();
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  async function act(f: () => Promise<void>, reload = true) {
    error = null;
    note = null;
    try {
      await f();
    } catch (e) {
      error = normalizeError(e);
    }
    if (reload) await refresh();
  }

  const signIn = () =>
    act(async () => {
      signingIn = true;
      const c = await call(commands.steamSigninBegin());
      qr = { svg: c.svg, expiresInS: c.expiresInS, since: Date.now() };
    }, false);

  const cancelSignIn = () =>
    act(async () => {
      signingIn = false;
      qr = null;
      await call(commands.steamSigninCancel());
    }, false);

  const signOut = () =>
    act(async () => {
      const ok = await call(
        commands.confirmDestructive({ title: t.signOutTitle, message: `${t.signOutBody} ${t.revoke}`, confirm: t.signOutConfirm })
      );
      if (!ok) return;
      await call(commands.steamSignout(removeClient));
      qr = null;
      signingIn = false;
    });

  const refreshLibrary = () =>
    act(async () => {
      const { job } = await call(commands.steamLibraryRefresh());
      jobOrigins.record(job, { kind: 'steamLibraryRefresh' });
      shell.libraryRefresh += 1;
    }, false);

  const showClient = () => act(async () => call(commands.steamClientShow()).then(() => undefined));
  const stopClient = () => act(async () => call(commands.steamClientStop()).then(() => undefined));

  const repairClient = (rebuild: boolean) =>
    act(async () => {
      if (rebuild) {
        const ok = await call(
          commands.confirmDestructive({ title: t.client.rebuildTitle, message: t.client.rebuildBody, confirm: t.client.rebuildConfirm })
        );
        if (!ok) return;
      }
      const { job } = await call(commands.steamClientRepair(rebuild));
      jobOrigins.record(job, { kind: 'steamClientRepair', rebuild });
      repairJob = job;
    }, false);

  const addLibrary = () =>
    act(async () => {
      const path = await call(commands.pickPath('folder'));
      if (!path) return;
      const { job } = await call(commands.steamAdopt(path));
      jobOrigins.record(job, { kind: 'steamAdopt' });
      note = strings.game.started;
    });

  const removeFolder = (f: LibraryFolderView) =>
    act(async () => {
      const ok = await call(
        commands.confirmDestructive({
          title: t.folders.removeTitle,
          message: fmt(t.folders.removeBody, { name: f.display }),
          confirm: t.folders.removeConfirm
        })
      );
      if (!ok) return;
      await call(commands.libraryFolderRemove(f.id));
    });
</script>

<section class="page steam" data-testid="page-steam">
  <h1>{t.title}</h1>
  <p class="intro">{t.intro}</p>
  {#if error}<ErrorNotice {error} {info} {route} onretry={refresh} />{/if}
  {#if core.ui.signInError && !signedIn}<p class="hint" role="alert" data-testid="signin-failed">{core.ui.signInError}</p>{/if}
  {#if note}<p class="hint" role="status" data-testid="steam-note">{note}</p>{/if}

  {#if status}
    <div class="card account" data-testid="steam-account" data-signed-in={signedIn}>
      {#if signedIn}
        <div class="row">
          <strong class="grow" data-testid="steam-persona">{fmt(t.signedIn, { persona: status.persona ?? '' })}</strong>
          <button data-testid="steam-refresh" onclick={refreshLibrary}>{t.refresh}</button>
        </div>
        <div class="row signout">
          <label class="row grow">
            <input type="checkbox" data-testid="steam-remove-client" bind:checked={removeClient} />
            <span>{t.removeClient}</span>
          </label>
          <button data-testid="steam-signout" onclick={signOut}>{t.signOut}</button>
        </div>
        <p class="hint">{t.revoke}</p>
      {:else if qr && signingIn}
        <div class="qr-panel" data-testid="qr-panel" data-left={left}>
          <QrCode svg={qr.svg} label={t.scan} />
          <div class="qr-text">
            <p>{t.scan}</p>
            {#if left > 0}
              <p class="hint" data-testid="qr-countdown">{fmt(t.expires, { s: left })}</p>
            {:else}
              <p class="warn" data-testid="qr-expired">{t.expired}</p>
              <button class="primary" data-testid="qr-new" onclick={signIn}>{t.newCode}</button>
            {/if}
            <button data-testid="qr-cancel" onclick={cancelSignIn}>{t.cancel}</button>
          </div>
        </div>
      {:else}
        <div class="row">
          <div class="grow">
            <strong data-testid="steam-signed-out">{t.signedOut}</strong>
            <p class="hint">{t.signInBody}</p>
          </div>
          <button class="primary" data-testid="steam-signin" onclick={signIn}>{t.signIn}</button>
        </div>
      {/if}
    </div>

    <h2 class="section">{t.client.title}</h2>
    <div class="card client" data-testid="steam-client" data-state={client}>
      <p class="hint">{t.client.body}</p>
      <p data-testid="steam-client-state"><strong>{t.client.state[client]}</strong></p>
      <div class="row">
        {#if client !== 'absent'}
          <button data-testid="steam-client-show" onclick={showClient}>{t.client.show}</button>
        {/if}
        {#if client === 'ready' || client === 'starting' || client === 'needsLogin' || client === 'updating'}
          <button data-testid="steam-client-stop" onclick={stopClient}>{t.client.stop}</button>
        {/if}
        <button data-testid="steam-client-repair" disabled={!!repair && isActive(repair)} onclick={() => repairClient(false)}>{t.client.repair}</button>
        <button data-testid="steam-client-rebuild" disabled={!!repair && isActive(repair)} onclick={() => repairClient(true)}>{t.client.rebuild}</button>
      </div>
      {#if repair && (repair.status === 'failed' || repair.status === 'interrupted') && repair.error}
        <ErrorNotice error={{ ...repair.error, notImplemented: false }} {info} {route} />
      {/if}
    </div>

    <h2 class="section">{t.downloader.title}</h2>
    <p class="hint" data-testid="steam-downloader" data-downloader={status.downloader}>{t.downloader[status.downloader]}</p>

    <h2 class="section">{t.folders.title}</h2>
    {#if folders && folders.length > 0}
      <ul class="list">
        {#each folders as f (f.id)}
          <li class="card row" data-testid="steam-folder" data-id={f.id} data-connected={f.connected}>
            <span class="grow">{f.display}</span>
            <span class="hint">{fmt(t.folders.games, { n: f.apps })}</span>
            {#if !f.connected}<span class="chip warn">{t.folders.disconnected}</span>{/if}
            <button data-testid="steam-folder-remove" onclick={() => removeFolder(f)}>{t.folders.remove}</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="hint">{t.folders.empty}</p>
    {/if}
    <p><button data-testid="steam-add-library" onclick={addLibrary}>{t.folders.add}</button></p>
  {/if}
</section>

<style>
  .account,
  .client {
    display: grid;
    gap: 0.6rem;
  }
  .signout {
    margin-top: 0.4rem;
  }
  .qr-panel {
    display: flex;
    gap: 1.25rem;
    align-items: center;
  }
  .qr-text {
    display: grid;
    gap: 0.5rem;
    justify-items: start;
  }
  .qr-text p,
  .client p,
  .hint {
    margin: 0;
  }
  .hint {
    color: var(--text-2);
  }
  .warn {
    color: var(--warn);
  }
</style>
