// What the native menu bar's items do (ARCHITECTURE §16.1). Rust sends a click as `AppEvent::Menu`
// (see appevents.svelte.ts); the layout hands it here. Each item does what the same button in the
// window would: the typed commands only, paths only from the native picker (`pick_path`).
import { commands, type MenuAction } from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { copyDiagnostics } from '#lib/diagnostics.ts';
import { call, normalizeError } from '#lib/ipc.ts';
import { shell } from '#lib/shell.svelte.ts';
import { strings } from '#lib/strings/index.ts';

export type MenuContext = {
  goto: (url: string) => Promise<void>;
  /** The current route (`/library`). */
  route: () => string;
};

const onLibrary = (route: string) => route === '/library' || route.startsWith('/library/');

/** Performs one menu item. Failures land in `shell.error` (shown with catalog copy). */
export async function performMenu(action: MenuAction, cx: MenuContext): Promise<void> {
  shell.error = null;
  shell.message = null;
  try {
    switch (action) {
      case 'settings':
        await cx.goto('/settings');
        return;
      case 'addGame': {
        const exe = await call(commands.pickPath('executable'));
        if (!exe) return;
        await call(commands.gameAddLocal({ exe, title: null }));
        shell.libraryRefresh += 1;
        if (!onLibrary(cx.route())) await cx.goto('/library');
        return;
      }
      case 'runInstaller': {
        const path = await call(commands.pickPath('installer'));
        if (!path) return;
        await call(commands.gameRunInstaller(path));
        await cx.goto('/downloads');
        return;
      }
      case 'refresh':
        shell.libraryRefresh += 1;
        if (!onLibrary(cx.route())) await cx.goto('/library');
        if (core.ui.steam?.signedIn) await call(commands.steamLibraryRefresh());
        return;
      case 'find':
        shell.findPending = true;
        if (!onLibrary(cx.route())) await cx.goto('/library');
        return;
      case 'copyDiagnostics': {
        const ok = await copyDiagnostics({ info: core.info, route: cx.route() });
        shell.message = ok ? strings.menu.copied : strings.menu.copyFailed;
        return;
      }
    }
  } catch (e) {
    shell.error = normalizeError(e);
  }
}
