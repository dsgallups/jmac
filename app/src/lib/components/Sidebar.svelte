<!-- The sidebar (ARCHITECTURE §16.1): translucent over the window's sidebar vibrancy, below the
     inset traffic lights. Two groups (games, jmac itself); "Get Started" while setup is not
     finished. No Wine vocabulary (§16.1). -->
<script lang="ts">
  import { strings } from '#lib/strings/index.ts';

  let {
    route,
    activeJobs,
    fakeCore,
    setup = false
  }: { route: string; activeJobs: number; fakeCore: boolean; setup?: boolean } = $props();

  type Item = { id: string; href: string; label: string };

  let groups = $derived<Array<{ label: string; items: Item[] }>>([
    {
      label: strings.nav.groupGames,
      items: [
        ...(setup ? [{ id: 'welcome', href: '/welcome', label: strings.nav.welcome }] : []),
        { id: 'library', href: '/library', label: strings.nav.library },
        { id: 'steam', href: '/steam', label: strings.nav.steam },
        { id: 'downloads', href: '/downloads', label: strings.nav.downloads }
      ]
    },
    {
      label: strings.nav.groupApp,
      items: [
        { id: 'engines', href: '/engines', label: strings.nav.engines },
        { id: 'controllers', href: '/controllers', label: strings.nav.controllers },
        { id: 'storage', href: '/storage', label: strings.nav.storage },
        { id: 'diagnostics', href: '/diagnostics', label: strings.nav.diagnostics },
        { id: 'settings', href: '/settings', label: strings.nav.settings }
      ]
    }
  ]);

  // A game's page belongs to the library.
  const current = (href: string) =>
    route === href || route.startsWith(`${href}/`) || (href === '/library' && route.startsWith('/game/'));
</script>

<nav class="sidebar" aria-label={strings.nav.sections}>
  <div class="drag" data-tauri-drag-region></div>
  {#each groups as group (group.label)}
    <h2>{group.label}</h2>
    <ul>
      {#each group.items as item (item.id)}
        <li>
          <a
            href={item.href}
            data-testid="nav-{item.id}"
            class:active={current(item.href)}
            aria-current={current(item.href) ? 'page' : undefined}
          >
            <span>{item.label}</span>
            {#if item.id === 'downloads' && activeJobs > 0}
              <span class="badge" data-testid="downloads-badge">{activeJobs}</span>
            {/if}
          </a>
        </li>
      {/each}
    </ul>
  {/each}
  <div class="spacer"></div>
  {#if fakeCore}
    <p class="fake" title={strings.app.fakeCoreHint} data-testid="fake-core">{strings.app.fakeCore}</p>
  {/if}
</nav>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--sidebar-bg);
    border-right: 1px solid var(--line);
    -webkit-user-select: none;
    user-select: none;
  }
  .drag {
    height: 52px;
    flex: none;
  }
  h2 {
    margin: 0.75rem 1.2rem 0.25rem;
    font-size: 0.72rem;
    font-weight: 600;
    color: var(--text-2);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0 0.6rem;
  }
  .spacer {
    flex: 1;
  }
  a {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0.3rem 0.6rem;
    border-radius: 6px;
    color: var(--text);
    text-decoration: none;
  }
  a.active {
    background: var(--selection);
  }
  .badge {
    min-width: 1.2rem;
    padding: 0 0.35rem;
    border-radius: 999px;
    background: var(--accent);
    color: white;
    font-size: 0.75rem;
    text-align: center;
  }
  .fake {
    margin: 0.75rem;
    padding: 0.25rem 0.5rem;
    border-radius: 6px;
    background: var(--warn-bg);
    color: var(--text-2);
    font-size: 0.8rem;
    text-align: center;
  }
</style>
