// WP-4.5.8 "Drag jmac to Applications" against mocked IPC: a translocated copy gets one note
// (one title, one body, "Not Now" and, when the original's place is known, "Show in Finder"), a
// copy that is not translocated gets none, and jmac never offers to move itself.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { AppLocation } from './bindings.ts';
import { commands } from './bindings.ts';
import { MoveState, move } from './move.svelte.ts';
import en from './strings/en.json';
import { tick } from './testing.ts';
import MoveSheet from './components/MoveSheet.svelte';

vi.mock('$app/navigation', () => ({ goto: vi.fn(async () => undefined) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/'), status: 200, error: null, params: {} } }));

const TITLE = 'Drag jmac to Applications';
const BODY =
  'jmac is running from a temporary place macOS picked for downloaded apps. Quit jmac, drag it into your Applications folder in Finder, then open it from there.';

let calls: Array<[string, Record<string, unknown>]> = [];
const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);

function serve(handlers: Record<string, (a: Record<string, unknown>) => unknown> = {}) {
  calls = [];
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push([cmd, a]);
    const h = handlers[cmd];
    if (h) return h(a);
    throw { kind: 'internal', message: `unmocked ${cmd}`, detail: null };
  });
}

const drag = (original: string | null): AppLocation => ({
  bundle: 'app-bundle',
  translocated: true,
  prompt: { kind: 'dragInFinder', original }
});
const local: AppLocation = { bundle: 'app-bundle', translocated: false, prompt: { kind: 'none' } };

afterEach(() => {
  cleanup();
  clearMocks();
  move.location = null;
  move.dismissed = false;
  move.error = null;
});

describe('the "Drag jmac to Applications" note (WP-4.5.8)', () => {
  it('says the one title and body, with Not Now and Show in Finder, and never offers to move jmac', async () => {
    serve({ reveal: () => null });
    render(MoveSheet, { prompt: drag('app-original').prompt, route: '/' });
    expect(screen.getByTestId('move-sheet').getAttribute('data-kind')).toBe('dragInFinder');
    expect(screen.getByTestId('move-title').textContent).toBe(TITLE);
    expect(screen.getByTestId('move-body').textContent).toBe(BODY);
    expect(screen.getAllByRole('button').map((b) => b.textContent)).toEqual(['Not Now', 'Show in Finder']);
    expect(screen.queryByTestId('move-now')).toBeNull();
    expect(screen.queryByText(/Move to Applications/i)).toBeNull();
    expect(screen.queryByText(/can't move itself/i)).toBeNull();

    await fireEvent.click(screen.getByTestId('move-reveal'));
    await tick();
    expect(called('reveal')).toEqual([{ path: 'app-original' }]);
    // Nothing but the reveal crosses IPC: no move, no quit.
    expect(calls.map(([c]) => c)).toEqual(['reveal']);
  });

  it('has no Show in Finder when macOS does not say where the original is', () => {
    serve();
    render(MoveSheet, { prompt: drag(null).prompt, route: '/' });
    expect(screen.getByTestId('move-title').textContent).toBe(TITLE);
    expect(screen.getByTestId('move-body').textContent).toBe(BODY);
    expect(screen.queryByTestId('move-reveal')).toBeNull();
    expect(screen.getAllByRole('button').map((b) => b.textContent)).toEqual(['Not Now']);
    expect(screen.queryByText(/Move to Applications/i)).toBeNull();
  });

  it('renders nothing for a copy that is not translocated', () => {
    serve();
    render(MoveSheet, { prompt: local.prompt, route: '/' });
    expect(screen.queryByTestId('move-sheet')).toBeNull();
    expect(screen.queryAllByRole('button')).toEqual([]);
  });

  it('a failed Show in Finder shows its error under the note', async () => {
    serve({
      reveal: () => {
        throw { kind: 'notFound', message: 'unknown location app-original', detail: null };
      }
    });
    render(MoveSheet, { prompt: drag('app-original').prompt, route: '/' });
    await fireEvent.click(screen.getByTestId('move-reveal'));
    await tick();
    expect(move.error?.kind).toBe('notFound');
    expect(screen.getByTestId('move-sheet')).toBeTruthy();
  });
});

describe('MoveState (WP-4.5.8)', () => {
  it('a translocated copy gets the note until Not Now; the next start asks again', async () => {
    serve({ app_location: () => drag('app-original') });
    const m = new MoveState();
    expect(m.prompt).toBeNull();
    await m.load();
    expect(m.prompt).toEqual({ kind: 'dragInFinder', original: 'app-original' });
    m.later();
    expect(m.prompt).toBeNull();
    // "Not Now" is kept nowhere: a new start (a new state) shows the note again.
    const next = new MoveState();
    await next.load();
    expect(next.prompt?.kind).toBe('dragInFinder');
    expect(calls.map(([c]) => c)).toEqual(['app_location', 'app_location']);
  });

  it('a copy that is not translocated never gets it, and a failed question stays quiet', async () => {
    serve({ app_location: () => local });
    const m = new MoveState();
    await m.load();
    expect(m.prompt).toBeNull();
    serve();
    await m.load();
    expect(m.location).toBeNull();
    expect(m.prompt).toBeNull();
  });

  it('jmac has no way to move itself: no command, no state, no words for it', () => {
    expect(Object.keys(commands)).not.toContain('appMoveToApplications');
    expect('move' in new MoveState()).toBe(false);
    expect('moving' in new MoveState()).toBe(false);
    expect(Object.keys(en.move).sort()).toEqual(['dragBody', 'dragReveal', 'dragTitle', 'later']);
    expect(en.move.dragTitle).toBe(TITLE);
    expect(en.move.dragBody).toBe(BODY);
    expect(en.move.later).toBe('Not Now');
    expect(en.move.dragReveal).toBe('Show in Finder');
    expect(JSON.stringify(en)).not.toMatch(/Move (jmac|it) to Applications|Move to Applications/i);
  });
});
