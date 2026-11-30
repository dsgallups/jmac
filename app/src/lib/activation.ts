// "When the app becomes active again" (WP-4.5.2, G5): after "Install Rosetta" the user answers
// macOS's own window, then comes back to wintomac, which checks again by itself. The window gets
// focus (and the page becomes visible) when the app is activated.

/** Calls `fn` each time the window becomes active again; returns the remover. */
export function onAppActive(fn: () => void): () => void {
  if (typeof window === 'undefined') return () => {};
  const focus = () => fn();
  const visible = () => {
    if (document.visibilityState === 'visible') fn();
  };
  window.addEventListener('focus', focus);
  document.addEventListener('visibilitychange', visible);
  return () => {
    window.removeEventListener('focus', focus);
    document.removeEventListener('visibilitychange', visible);
  };
}

/** How long a [`recheckUntil`] watch lives at most. */
export const RECHECK_FOR_MS = 15 * 60_000;
/** How often it also checks by itself while macOS installs (Rosetta takes a minute or two). */
export const RECHECK_POLL_MS = 10_000;
/** For how long after the start it checks by itself. */
export const RECHECK_POLL_FOR_MS = 3 * 60_000;

/**
 * Runs `check` each time the app is active again, and every `pollMs` for the first `pollForMs`
 * (none when `pollMs` is 0), until it answers `true` or `forMs` passed; never two at once.
 * Returns the remover, which a page calls when it goes away.
 */
export function recheckUntil(
  check: () => Promise<boolean>,
  { forMs = RECHECK_FOR_MS, pollMs = RECHECK_POLL_MS, pollForMs = RECHECK_POLL_FOR_MS } = {}
): () => void {
  if (typeof window === 'undefined') return () => {};
  const started = Date.now();
  let running = false;
  let stopped = false;
  const run = () => {
    if (stopped || running) return;
    running = true;
    check().then(
      (done) => {
        running = false;
        if (done) stop();
      },
      () => {
        running = false;
      }
    );
  };
  const off = onAppActive(run);
  const poll =
    pollMs > 0 && pollForMs > 0
      ? setInterval(() => {
          if (Date.now() - started >= pollForMs) clearInterval(poll);
          else run();
        }, pollMs)
      : undefined;
  const end = setTimeout(() => stop(), forMs);
  function stop() {
    if (stopped) return;
    stopped = true;
    off();
    if (poll !== undefined) clearInterval(poll);
    clearTimeout(end);
  }
  return stop;
}
