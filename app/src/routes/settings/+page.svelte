<!-- /settings (ARCHITECTURE §16.2), behind jmac ▸ Settings… (⌘,): the core's settings, each
     change sent as a partial patch (pause downloads while playing; ProtonDB online, off on every
     non-production root, M4 contracts D11), the Steam library folders (MILESTONES WP-4.8 task 2), and
     Updates (§24: "Check Now", the result, the release notice). Uninstall comes with WP-6.8.
     WP-4.5.2: "Use jmac in Terminal" (G11: the `$DATA/bin/jmac` command to copy, and
     the optional `~/.local/bin/jmac` link, the core's one line for the login shell when
     Terminal does not look there, and "drag jmac to Applications first" for a translocated copy, which
     makes no command), and "Couldn't check for updates" whenever the
     check got no answer (G32), never "You have the latest version". -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { commands, type CliLinkView, type IpcError, type Settings, type SettingsPatch } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { copyText } from '#lib/diagnostics.ts';
  import { move } from '#lib/move.svelte.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import { updates } from '#lib/update.svelte.ts';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';
  import LibraryFolders from '#lib/components/LibraryFolders.svelte';
  import UpdateFailed from '#lib/components/UpdateFailed.svelte';
  import UpdateNotice from '#lib/components/UpdateNotice.svelte';

  const t = strings.settings;
  const r = strings.recovery;
  type Flag =
    | 'speculativeWarm'
    | 'stopGamesOnQuit'
    | 'pauseDownloadsWhilePlaying'
    | 'verboseLogs'
    | 'checkForUpdates'
    | 'experimentalRenderers'
    | 'protondbOnline';
  const FLAGS: Flag[] = [
    'speculativeWarm',
    'stopGamesOnQuit',
    'pauseDownloadsWhilePlaying',
    'checkForUpdates',
    'experimentalRenderers',
    'protondbOnline',
    'verboseLogs'
  ];
  /** A line under the setting. */
  const HINTS: Partial<Record<Flag, string>> = { protondbOnline: t.protondbOnlineHint };

  let settings = $state<Settings | null>(null);
  let error = $state<IpcError | null>(null);

  async function load() {
    try {
      settings = await call(commands.settingsGet());
    } catch (e) {
      error = normalizeError(e);
    }
  }

  async function set(patch: SettingsPatch) {
    error = null;
    try {
      settings = await call(commands.settingsSet(patch));
    } catch (e) {
      error = normalizeError(e);
      await load();
    }
  }

  function flag(key: Flag, on: boolean) {
    const patch: SettingsPatch = {};
    patch[key] = on;
    return set(patch);
  }

  // "Use jmac in Terminal".
  let link = $state<CliLinkView | null>(null);
  let linkError = $state<IpcError | null>(null);
  let linkNote = $state<string | null>(null);
  let linking = $state(false);

  async function loadLink() {
    try {
      link = await call(commands.cliLinkStatus());
    } catch (e) {
      linkError = normalizeError(e);
    }
  }

  async function copyCommand(text: string) {
    linkNote = (await copyText(text)) ? r.terminal.copied : r.terminal.copyFailed;
  }

  async function installLink() {
    linking = true;
    linkError = null;
    linkNote = null;
    try {
      link = await call(commands.cliLinkInstall());
      if (link.userLinkInstalled && link.onPath) linkNote = r.terminal.installed;
    } catch (e) {
      linkError = normalizeError(e);
      await loadLink();
    } finally {
      linking = false;
    }
  }

  onMount(() => {
    void load();
    void loadLink();
  });
</script>

<section class="page settings" data-testid="page-settings">
  <h1>{t.title}</h1>
  {#if error}<ErrorNotice {error} info={core.info} route={page.url.pathname} onretry={load} />{/if}
  {#if settings}
    <ul class="list card">
      {#each FLAGS as key (key)}
        <li>
          <label class="row">
            <input type="checkbox" data-testid="setting-{key}" checked={settings[key] ?? false} onchange={(e) => flag(key, e.currentTarget.checked)} />
            <span>{t[key]}</span>
          </label>
          {#if HINTS[key]}<p class="hint small">{HINTS[key]}</p>{/if}
        </li>
      {/each}
      <li>
        <label class="row">
          <span class="grow">{t.maxGuiSessions}</span>
          <input type="number" min="1" max="4" value={settings.maxGuiSessions} onchange={(e) => set({ maxGuiSessions: e.currentTarget.valueAsNumber })} />
        </label>
      </li>
      <li>
        <label class="row">
          <span class="grow">{t.steamClientIdleTimeoutMin}</span>
          <input
            type="number"
            min="0"
            max="1440"
            value={settings.steamClientIdleTimeoutMin}
            onchange={(e) => set({ steamClientIdleTimeoutMin: e.currentTarget.valueAsNumber })}
          />
        </label>
      </li>
    </ul>
    <h2 class="section">{t.foldersTitle}</h2>
    <LibraryFolders info={core.info} route={page.url.pathname} />
    <h2 class="section">{strings.update.title}</h2>
    <div class="card updates" data-testid="settings-updates">
      {#if !settings.checkForUpdates}<p class="hint" data-testid="update-off">{strings.update.off}</p>{/if}
      <div class="row">
        <button data-testid="update-check" disabled={updates.checking} onclick={() => updates.check()}>
          {updates.checking ? strings.update.checking : strings.update.check}
        </button>
        {#if updates.checked && !updates.release && !updates.error && !updates.checking}
          <span class="hint" data-testid="update-none">{strings.update.upToDate}</span>
        {/if}
      </div>
      {#if updates.release}
        <UpdateNotice release={updates.release} onopen={() => void updates.open()} />
      {/if}
      {#if updates.openError}
        <!-- "Open Download Page" opened nothing: its own error, not a failed check. -->
        <ErrorNotice error={updates.openError} info={core.info} route={page.url.pathname} onretry={() => void updates.open()} />
      {/if}
      {#if updates.error}
        <UpdateFailed error={updates.error} busy={updates.checking} onretry={() => void updates.check()} />
      {/if}
    </div>
    <h2 class="section">{r.terminal.title}</h2>
    <div class="card terminal" data-testid="settings-terminal">
      <p class="hint">{r.terminal.body}</p>
      {#if link}
        {#if link.ready}
          <code class="command" data-testid="terminal-command">{link.command}</code>
          <div class="row">
            <button data-testid="terminal-copy" onclick={() => copyCommand(link?.command ?? '')}>{r.terminal.copy}</button>
            {#if !link.userLinkInstalled && !link.userLinkTaken}
              <button data-testid="terminal-install" disabled={linking} onclick={installLink}>{r.terminal.install}</button>
            {/if}
            {#if linkNote}<span class="hint" role="status" data-testid="terminal-note">{linkNote}</span>{/if}
          </div>
          {#if link.userLinkInstalled && !link.onPath}
            <p class="hint" data-testid="terminal-path">{fmt(r.terminal.notOnPath, { dir: '~/.local/bin' })}</p>
            <div class="row">
              <code class="command" data-testid="terminal-path-line">{link.pathLine}</code>
              <button data-testid="terminal-copy-path" onclick={() => copyCommand(link?.pathLine ?? '')}>{r.terminal.copy}</button>
            </div>
          {/if}
          {#if link.userLinkTaken}
            <p class="hint" data-testid="terminal-taken">{fmt(r.terminal.taken, { dir: '~/.local/bin' })}</p>
          {/if}
        {:else}
          <p class="hint" data-testid="terminal-not-ready">{move.location?.translocated ? r.terminal.translocated : r.terminal.notReady}</p>
        {/if}
      {/if}
      {#if linkError}<ErrorNotice error={linkError} info={core.info} route={page.url.pathname} onretry={loadLink} />{/if}
    </div>
  {/if}
</section>

<style>
  .small {
    margin: 0.1rem 0 0 1.6rem;
    font-size: 0.85em;
  }
  .updates {
    display: grid;
    gap: 0.6rem;
  }
  .updates p {
    margin: 0;
  }
  .terminal {
    display: grid;
    gap: 0.6rem;
  }
  .terminal p {
    margin: 0;
  }
  .command {
    user-select: all;
    overflow-wrap: anywhere;
  }
</style>
