import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import en from '../strings/en.json';
import { boundary, describeError } from '../boundary.svelte.ts';
import { shell } from '../shell.svelte.ts';
import { coreError, game, jobUi, tick } from '../testing.ts';
import type { Failure, FailureKind } from '../welcome.ts';
import BoundaryHarness from '../__fixtures__/BoundaryHarness.svelte';
import ErrorNotice from './ErrorNotice.svelte';
import ErrorScreen from './ErrorScreen.svelte';
import FailurePanel from './FailurePanel.svelte';
import JobRow from './JobRow.svelte';
import LibraryView from './LibraryView.svelte';
import QrCode from './QrCode.svelte';
import Sidebar from './Sidebar.svelte';

afterEach(() => {
  cleanup();
  clearMocks();
  boundary.reset();
  shell.findPending = false;
});

describe('LibraryView', () => {
  it('renders one tile per game from games_list', async () => {
    mockIPC((cmd) => {
      if (cmd === 'games_list') {
        return { games: [game('steam:1', 'Alpha'), game('steam:2', 'Beta', { state: 'needsAttention' })], total: 2, offset: 0 };
      }
      throw new Error(`unexpected ${cmd}`);
    });
    render(LibraryView);
    const tiles = await screen.findAllByTestId('game-tile');
    expect(tiles.map((t) => t.querySelector('h2')?.textContent)).toEqual(['Alpha', 'Beta']);
    expect(tiles[1]?.textContent).toContain(en.library.state.needsAttention);
    expect(screen.getByTestId('library-count').textContent).toContain('2');
  });

  it('sends the filter chips to games_list and refetches on Library ▸ Refresh', async () => {
    const queries: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === 'games_list') {
        queries.push((args as { query: unknown }).query);
        return { games: [game('steam:1', 'Alpha')], total: 1, offset: 0 };
      }
      throw new Error(`unexpected ${cmd}`);
    });
    render(LibraryView);
    await screen.findAllByTestId('game-tile');
    expect(queries).toEqual([{ search: null, filters: [], offset: 0, limit: 0 }]);
    await fireEvent.click(screen.getByTestId('filter-installed'));
    await fireEvent.click(screen.getByTestId('filter-steam'));
    await tick();
    expect(queries.at(-1)).toEqual({ search: null, filters: ['installed', 'steam'], offset: 0, limit: 0 });
    expect(screen.getByTestId('filter-installed').getAttribute('aria-pressed')).toBe('true');
    await fireEvent.click(screen.getByTestId('filter-installed'));
    await tick();
    expect(queries.at(-1)).toMatchObject({ filters: ['steam'] });
    const n = queries.length;
    shell.libraryRefresh += 1;
    await tick();
    expect(queries.length).toBe(n + 1);
  });

  it('Library ▸ Find focuses the search field; Return plays an installed game', async () => {
    const played: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === 'games_list') {
        return { games: [game('steam:1', 'Alpha'), game('steam:2', 'Beta', { state: 'notInstalled' })], total: 2, offset: 0 };
      }
      if (cmd === 'game_play') {
        played.push(args);
        return { session: '01JC0000000000000000000001' };
      }
      throw new Error(`unexpected ${cmd}`);
    });
    shell.findPending = true;
    render(LibraryView);
    const tiles = await screen.findAllByTestId('game-tile');
    expect(document.activeElement).toBe(screen.getByTestId('library-search'));
    expect(shell.findPending).toBe(false);
    await fireEvent.keyDown(tiles[1]!, { key: 'Enter' });
    await fireEvent.keyDown(tiles[0]!, { key: 'Enter', metaKey: true });
    expect(played).toEqual([]);
    await fireEvent.keyDown(tiles[0]!, { key: 'Enter' });
    await tick();
    expect(played).toEqual([{ id: 'steam:1', options: {} }]);
  });

  it('shows catalog copy for a typed error', async () => {
    mockIPC(() => {
      throw { kind: 'unsupported', message: 'Not implemented yet: games_list', detail: null, space: null, notImplemented: true };
    });
    render(LibraryView);
    const notice = await screen.findByTestId('error-notice');
    expect(notice.textContent).toContain(en.notImplemented.title);
  });
});

describe('ErrorNotice', () => {
  it('offers the next action of the error kind', async () => {
    const onretry = vi.fn();
    render(ErrorNotice, {
      error: { kind: 'network', message: 'offline', detail: null, space: null, notImplemented: false },
      onretry
    });
    await fireEvent.click(screen.getByText(en.error.network.action));
    expect(onretry).toHaveBeenCalledOnce();
  });
});

describe('Sidebar', () => {
  it('marks the active section, counts active jobs and shows the demo badge', () => {
    render(Sidebar, { route: '/downloads', activeJobs: 2, fakeCore: true });
    expect(screen.getByText(en.nav.downloads).closest('a')?.getAttribute('aria-current')).toBe('page');
    expect(screen.getByTestId('downloads-badge').textContent).toBe('2');
    expect(screen.getByTestId('fake-core').textContent).toBe(en.app.fakeCore);
  });

  it('lists every section, and "Get Started" only while setup is unfinished', () => {
    const { unmount } = render(Sidebar, { route: '/engines/x', activeJobs: 0, fakeCore: false });
    const ids = screen.getAllByRole('link').map((a) => a.getAttribute('data-testid'));
    expect(ids).toEqual(['nav-library', 'nav-steam', 'nav-downloads', 'nav-engines', 'nav-controllers', 'nav-storage', 'nav-diagnostics', 'nav-settings']);
    expect(screen.getByTestId('nav-engines').getAttribute('aria-current')).toBe('page');
    expect(screen.queryByTestId('downloads-badge')).toBeNull();
    expect(screen.queryByTestId('fake-core')).toBeNull();
    unmount();
    render(Sidebar, { route: '/welcome', activeJobs: 0, fakeCore: false, setup: true });
    expect(screen.getByTestId('nav-welcome').getAttribute('aria-current')).toBe('page');
    expect(screen.getByTestId('nav-welcome').textContent).toContain(en.nav.welcome);
  });

  it('marks Library current on a game page', () => {
    render(Sidebar, { route: '/game/steam%3A1', activeJobs: 0, fakeCore: false });
    expect(screen.getByTestId('nav-library').getAttribute('aria-current')).toBe('page');
    expect(screen.getByTestId('nav-steam').getAttribute('aria-current')).toBeNull();
  });
});

describe('FailurePanel', () => {
  const kinds: FailureKind[] = ['macos', 'apfs', 'rosetta', 'lowSpace', 'network', 'pruned', 'interrupted'];

  it.each(kinds)('%s: catalog copy and exactly one action', async (kind) => {
    const onaction = vi.fn();
    const failure: Failure = { kind, detail: 'core says', required: 5_490_000_000, available: 1_200_000_000, job: null };
    render(FailurePanel, { failure, onaction });
    const copy = en.welcome.failure[kind];
    expect(screen.getByTestId('failure-title').textContent).toBe(copy.title);
    expect(screen.getAllByRole('button')).toHaveLength(1);
    await fireEvent.click(screen.getByRole('button'));
    expect(onaction).toHaveBeenCalledOnce();
    expect(screen.getByRole('button').textContent).toBe(copy.action);
    expect(screen.getByText('core says')).toBeTruthy();
    if (kind === 'lowSpace') expect(screen.getByTestId('failure-body').textContent).toBe('Setting up needs 5.5 GB, and this Mac has 1.2 GB free.');
  });

  it('macOS names the required version', () => {
    expect(en.welcome.failure.macos.title).toContain('15');
  });
});

describe('JobRow', () => {
  it('offers Cancel while a job runs, with step, phase, bytes and percent', async () => {
    const oncancel = vi.fn();
    render(JobRow, {
      job: jobUi(3, { label: 'Installing dxmt', step: 2, of: 3, phase: 'fetch', done: 50_000_000, total: 200_000_000, unit: 'bytes' }),
      oncancel,
      onresume: vi.fn()
    });
    const row = screen.getByTestId('job-row');
    expect(row.textContent).toContain('Step 2 of 3');
    expect(row.textContent).toContain('50 MB of 200 MB');
    expect(row.textContent).toContain('25%');
    expect(screen.queryByTestId('job-resume')).toBeNull();
    expect(screen.queryByTestId('job-pause')).toBeNull();
    await fireEvent.click(screen.getByTestId('job-cancel'));
    expect(oncancel).toHaveBeenCalledOnce();
  });

  it('offers Resume and Cancel when interrupted, with the error copy', async () => {
    const onresume = vi.fn();
    const oncancel = vi.fn();
    render(JobRow, { job: jobUi(4, { status: 'interrupted', error: coreError('network', 'offline') }), oncancel, onresume });
    expect(screen.getByTestId('error-notice').getAttribute('data-kind')).toBe('network');
    await fireEvent.click(screen.getByTestId('job-resume'));
    expect(onresume).toHaveBeenCalledOnce();
    await fireEvent.click(screen.getByTestId('job-cancel'));
    expect(oncancel).toHaveBeenCalledOnce();
  });

  it('shows Pause only when the core can pause', () => {
    render(JobRow, { job: jobUi(5), oncancel: vi.fn(), onpause: vi.fn() });
    expect(screen.getByTestId('job-pause')).toBeTruthy();
  });

  it('a finished job has no actions', () => {
    render(JobRow, { job: jobUi(6, { status: 'succeeded' }), oncancel: vi.fn(), onresume: vi.fn() });
    expect(screen.queryAllByRole('button')).toHaveLength(0);
    expect(screen.getByTestId('job-row').getAttribute('data-status')).toBe('succeeded');
  });
});

describe('QrCode', () => {
  it('shows the SVG as an image, never as markup', () => {
    render(QrCode, { svg: '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>', label: 'Steam' });
    const img = screen.getByTestId('qr') as HTMLImageElement;
    expect(img.tagName).toBe('IMG');
    expect(img.src.startsWith('data:image/svg+xml')).toBe(true);
    expect(document.querySelector('script')).toBeNull();
  });
});

describe('RootBoundary', () => {
  it('renders children normally', () => {
    render(BoundaryHarness, { armed: false, onreload: () => undefined });
    expect(screen.getByTestId('thrower-ok')).toBeTruthy();
    expect(screen.queryByTestId('error-screen')).toBeNull();
  });

  it('catches a render error and offers Reload and Copy diagnostics', async () => {
    const reported: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === 'report_ui_error') reported.push(args);
      return null;
    });
    const onreload = vi.fn();
    render(BoundaryHarness, { armed: true, onreload });
    expect(await screen.findByTestId('error-screen')).toBeTruthy();
    expect(screen.getByText(en.errorScreen.copyDiagnostics)).toBeTruthy();
    await fireEvent.click(screen.getByText(en.errorScreen.reload));
    expect(onreload).toHaveBeenCalledOnce();
    expect(boundary.failed).toBe(true);
    await tick();
    expect(reported).toHaveLength(1);
    expect(JSON.stringify(reported[0])).toContain('fixture render error');
  });
});

describe('ErrorScreen', () => {
  it('says "Not found" for an unknown route and "Something went wrong" otherwise', () => {
    const { unmount } = render(ErrorScreen, { error: null, info: null, route: '/nope', status: 404, onreload: () => undefined });
    expect(screen.getByRole('heading').textContent).toBe(en.error.notFound.title);
    unmount();
    render(ErrorScreen, { error: new Error('x'), info: null, route: '/library', onreload: () => undefined });
    expect(screen.getByRole('heading').textContent).toBe(en.errorScreen.title);
  });
});

describe('describeError', () => {
  it('reads Errors, SvelteKit page errors and plain values', () => {
    expect(describeError(new TypeError('bad'))).toBe('TypeError: bad');
    expect(describeError({ message: 'selftest: deliberate render error (route)' })).toBe('selftest: deliberate render error (route)');
    expect(describeError({ code: 7 })).toBe('{"code":7}');
    expect(describeError('plain')).toBe('plain');
    expect(describeError(undefined)).toBe('undefined');
  });
});

describe('boundary state', () => {
  it('records route errors without reporting a 404, and clears them on leave', async () => {
    const reported: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === 'report_ui_error') reported.push(args);
      return null;
    });
    boundary.captureRoute(undefined, 404, '/nope');
    expect(boundary.source).toBe('route');
    expect(boundary.failed).toBe(true);
    boundary.clearRoute();
    expect(boundary.failed).toBe(false);
    boundary.captureRoute(new Error('load failed'), 500, '/library');
    await tick();
    expect(reported).toHaveLength(1);
    boundary.clearRoute();
  });
});
