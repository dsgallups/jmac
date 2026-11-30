// The update notice (ARCHITECTURE §24, WP-3.8): "jmac <ver> is available" with the release
// notes and "Open Download Page". No self-updater: the page opens in the browser (Rust opens only
// the URL the last `update_check` returned). The core runs the daily check itself (at most one
// request a day, never when the user switched it off or no release location is configured) and
// raises an `updateAvailable` notice while a newer release exists; the window asks `update_check`
// on that notice and on "Check Now".
import { commands, type IpcError, type ReleaseInfo } from '#lib/bindings.ts';
import { call, normalizeError } from '#lib/ipc.ts';

export class UpdateState {
  release = $state<ReleaseInfo | null>(null);
  /** A check answered (with or without a release). */
  checked = $state(false);
  checking = $state(false);
  /** Why the last check got no answer ("Couldn't check for updates"). */
  error = $state<IpcError | null>(null);
  /**
   * Why "Open Download Page" opened nothing. Kept apart from `error` (WP-4.5.2 review): a page
   * that did not open is no failed check. Cleared by the next `open()` and the next `check()`.
   */
  openError = $state<IpcError | null>(null);
  /** The version the user put off with "Later" (shown again for a newer one). */
  dismissed = $state<string | null>(null);

  /** The banner shows a release the user has not put off. */
  get shown(): ReleaseInfo | null {
    return this.release && this.release.version !== this.dismissed ? this.release : null;
  }

  async check(): Promise<ReleaseInfo | null> {
    this.checking = true;
    this.error = null;
    // A new check answers for the download page too: the last one's error is stale.
    this.openError = null;
    try {
      this.release = await call(commands.updateCheck());
      this.checked = true;
      return this.release;
    } catch (e) {
      this.error = normalizeError(e);
      return null;
    } finally {
      this.checking = false;
    }
  }

  /** "Open Download Page": `false` when nothing opened (no release page; self-test runs). */
  async open(): Promise<boolean> {
    this.openError = null;
    try {
      return await call(commands.openReleasePage());
    } catch (e) {
      this.openError = normalizeError(e);
      return false;
    }
  }

  later(): void {
    this.dismissed = this.release?.version ?? null;
  }

  /** Forgets everything (tests). */
  reset(): void {
    this.release = null;
    this.checked = false;
    this.checking = false;
    this.error = null;
    this.openError = null;
    this.dismissed = null;
  }
}

export const updates = new UpdateState();
