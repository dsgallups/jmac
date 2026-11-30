// UI-only state of the window chrome: requests between the menu bar and the pages (refresh the
// library, focus its search field) and the shell's transient message or error. Nothing here is
// core state; that comes from `core.svelte.ts`.
import type { IpcError } from '#lib/bindings.ts';

export class ShellState {
  /** Bumped by Library ▸ Refresh; the library refetches. */
  libraryRefresh = $state(0);
  /** Set by Library ▸ Find; the library focuses its search field and clears it. */
  findPending = $state(false);
  /** A short confirmation ("Diagnostics copied."). */
  message = $state<string | null>(null);
  /** The last failed shell action (a menu item), shown with its catalog copy. */
  error = $state<IpcError | null>(null);
}

export const shell = new ShellState();
