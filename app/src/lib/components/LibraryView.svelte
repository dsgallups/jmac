<!-- The library (ARCHITECTURE §16.2 `/library`): search, the filter chips, and a virtualised grid
     of tiles with art (TanStack Virtual). Refetches when the core reports a library change
     (`libraryRev`) or on Library ▸ Refresh; new art (`artRev`) reloads the pictures; Library ▸ Find
     focuses the search field. While the core refreshes the Steam library (a sign-in starts it) the
     header says so and an empty list reads as loading, not "No games yet." (row 38 of the M3
     sitting); the owned titles show as soon as the core has them (`library changed`). Keys (§16.1): Return plays a focused installed tile, Space (or a
     click) opens its page. Selecting a tile may warm the game (Settings, §11.5). An empty library
     (nothing searched for, nothing on its way) says where games come from (M4.5 G13): Add Game… and
     Run Installer… (the File menu's own actions, `performMenu`) and, while Steam is signed out, a way
     to /steam's sign-in. -->
<script lang="ts">
  import { commands, type GamePage, type GameSummary, type IpcError, type LibraryFilter } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { performMenu } from '#lib/menu.ts';
  import { activeJobs } from '#lib/reduce.ts';
  import { playControl } from '#lib/playcontrol.svelte.ts';
  import { shell } from '#lib/shell.svelte.ts';
  import { strings } from '#lib/strings/index.ts';
  import { warmer } from '#lib/warm.ts';
  import ErrorNotice from './ErrorNotice.svelte';
  import GameTile from './GameTile.svelte';
  import VirtualGrid from './VirtualGrid.svelte';

  let {
    route = '/library',
    ondetails,
    goto = async () => undefined
  }: {
    route?: string;
    /** Opens a game's page (the route passes SvelteKit's `goto`). */
    ondetails?: (g: GameSummary) => void;
    /** Navigates (the route passes SvelteKit's `goto`): the empty library's buttons go on from here. */
    goto?: (url: string) => Promise<void>;
  } = $props();

  const FILTERS: LibraryFilter[] = ['installed', 'playsWell', 'steam', 'needsSteamClient', 'macNative', 'linuxOnly', 'needsAttention', 'needsLauncher'];

  let result = $state<GamePage | null>(null);
  let error = $state<IpcError | null>(null);
  let search = $state('');
  let filters = $state<LibraryFilter[]>([]);
  let searchEl = $state<HTMLInputElement | null>(null);
  let seq = 0;
  /** The core is fetching the owned Steam library: its titles are on their way. */
  let refreshing = $derived(activeJobs(core.ui).some((j) => j.kind === 'steamRefreshLibrary'));
  let narrowed = $derived(search.trim() !== '' || filters.length > 0);

  async function load(term: string, active: LibraryFilter[]) {
    const mine = ++seq;
    try {
      const page = await call(
        commands.gamesList({ search: term.trim() === '' ? null : term.trim(), filters: active, offset: 0, limit: 0 })
      );
      if (mine !== seq) return;
      result = page;
      error = null;
    } catch (e) {
      if (mine !== seq) return;
      error = normalizeError(e);
    }
  }

  $effect(() => {
    // Dependencies: the search term, the filters, the core's library revision, Library ▸ Refresh.
    void core.ui.libraryRev;
    void shell.libraryRefresh;
    void load(search, [...filters]);
  });

  // Library ▸ Find (⌘F).
  $effect(() => {
    if (shell.findPending && searchEl) {
      searchEl.focus();
      searchEl.select();
      shell.findPending = false;
    }
  });

  function toggle(f: LibraryFilter) {
    filters = filters.includes(f) ? filters.filter((x) => x !== f) : [...filters, f];
  }

  async function play(g: GameSummary) {
    error = null;
    await playControl.play(g);
    const e = playControl.errors[g.id];
    if (e) error = e;
  }

  const warm = (g: GameSummary) => void warmer.warm(g, core.ui.steam?.clientState ?? null);

  /** The empty library's next steps (G13): the File menu's own actions. */
  const menu = (action: 'addGame' | 'runInstaller') => performMenu(action, { goto, route: () => route });
  const start = strings.firstRun.library;
</script>

<section class="library" data-testid="page-library">
  <header>
    <h1>{strings.library.title}</h1>
    {#if result}<span class="count" data-testid="library-count">{result.total} {strings.library.count}</span>{/if}
    {#if refreshing}<span class="refreshing" role="status" data-testid="library-refreshing">{strings.library.refreshed}</span>{/if}
    <input
      type="search"
      data-testid="library-search"
      placeholder={strings.library.search}
      aria-label={strings.library.search}
      bind:value={search}
      bind:this={searchEl}
    />
  </header>
  <div class="filters" role="group" aria-label={strings.library.filtersLabel}>
    {#each FILTERS as f (f)}
      <button
        class="filter"
        class:on={filters.includes(f)}
        aria-pressed={filters.includes(f)}
        data-testid="filter-{f}"
        onclick={() => toggle(f)}>{strings.library.filters[f]}</button
      >
    {/each}
  </div>
  {#if error}
    <ErrorNotice {error} info={core.info} {route} onretry={() => load(search, filters)} />
  {/if}
  {#if !result}
    {#if !error}<p class="hint">{strings.library.loading}</p>{/if}
  {:else if result.games.length === 0}
    <p class="hint" data-testid="library-empty">{narrowed ? strings.library.emptySearch : refreshing ? strings.library.loading : strings.library.empty}</p>
    {#if !narrowed && !refreshing}
      <div class="start" data-testid="library-start">
        <p class="hint">{start.emptyBody}</p>
        <div class="card option">
          <button class="primary" data-testid="library-add-game" onclick={() => menu('addGame')}>{start.addGame}</button>
          <span class="hint">{start.addGameHint}</span>
        </div>
        <div class="card option">
          <button data-testid="library-run-installer" onclick={() => menu('runInstaller')}>{start.runInstaller}</button>
          <span class="hint">{start.runInstallerHint}</span>
        </div>
        {#if !core.ui.steam?.signedIn}
          <div class="card option">
            <button data-testid="library-steam-signin" onclick={() => goto('/steam')}>{start.signIn}</button>
            <span class="hint">{start.signInHint}</span>
          </div>
        {/if}
      </div>
    {/if}
  {:else}
    <div class="grid" data-testid="library-grid">
      <VirtualGrid items={result.games} key={(g) => g.id} testid="library-virtual">
        {#snippet tile(game: GameSummary, _index: number)}
          <GameTile {game} phase={playControl.phase(game)} artRev={core.ui.artRev} onplay={play} {ondetails} onwarm={warm} />
        {/snippet}
      </VirtualGrid>
    </div>
  {/if}
</section>

<style>
  .library {
    padding: 2.5rem 1.5rem 0;
    height: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 0.75rem;
    margin-bottom: 0.75rem;
  }
  h1 {
    font-size: 1.6rem;
    font-weight: 700;
    margin: 0;
  }
  .count {
    color: var(--text-2);
    flex: 1;
  }
  .refreshing {
    color: var(--text-2);
    white-space: nowrap;
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    margin-bottom: 1rem;
  }
  .filter {
    font-size: 0.8rem;
    padding: 0.15rem 0.65rem;
    border-radius: 999px;
    background: var(--chip-bg);
    border-color: transparent;
  }
  .filter.on {
    background: var(--accent);
    color: white;
  }
  .grid {
    flex: 1;
    min-height: 0;
    padding-bottom: 1rem;
  }
  .hint {
    color: var(--text-2);
  }
  .start {
    display: grid;
    gap: 0.6rem;
    max-width: 34rem;
    margin-top: 0.75rem;
  }
  .start p {
    margin: 0;
  }
  .option {
    display: flex;
    align-items: center;
    gap: 0.9rem;
  }
  .option button {
    min-width: 10rem;
  }
</style>
