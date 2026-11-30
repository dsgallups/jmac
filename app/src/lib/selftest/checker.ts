// A tiny runner for self-test checks: each check is timed, bounded and caught, so one failure is
// reported instead of hanging or aborting the suite.
import type { SelftestCheck, SelftestReport } from '#lib/bindings.ts';
import { CommandError } from '#lib/ipc.ts';

export class SelftestFailure extends Error {
  override name = 'SelftestFailure';
}

/** Throws a SelftestFailure with `what` unless `cond` holds. */
export function expectThat(cond: unknown, what: string): asserts cond {
  if (!cond) throw new SelftestFailure(what);
}

function describe(e: unknown): string {
  if (e instanceof CommandError) return `${e.error.kind}: ${e.error.message}`;
  if (e instanceof Error) return e.message;
  return String(e);
}

/** Resolves when `pred()` is truthy; polls every 25 ms; rejects after `timeoutMs`. */
export async function waitFor<T>(pred: () => T, timeoutMs: number, what: string): Promise<NonNullable<T>> {
  const t0 = Date.now();
  for (;;) {
    const v = pred();
    if (v) return v as NonNullable<T>;
    if (Date.now() - t0 > timeoutMs) throw new SelftestFailure(`timed out after ${timeoutMs} ms waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 25));
  }
}

/** `waitFor` for an async predicate (one call at a time). */
export async function waitForAsync<T>(pred: () => Promise<T>, timeoutMs: number, what: string): Promise<NonNullable<T>> {
  const t0 = Date.now();
  for (;;) {
    const v = await pred();
    if (v) return v as NonNullable<T>;
    if (Date.now() - t0 > timeoutMs) throw new SelftestFailure(`timed out after ${timeoutMs} ms waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 25));
  }
}

function withTimeout<T>(p: Promise<T>, ms: number, name: string): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const t = setTimeout(() => reject(new SelftestFailure(`${name} did not finish within ${ms} ms`)), ms);
    p.then(
      (v) => {
        clearTimeout(t);
        resolve(v);
      },
      (e) => {
        clearTimeout(t);
        reject(e);
      }
    );
  });
}

export class Checker {
  readonly checks: SelftestCheck[] = [];
  readonly notes: string[] = [];
  /** When the whole suite must have reported (`performance.now()` time), if bounded. */
  readonly #deadline: number | null;

  /**
   * `budgetMs` bounds the whole suite, so a slow page still reports before the app's watchdog
   * (60 s) fires: each check gets at most what is left, and once nothing is left the remaining
   * checks fail as "skipped" instead of running.
   */
  constructor(opts: { budgetMs?: number } = {}) {
    this.#deadline = opts.budgetMs === undefined ? null : performance.now() + opts.budgetMs;
  }

  /** Milliseconds left in the suite's budget (`Infinity` when unbounded). */
  remaining(): number {
    return this.#deadline === null ? Infinity : Math.max(0, this.#deadline - performance.now());
  }

  /** Runs one check; `fn` returns the detail to report. Returns whether it passed. */
  async check(name: string, fn: () => Promise<string>, timeoutMs = 10_000): Promise<boolean> {
    const t0 = performance.now();
    const left = this.remaining();
    if (left < 1) {
      this.checks.push({ name, ok: false, detail: 'skipped: the suite ran out of time', ms: 0 });
      return false;
    }
    let ok = false;
    let detail: string;
    try {
      detail = await withTimeout(fn(), Math.min(timeoutMs, Math.ceil(left)), name);
      ok = true;
    } catch (e) {
      detail = describe(e);
    }
    this.checks.push({ name, ok, detail, ms: Math.max(0, Math.round(performance.now() - t0)) });
    return ok;
  }

  report(suite: string): SelftestReport {
    return {
      suite,
      ok: this.checks.length > 0 && this.checks.every((c) => c.ok),
      checks: this.checks,
      notes: this.notes
    };
  }
}
