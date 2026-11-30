// The root error handling's state (ARCHITECTURE §16.4). Two places catch render errors and show
// ErrorScreen: the root layout's `<svelte:boundary>` (RootBoundary.svelte, for the shell itself) and
// the root `+error.svelte` (SvelteKit wraps every route in its own boundary). Errors outside
// rendering (event handlers, promises) come from `installGlobalErrorHandlers`. All are reported to
// the app log.
import { commands } from '#lib/bindings.ts';

export type ErrorSource = 'layout' | 'route';

export class BoundaryState {
  /** The error the root layout's boundary or the root +error.svelte is showing. */
  error = $state<unknown>(null);
  /** Which one shows it. */
  source = $state<ErrorSource | null>(null);
  #reset: (() => void) | null = null;
  /** The last error outside rendering (event handlers, promises). */
  stray = $state<unknown>(null);

  /** The layout's RootBoundary caught `error`; `reset` re-renders its content. */
  capture(error: unknown, reset: () => void, route: string): void {
    this.error = error;
    this.source = 'layout';
    this.#reset = reset;
    report(error, route);
  }

  /** The root +error.svelte is showing `error` (SvelteKit resets it on the next navigation). */
  captureRoute(error: unknown, status: number, route: string): void {
    this.error = error ?? `HTTP ${status}`;
    this.source = 'route';
    this.#reset = null;
    // An unknown route (404) is not a crash: nothing to report.
    if (status !== 404) report(error, route);
  }

  clearRoute(): void {
    if (this.source === 'route') {
      this.error = null;
      this.source = null;
    }
  }

  /** Re-renders the layout boundary's content (the self-test uses it after the deliberate error). */
  reset(): void {
    const r = this.#reset;
    this.error = null;
    this.source = null;
    this.#reset = null;
    r?.();
  }

  get failed(): boolean {
    return this.error !== null;
  }
}

export const boundary = new BoundaryState();

/** A one-line description of anything thrown: an `Error`, SvelteKit's `App.Error` (`{ message }`), a string. */
export function describeError(error: unknown): string {
  if (error instanceof Error) return `${error.name}: ${error.message}`;
  if (error && typeof error === 'object' && 'message' in error) return String((error as { message: unknown }).message);
  if (error && typeof error === 'object') {
    try {
      return JSON.stringify(error);
    } catch {
      // not serialisable: fall through
    }
  }
  return String(error);
}

function report(error: unknown, route: string): void {
  const message = describeError(error);
  const stack = error instanceof Error ? (error.stack ?? null) : null;
  // Fire and forget: reporting must never throw into the UI.
  try {
    void commands.reportUiError({ message, stack, route }).catch(() => undefined);
  } catch {
    // no IPC (tests without mocks): nothing to report to
  }
}

/** Window-level handlers for errors that no boundary sees. Returns the uninstaller. */
export function installGlobalErrorHandlers(route: () => string): () => void {
  const onError = (ev: ErrorEvent) => {
    boundary.stray = ev.error ?? ev.message;
    report(ev.error ?? ev.message, route());
  };
  const onRejection = (ev: PromiseRejectionEvent) => {
    boundary.stray = ev.reason;
    report(ev.reason, route());
  };
  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onRejection);
  return () => {
    window.removeEventListener('error', onError);
    window.removeEventListener('unhandledrejection', onRejection);
  };
}
