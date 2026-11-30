// The core store: one subscription to the core's event bus, reduced into $state
// (ARCHITECTURE §16.3). `connect()` asks `app_info` (and checks CONTRACT_VERSION), registers a
// Channel<CoreEvent> with `subscribe`, applies the returned Snapshot, then every event. Events that
// arrive before the snapshot is applied are buffered and replayed on top of it. After a WebView
// reload the page simply connects again: the core replaces the old channel and sends a fresh
// snapshot. The snapshot carries the Steam status the Steam events are reduced onto; when it has
// none (a core that could not read it), the first Steam event that changes the account or the
// client asks `steam_status` once, so a sign-in never lands on nothing (row 38 of the M3 sitting:
// the sign-in card stayed "Waiting").
import { Channel } from '@tauri-apps/api/core';
import { CONTRACT_VERSION, commands, type AppInfo, type CoreEvent, type IpcError } from '#lib/bindings.ts';
import { call, normalizeError } from '#lib/ipc.ts';
import { applyEvent, emptyState, fromSnapshot, type UiState } from '#lib/reduce.ts';

export type CoreStatus = 'idle' | 'connecting' | 'ready' | 'failed';

type Listener = (ev: CoreEvent) => void;

/** Steam events that change `ui.steam` (the QR events live in `ui.qr`). */
const STEAM_STATE: ReadonlySet<string> = new Set(['signedIn', 'signedOut', 'clientState', 'needsReauth']);

export class CoreStore {
  status = $state<CoreStatus>('idle');
  info = $state<AppInfo | null>(null);
  error = $state<IpcError | null>(null);
  ui = $state<UiState>(emptyState());
  /** False when the core speaks another IPC contract than these bindings were generated for. */
  contractOk = $derived(this.info === null || this.info.contractVersion === CONTRACT_VERSION);

  #listeners = new Set<Listener>();
  #connecting: Promise<void> | null = null;
  #readingSteam: Promise<void> | null = null;

  /** Connects once; later calls wait for the same attempt (call `reconnect` to force one). */
  connect(): Promise<void> {
    this.#connecting ??= this.#connect();
    return this.#connecting;
  }

  reconnect(): Promise<void> {
    this.#connecting = null;
    return this.connect();
  }

  /** Observes every event after it is reduced (self-tests, toasts). Returns the unsubscriber. */
  onEvent(fn: Listener): () => void {
    this.#listeners.add(fn);
    return () => this.#listeners.delete(fn);
  }

  async #connect(): Promise<void> {
    this.status = 'connecting';
    this.error = null;
    try {
      this.info = await call(commands.appInfo());
      let buffered: CoreEvent[] | null = [];
      const channel = new Channel<CoreEvent>();
      channel.onmessage = (ev) => {
        if (buffered) buffered.push(ev);
        else this.#apply(ev);
      };
      const snapshot = await call(commands.subscribe(channel));
      this.ui = fromSnapshot(snapshot);
      const early = buffered;
      buffered = null;
      for (const ev of early) this.#apply(ev);
      this.status = 'ready';
    } catch (e) {
      this.error = normalizeError(e);
      this.status = 'failed';
      this.#connecting = null;
    }
  }

  #apply(ev: CoreEvent): void {
    applyEvent(this.ui, ev);
    if (ev.type === 'steam' && STEAM_STATE.has(ev.kind) && this.ui.steam === null) void this.#readSteam();
    for (const fn of this.#listeners) {
      try {
        fn(ev);
      } catch (e) {
        console.error('core event listener failed', e);
      }
    }
  }

  /**
   * Fills `ui.steam` from `steam_status` when an event had nothing to update. The answer is read
   * after the event, so it already holds what the event said; one read at a time.
   */
  #readSteam(): Promise<void> {
    this.#readingSteam ??= (async () => {
      try {
        const s = await call(commands.steamStatus());
        if (this.ui.steam === null) this.ui.steam = { ...s, apps: [...s.apps] };
      } catch (e) {
        console.warn('steam_status failed after a Steam event', normalizeError(e));
      } finally {
        this.#readingSteam = null;
      }
    })();
    return this.#readingSteam;
  }
}

export const core = new CoreStore();
