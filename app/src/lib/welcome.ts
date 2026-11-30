// `/welcome` decisions as pure functions (ARCHITECTURE §16.2): which onboarding failure path a
// system check or a failed install shows, and what "the game engine" (the onboarding set, §8.3)
// is. Each failure path has copy (`strings/en.json` "welcome.failure") and exactly one action.
import type { ArtifactView, CoreError, DoctorReport, IpcError, JobId } from '#lib/bindings.ts';
import type { JobUi } from '#lib/reduce.ts';

/** The defined failure paths: §16.2's six, plus a job interrupted by a crash (Resume). */
export type FailureKind = 'macos' | 'apfs' | 'rosetta' | 'lowSpace' | 'network' | 'pruned' | 'interrupted';

/** What a failure path's one button does. */
export type FailureAction = 'checkAgain' | 'installRosetta' | 'openStorage' | 'retry' | 'checkForUpdates';

export const FAILURE_ACTION: Record<FailureKind, FailureAction> = {
  macos: 'checkAgain',
  apfs: 'checkAgain',
  rosetta: 'installRosetta',
  lowSpace: 'openStorage',
  network: 'retry',
  pruned: 'checkForUpdates',
  interrupted: 'retry'
};

/** Where a failure came from: the system check, or a job (then `job` names it). */
export type Failure = {
  kind: FailureKind;
  /** The core's own sentence (shown under the copy, and in "Copy diagnostics"). */
  detail: string;
  /** Low space: what is needed and what is free, in bytes, when known. */
  required: number | null;
  available: number | null;
  job: JobId | null;
};

/** Doctor check ids that block onboarding, in the order they are reported (refusals first). */
export const BLOCKING_CHECKS: ReadonlyArray<[string, FailureKind]> = [
  ['macos', 'macos'],
  ['apfs', 'apfs'],
  ['rosetta', 'rosetta'],
  ['space', 'lowSpace'],
  ['network', 'network']
];

function failure(kind: FailureKind, detail: string, job: JobId | null = null): Failure {
  return { kind, detail, required: null, available: null, job };
}

/** The checks `/welcome` shows in plain words (M4.5 G31), in this order; the rest go under Details. */
export const PLAIN_CHECKS = ['macos', 'rosetta', 'apfs', 'space'] as const;

export type PlainCheckId = (typeof PLAIN_CHECKS)[number];

/** One plain line of the system check. */
export type PlainCheck = { id: PlainCheckId; status: 'ok' | 'warn' | 'fail'; text: string };

/** Each plain check's copy (`strings/en.json` "firstRun.check"). */
export type PlainCopy = {
  macos: { ok: string; okUnknown: string; unknown: string; fail: string; failOld: string };
  rosetta: { ok: string; warn: string; fail: string };
  apfs: { ok: string; warn: string; fail: string };
  space: { ok: string; warn: string; unknown: string; fail: string };
};

/** The major version of `AppInfo.macos` (`26.1` → 26), or `null` when it is not a version. */
function macosMajor(macos: string | null): number | null {
  const m = /^(\d+)(\.|$)/.exec(macos ?? '');
  return m ? Number(m[1]) : null;
}

/**
 * What a new user acts on (M4.5 G31): the macOS version, Rosetta, the disk's format and free
 * space, in plain words, from the doctor's verdicts (its own sentences stay under Details). A
 * warning on `macos` is about graphics checks (canaries), nothing to act on here, so it reads as
 * fine, except the doctor's `unreadable: …` warning, where no version was read and nothing was
 * checked: that one says so. The same `unreadable: …` warning on `space` (free space could not
 * be read) says that, not "getting low". A `macos` failure is "too old" only for a version below 15 (which
 * `LSMinimumSystemVersion` keeps from opening the app at all); otherwise the build is known
 * broken for what is installed, and a newer wintomac may fix it. A check the report lacks is left
 * out. `macos` is `AppInfo.macos`.
 */
export function plainChecks(r: DoctorReport, copy: PlainCopy, macos: string | null): PlainCheck[] {
  const out: PlainCheck[] = [];
  for (const id of PLAIN_CHECKS) {
    const c = r.checks.find((x) => x.id === id);
    if (!c) continue;
    if (id === 'macos') {
      if (c.status === 'fail') {
        const major = macosMajor(macos);
        out.push({ id, status: 'fail', text: major !== null && major < 15 ? copy.macos.failOld : copy.macos.fail });
      } else if (c.status === 'warn' && c.message.startsWith('unreadable')) {
        out.push({ id, status: 'warn', text: copy.macos.unknown });
      } else {
        out.push({ id, status: 'ok', text: macos ? copy.macos.ok.replace('{version}', macos) : copy.macos.okUnknown });
      }
    } else if (id === 'space' && c.status === 'warn' && c.message.startsWith('unreadable')) {
      out.push({ id, status: 'warn', text: copy.space.unknown });
    } else {
      out.push({ id, status: c.status, text: copy[id][c.status] });
    }
  }
  return out;
}

/** The first failing blocking check of a system check, or `null` when setup can go on. */
export function doctorFailure(r: DoctorReport): Failure | null {
  for (const [id, kind] of BLOCKING_CHECKS) {
    const c = r.checks.find((x) => x.id === id && x.status === 'fail');
    if (c) return failure(kind, c.message);
  }
  return null;
}

/** Whether a report has a failing check that is none of the defined paths (shown, not blocking). */
export function otherFailures(r: DoctorReport): string[] {
  const known = new Set(BLOCKING_CHECKS.map(([id]) => id));
  return r.checks.filter((c) => c.status === 'fail' && !known.has(c.id)).map((c) => c.message);
}

/**
 * The failure path of a job's error: no space → Storage; network or timeout → Retry (the
 * download resumes from its `.part` file); a sha mismatch or 404 on every URL → "no longer
 * available, update wintomac" (§24); an interruption without an error (wintomac quit) → Resume.
 * `null` for any other error, which the generic error copy covers.
 */
export function errorFailure(e: CoreError | IpcError | null, job: JobId | null, interrupted: boolean): Failure | null {
  if (!e) return interrupted ? failure('interrupted', '', job) : null;
  switch (e.kind) {
    case 'noSpace': {
      const f = failure('lowSpace', e.message, job);
      f.required = e.space?.required ?? null;
      f.available = e.space?.available ?? null;
      return f;
    }
    case 'network':
    case 'timeout':
      return failure('network', e.message, job);
    case 'integrity':
    case 'notFound':
      return failure('pruned', e.message, job);
    default:
      return interrupted ? failure('interrupted', e.message, job) : null;
  }
}

/** The failure path of a failed or interrupted job, `null` while it runs or after it succeeded. */
export function jobFailure(j: JobUi): Failure | null {
  if (j.status === 'failed') return errorFailure(j.error, j.id, false);
  if (j.status === 'interrupted') return errorFailure(j.error, j.id, true);
  return null;
}

/** The game engine: the onboarding set (§8.3) as the catalog lists it. */
export type EngineSet = {
  items: ArtifactView[];
  missing: ArtifactView[];
  /** Bytes of everything in the set, and of what is still missing. */
  size: number;
  missingSize: number;
  /** Distinct licences, for "Licences" under the install step. */
  licences: string[];
};

export function isInstalled(a: ArtifactView): boolean {
  return a.state === 'installed' || a.state === 'userImported';
}

export function engineSet(artifacts: ArtifactView[]): EngineSet {
  const items = artifacts.filter((a) => a.onboarding);
  const missing = items.filter((a) => !isInstalled(a));
  const sum = (xs: ArtifactView[]) => xs.reduce((t, a) => t + (a.size ?? 0), 0);
  return {
    items,
    missing,
    size: sum(items),
    missingSize: sum(missing),
    licences: [...new Set(items.map((a) => a.licence))].sort()
  };
}

/**
 * The engine is ready when the catalog lists an onboarding set and all of its runtimes and renderers
 * are installed. Components (Valve's `SteamSetup.exe`) are fetched best effort by the job
 * (`onboard.rs::best_effort`): one that failed costs its feature, the Steam client, not the engine.
 */
export function engineReady(artifacts: ArtifactView[]): boolean {
  const engine = engineSet(artifacts).items.filter((a) => a.kind !== 'component');
  return engine.length > 0 && engine.every(isInstalled);
}

/** Combined progress of several jobs, weighted by `weights` (bytes); whole percent or `null`. */
export function combinedPercent(jobs: Array<{ job: JobUi | undefined; weight: number }>): number | null {
  let done = 0;
  let total = 0;
  let known = false;
  for (const { job, weight } of jobs) {
    const w = weight > 0 ? weight : 1;
    total += w;
    if (!job) continue;
    if (job.status === 'succeeded') {
      done += w;
      known = true;
    } else if (job.total && job.total > 0) {
      done += w * Math.min(1, job.done / job.total);
      known = true;
    }
  }
  if (!known || total === 0) return null;
  return Math.max(0, Math.min(100, Math.floor((done / total) * 100)));
}
