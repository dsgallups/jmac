// App-level events from Rust (not the core's event bus), on one channel registered with
// `app_subscribe`:
// - deep links (ARCHITECTURE §16.4): `wintomac://launch/<id>` and `wintomac://repair-export/<id>`,
//   already parsed and validated in Rust. They only ever queue a confirmation; the /confirm screen
//   acts after the user clicks.
// - native menu clicks (§16.1): handed to the registered menu handler (the layout's, see
//   `menu.ts`). A click before the handler exists is dropped, as Rust drops one with no window.
// - the app's quit (decision 25 (b)): what it waits for, which the layout shows as a line
//   ("Quitting: stopping Steam…") until the process ends.
import { Channel } from '@tauri-apps/api/core';
import { commands, type AppEvent, type DeepLink, type MenuAction, type QuitStep } from '#lib/bindings.ts';
import { call } from '#lib/ipc.ts';

export type MenuHandler = (action: MenuAction) => void;

export class AppEventStore {
  pending = $state<DeepLink[]>([]);
  /** Menu actions received, newest last (for the self-test and diagnostics). */
  menuSeen = $state<MenuAction[]>([]);
  /** What the app's quit waits for, once it says; the process then ends. */
  quitting = $state<QuitStep | null>(null);
  #connected = false;
  #menu: MenuHandler | null = null;

  async connect(): Promise<void> {
    if (this.#connected) return;
    this.#connected = true;
    const channel = new Channel<AppEvent>();
    channel.onmessage = (ev) => this.#receive(ev);
    try {
      const snap = await call(commands.appSubscribe(channel));
      this.pending.push(...snap.pendingDeepLinks);
    } catch (e) {
      this.#connected = false;
      throw e;
    }
  }

  #receive(ev: AppEvent): void {
    switch (ev.kind) {
      case 'deepLink':
        this.pending.push(ev.link);
        return;
      case 'menu':
        this.menuSeen.push(ev.action);
        if (this.menuSeen.length > 20) this.menuSeen.splice(0, this.menuSeen.length - 20);
        try {
          this.#menu?.(ev.action);
        } catch (e) {
          console.error('menu action failed', e);
        }
        return;
      case 'quitting':
        this.quitting = ev.step;
        return;
    }
  }

  /** Sets the handler for menu clicks; returns the remover. */
  onMenu(fn: MenuHandler): () => void {
    this.#menu = fn;
    return () => {
      if (this.#menu === fn) this.#menu = null;
    };
  }

  /** The link the confirmation screen shows. */
  get current(): DeepLink | null {
    return this.pending[0] ?? null;
  }

  /** Drops the current link (confirmed or cancelled). */
  done(): void {
    this.pending.shift();
  }
}

export const appEvents = new AppEventStore();
