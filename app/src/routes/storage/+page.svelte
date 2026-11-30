<!-- /storage (ARCHITECTURE §16.2; MILESTONES WP-4.8 task 2): free space and the reserve, the
     low-space and disk-full (`coreReadOnly`) banners, every disk that holds jmac's data or a
     library folder with its free space (M4 contracts D8), the library folders and whether their
     drive is connected, what jmac keeps (games, each linking to its page, with their files,
     settings and saves, restore points; engines, kept downloads, caches, logs), and the purge
     actions behind a native confirmation, with the purge job's result. Also where the low-space
     paths of /welcome and /downloads, and a `noSpace` error, lead. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { page } from '$app/state';
  import {
    commands,
    type IpcError,
    type JobId,
    type LibraryFolderView,
    type PurgeTargetDto,
    type StorageReport,
    type VolumeView
  } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { bytes } from '#lib/format.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { isActive } from '#lib/reduce.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import { gameHref } from '#lib/routes.ts';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';
  import JobRow from '#lib/components/JobRow.svelte';
  import LibraryFolders from '#lib/components/LibraryFolders.svelte';

  const t = strings.storage;
  const TARGETS: PurgeTargetDto[] = ['archives', 'caches', 'logs', 'snapshots'];

  let report = $state<StorageReport | null>(null);
  let error = $state<IpcError | null>(null);
  let purgeJob = $state<JobId | null>(null);

  async function load() {
    try {
      report = await call(commands.storageReport());
      error = null;
    } catch (e) {
      error = normalizeError(e);
    }
  }

  let job = $derived(purgeJob === null ? undefined : core.ui.jobs[purgeJob]);

  // Load on open, and again when a purge (or anything that changes the library) finishes.
  $effect(() => {
    void core.ui.libraryRev;
    void core.ui.artifactsRev;
    void job?.status;
    untrack(() => void load());
  });

  async function purge(target: PurgeTargetDto) {
    error = null;
    try {
      const ok = await call(
        commands.confirmDestructive({
          title: t.purgeConfirmTitle,
          message: fmt(t.purgeConfirmBody, { what: t.purge[target].toLowerCase() }),
          confirm: t.purgeConfirm
        })
      );
      if (!ok) return;
      purgeJob = (await call(commands.storagePurge({ targets: [target] }))).job;
    } catch (e) {
      error = normalizeError(e);
    }
  }

  /** Low: the free space no longer covers twice the reserve (a download of any size may refuse). */
  let low = $derived(!!report && report.free < report.reserve * 2);
  /** The core's read-only state, which dismissing its notice does not change (`UiState.readOnly`). */
  let readOnly = $derived(core.ui.readOnly);
  /** Library folders by id, so a disk lists its folders by location, not by internal id. */
  let folderNames = $state<Record<string, string>>({});
  const folderName = (id: string) => folderNames[id] ?? id;
  const onfolders = (list: LibraryFolderView[]) => {
    folderNames = Object.fromEntries(list.map((f) => [f.id, f.display]));
  };
  let volumes = $derived<VolumeView[]>(report?.volumes ?? []);
  /**
   * A disk by its mount point, without the core's `volume:` spelling (contract-changes "M4:
   * WP-4.10" deviation 6, R8): an external disk by its name (`/Volumes/Games` → Games), the rest
   * as the path (`/System/Volumes/Data`).
   */
  const volumeName = (v: VolumeView) => {
    const mount = v.mount.replace(/^volume:/, '');
    return /^(?:\/Volumes\/|[a-z]+:volume\/)(.+)$/.exec(mount)?.[1] ?? mount;
  };

  let gamesTotal = $derived(report ? report.games.reduce((s, g) => s + g.files + g.prefix + g.snapshots, 0) : 0);
  let totals = $derived(
    report
      ? [
          { id: 'games', label: t.totals.games, size: gamesTotal },
          { id: 'artifacts', label: t.totals.artifacts, size: report.artifacts },
          { id: 'archives', label: t.totals.archives, size: report.archives },
          { id: 'caches', label: t.totals.caches, size: report.caches },
          { id: 'logs', label: t.totals.logs, size: report.logs }
        ]
      : []
  );
</script>

<section class="page storage" data-testid="page-storage">
  <h1>{t.title}</h1>
  <p class="intro">{t.intro}</p>
  {#if error}<ErrorNotice {error} info={core.info} route={page.url.pathname} onretry={load} />{/if}
  {#if readOnly}<p class="banner warn" role="alert" data-testid="storage-readonly">{t.readOnly}</p>{/if}
  {#if report && low && !readOnly}
    <p class="banner warn" role="alert" data-testid="storage-low">{fmt(t.lowSpace, { reserve: bytes(report.reserve) })}</p>
  {/if}
  {#if report}
    <div class="card">
      <div class="row">
        <strong class="grow" data-testid="storage-free">{fmt(t.free, { free: bytes(report.free) })}</strong>
        <span class="hint">{fmt(t.reserve, { reserve: bytes(report.reserve) })}</span>
      </div>
      <meter min="0" max={report.free + totals.reduce((s, x) => s + x.size, 0)} value={totals.reduce((s, x) => s + x.size, 0)}></meter>
      <ul class="totals">
        {#each totals as x (x.id)}
          <li data-testid="storage-total" data-id={x.id}><span class="grow">{x.label}</span><span class="hint">{bytes(x.size)}</span></li>
        {/each}
      </ul>
    </div>

    {#if volumes.length > 0}
      <h2 class="section">{t.volumesTitle}</h2>
      <ul class="list">
        {#each volumes as v (v.mount)}
          <li class="card volume" data-testid="storage-volume" data-mount={v.mount} data-root={v.dataRoot}>
            <div class="row">
              <strong class="grow">{volumeName(v)}</strong>
              {#if v.dataRoot}<span class="chip">{t.dataRoot}</span>{/if}
              <span class="hint" data-testid="volume-free">{fmt(t.volumeFree, { free: bytes(v.free), total: bytes(v.total) })}</span>
            </div>
            <meter min="0" max={v.total} value={v.total - v.free} low={v.total * 0.8} high={v.total * 0.95} optimum={0}></meter>
            {#if v.folders.length > 0}<p class="hint small" data-testid="volume-folders">{fmt(t.foldersOn, { names: v.folders.map(folderName).join(', ') })}</p>{/if}
          </li>
        {/each}
      </ul>
    {/if}

    <h2 class="section">{t.foldersTitle}</h2>
    <LibraryFolders info={core.info} route={page.url.pathname} actions={false} {onfolders} />

    <h2 class="section">{t.gamesTitle}</h2>
    {#if report.games.length === 0}
      <p class="hint">{t.noGames}</p>
    {:else}
      <table class="games">
        <thead>
          <tr><th></th><th>{t.gameFiles}</th><th>{t.gameData}</th><th>{t.gameSnapshots}</th></tr>
        </thead>
        <tbody>
          {#each report.games as g (g.game)}
            <tr data-testid="storage-game" data-game={g.game}>
              <td><a href={gameHref(g.game)} data-testid="storage-game-link">{g.title}</a></td><td>{bytes(g.files)}</td><td>{bytes(g.prefix)}</td><td>{bytes(g.snapshots)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}

    <h2 class="section">{t.purgeTitle}</h2>
    <div class="row">
      {#each TARGETS as target (target)}
        <button data-testid="purge-{target}" disabled={!!job && isActive(job)} onclick={() => purge(target)}>{t.purge[target]}</button>
      {/each}
    </div>
    {#if job}<ul class="list job"><JobRow {job} info={core.info} route={page.url.pathname} /></ul>{/if}
  {:else if !error}
    <p class="hint">…</p>
  {/if}
</section>

<style>
  .totals {
    list-style: none;
    margin: 0.5rem 0 0;
    padding: 0;
    display: grid;
    gap: 0.2rem;
  }
  .totals li {
    display: flex;
  }
  .games {
    width: 100%;
    border-collapse: collapse;
  }
  .games th {
    text-align: left;
    font-weight: 500;
    color: var(--text-2);
  }
  .games td,
  .games th {
    padding: 0.25rem 0.5rem 0.25rem 0;
    border-bottom: 1px solid var(--line);
  }
  .job {
    margin-top: 0.75rem;
  }
  .banner {
    margin: 0 0 0.75rem;
    padding: 0.6rem 0.9rem;
    border-radius: 8px;
    background: var(--warn-bg);
  }
  .volume meter {
    width: 100%;
  }
  .small {
    margin: 0.2rem 0 0;
    font-size: 0.85em;
  }
  a {
    color: inherit;
  }
</style>
