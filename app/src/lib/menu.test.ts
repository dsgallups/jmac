// The native menu bar's items (ARCHITECTURE §16.1), as the UI performs them.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { core } from './core.svelte.ts';
import { performMenu } from './menu.ts';
import { shell } from './shell.svelte.ts';
import en from './strings/en.json';
import { steamStatus } from './testing.ts';

let calls: Array<[string, unknown]> = [];
let picked: string | null = null;

beforeEach(() => {
  calls = [];
  picked = null;
  shell.error = null;
  shell.message = null;
  shell.findPending = false;
  core.ui.steam = null;
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    switch (cmd) {
      case 'pick_path':
        return picked;
      case 'game_add_local':
        return { id: 'local:1', title: 'Hello', state: 'installed', rating: 'untested', renderer: null, needsSteamClient: false, macNative: false, linuxOnly: false };
      case 'game_run_installer':
      case 'steam_library_refresh':
        return { job: 1 };
      default:
        throw new Error(`unexpected ${cmd}`);
    }
  });
});

afterEach(() => {
  clearMocks();
  vi.unstubAllGlobals();
});

function cx(route = '/downloads') {
  const goto = vi.fn(async (_url: string) => undefined);
  return { goto, route: () => route };
}

describe('performMenu', () => {
  it('Settings… opens /settings', async () => {
    const c = cx();
    await performMenu('settings', c);
    expect(c.goto).toHaveBeenCalledWith('/settings');
  });

  it('Find focuses the library search, going to the library if needed', async () => {
    const c = cx('/engines');
    await performMenu('find', c);
    expect(shell.findPending).toBe(true);
    expect(c.goto).toHaveBeenCalledWith('/library');
    shell.findPending = false;
    const here = cx('/library');
    await performMenu('find', here);
    expect(shell.findPending).toBe(true);
    expect(here.goto).not.toHaveBeenCalled();
  });

  it('Add Game… adds the picked program, and does nothing on cancel', async () => {
    await performMenu('addGame', cx());
    expect(calls.map(([c]) => c)).toEqual(['pick_path']);
    picked = '/Users/me/Games/hello64.exe';
    const before = shell.libraryRefresh;
    const c = cx();
    await performMenu('addGame', c);
    expect(calls.slice(1)).toEqual([
      ['pick_path', { kind: 'executable' }],
      ['game_add_local', { request: { exe: '/Users/me/Games/hello64.exe', title: null } }]
    ]);
    expect(shell.libraryRefresh).toBe(before + 1);
    expect(c.goto).toHaveBeenCalledWith('/library');
  });

  it('Run Installer… runs the picked installer and shows Downloads', async () => {
    picked = '/Users/me/Downloads/setup.exe';
    const c = cx('/library');
    await performMenu('runInstaller', c);
    expect(calls).toEqual([
      ['pick_path', { kind: 'installer' }],
      ['game_run_installer', { path: '/Users/me/Downloads/setup.exe' }]
    ]);
    expect(c.goto).toHaveBeenCalledWith('/downloads');
  });

  it('Refresh reloads the library, and the Steam library when signed in', async () => {
    const before = shell.libraryRefresh;
    await performMenu('refresh', cx('/library'));
    expect(shell.libraryRefresh).toBe(before + 1);
    expect(calls).toEqual([]);
    core.ui.steam = steamStatus({ signedIn: true });
    await performMenu('refresh', cx('/library'));
    expect(calls.map(([c]) => c)).toEqual(['steam_library_refresh']);
  });

  it('Copy Diagnostics copies and says so', async () => {
    const writeText = vi.fn(async (_t: string) => undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    await performMenu('copyDiagnostics', cx('/engines'));
    expect(writeText).toHaveBeenCalledOnce();
    expect(writeText.mock.calls[0]?.[0]).toContain('route: /engines');
    expect(shell.message).toBe(en.menu.copied);
  });

  it('a failing item shows its typed error', async () => {
    picked = '/Users/me/notes.txt';
    mockIPC((cmd) => {
      if (cmd === 'pick_path') return picked;
      throw { kind: 'invalidInput', message: 'Pick a Windows program (.exe)', detail: null, space: null, notImplemented: false };
    });
    await performMenu('addGame', cx());
    expect(shell.error).toMatchObject({ kind: 'invalidInput' });
  });
});
