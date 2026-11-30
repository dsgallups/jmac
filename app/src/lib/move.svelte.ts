// "Drag jmac to Applications" (ARCHITECTURE §24 "Translocation", WP-3.8 and WP-4.5.8): macOS runs
// a downloaded, unmoved app from a read-only randomized mount, so at start the core says whether
// to show the one note. jmac never moves itself: only the user's own drag in Finder ends it. The
// note never shows for a copy that is not translocated: every local and dev build.
import { commands, type AppLocation, type IpcError, type PathRef } from '#lib/bindings.ts';
import { call, normalizeError } from '#lib/ipc.ts';

export class MoveState {
  location = $state<AppLocation | null>(null);
  dismissed = $state(false);
  error = $state<IpcError | null>(null);

  /** What the sheet shows, or `null` when it stays away. */
  get prompt(): AppLocation['prompt'] | null {
    const p = this.location?.prompt;
    return p && p.kind !== 'none' && !this.dismissed ? p : null;
  }

  /** Once at start. A failed question stays quiet: the app works from where it is. */
  async load(): Promise<void> {
    try {
      this.location = await call(commands.appLocation());
    } catch {
      this.location = null;
    }
  }

  /** "Show in Finder": the copy the user drags. */
  async reveal(path: PathRef): Promise<void> {
    this.error = null;
    try {
      await call(commands.reveal(path));
    } catch (e) {
      this.error = normalizeError(e);
    }
  }

  /** "Not Now": until the next start. */
  later(): void {
    this.dismissed = true;
  }
}

export const move = new MoveState();
