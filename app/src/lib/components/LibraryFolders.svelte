<!-- Steam library folders (ARCHITECTURE §5 "Storage"; MILESTONES WP-4.8 task 2, kickoff task 5):
     each folder with its location, games, free space and whether its drive is connected; Add
     Folder… (a new, empty library folder), Add Existing Steam Library… (adopts one with its games),
     and Remove… behind a native confirmation (the games stay on the disk). Used by /settings and
     /storage. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { commands, type AppInfo, type IpcError, type JobId, type LibraryFolderView } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { bytes } from '#lib/format.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { jobOrigins } from '#lib/joborigins.svelte.ts';
  import { isActive } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let {
    info = null,
    route = '',
    actions = true,
    onfolders
  }: {
    info?: AppInfo | null;
    route?: string;
    actions?: boolean;
    /** Each list the core answered (/storage names a disk's folders with it). */
    onfolders?: (folders: LibraryFolderView[]) => void;
  } = $props();

  const t = strings.steam.folders;
  let folders = $state<LibraryFolderView[] | null>(null);
  let error = $state<IpcError | null>(null);
  let note = $state<string | null>(null);
  let adoptJob = $state<JobId | null>(null);
  let adopt = $derived(adoptJob !== null ? core.ui.jobs[adoptJob] : undefined);

  async function load() {
    try {
      folders = await call(commands.libraryFoldersList());
      error = null;
      onfolders?.(folders);
    } catch (e) {
      error = normalizeError(e);
    }
  }

  // On open, after a library change, and when an adoption ends.
  $effect(() => {
    void core.ui.libraryRev;
    void adopt?.status;
    untrack(() => void load());
  });

  async function act(fn: () => Promise<void>) {
    error = null;
    note = null;
    try {
      await fn();
    } catch (e) {
      error = normalizeError(e);
    }
  }

  const addFolder = () =>
    act(async () => {
      const path = await call(commands.pickPath('folder'));
      if (!path) return;
      await call(commands.libraryFolderAdd(path));
      await load();
    });

  const addExisting = () =>
    act(async () => {
      const path = await call(commands.pickPath('folder'));
      if (!path) return;
      const { job } = await call(commands.steamAdopt(path));
      jobOrigins.record(job, { kind: 'steamAdopt' });
      adoptJob = job;
      note = strings.game.started;
    });

  const remove = (f: LibraryFolderView) =>
    act(async () => {
      const ok = await call(
        commands.confirmDestructive({
          title: t.removeTitle,
          message: fmt(t.removeBody, { name: f.display }),
          confirm: t.removeConfirm
        })
      );
      if (!ok) return;
      await call(commands.libraryFolderRemove(f.id));
      await load();
    });
</script>

<div class="folders" data-testid="library-folders">
  {#if error}<ErrorNotice {error} {info} {route} onretry={load} />{/if}
  {#if note}<p class="hint" role="status" data-testid="folders-note">{note}</p>{/if}
  {#if folders && folders.length > 0}
    <ul class="list">
      {#each folders as f (f.id)}
        <li class="card row" data-testid="library-folder" data-id={f.id} data-connected={f.connected}>
          <div class="grow">
            <strong>{f.display}</strong>
            <div class="hint small">
              {fmt(t.drive, { letter: f.drive.toUpperCase() })} · {fmt(t.games, { n: f.apps })}{#if f.free !== null && f.free !== undefined}{' '}· <span data-testid="folder-free">{fmt(t.free, { free: bytes(f.free) })}</span>{/if}
            </div>
          </div>
          {#if f.id === 'default'}<span class="chip">{t.default}</span>{/if}
          {#if !f.connected}<span class="chip warn" data-testid="folder-disconnected">{t.disconnected}</span>{/if}
          {#if actions && f.id !== 'default'}
            <button data-testid="folder-remove" onclick={() => remove(f)}>{t.remove}</button>
          {/if}
        </li>
      {/each}
    </ul>
  {:else if folders}
    <p class="hint">{t.empty}</p>
  {/if}
  {#if actions}
    <div class="row">
      <button data-testid="folder-add" onclick={addFolder}>{t.addFolder}</button>
      <button data-testid="folder-adopt" disabled={!!adopt && isActive(adopt)} onclick={addExisting}>{t.add}</button>
    </div>
  {/if}
</div>

<style>
  .folders {
    display: grid;
    gap: 0.5rem;
  }
  .small {
    font-size: 0.85em;
  }
</style>
