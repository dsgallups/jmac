// `/downloads` decisions as pure functions: which failure path a failed or interrupted job shows
// (ARCHITECTURE §16.2's paths for jobs: low space, no network or a dropped connection, a pruned
// upstream asset, an interruption, a pause for a running game) and the one action it offers.
import type { JobId, JobKindTag } from '#lib/bindings.ts';
import type { JobUi } from '#lib/reduce.ts';
import { strings, type Copy } from '#lib/strings/index.ts';
import { jobFailure, type Failure, type FailureKind } from '#lib/welcome.ts';

/** What a job failure's one button does. */
export type JobFailureAction = 'openStorage' | 'resume' | 'restart' | 'checkForUpdates';

export type JobFailurePath = {
  failure: Failure;
  copy: Copy;
  action: JobFailureAction;
  /** Paused for a running game: it continues by itself when the last game ends (decision 17). */
  held: boolean;
};

type JobFailureKind = Extract<FailureKind, 'lowSpace' | 'network' | 'pruned' | 'interrupted'>;

const COPY: Record<JobFailureKind | 'held', Copy> = strings.downloads.failure;

/**
 * The failure path of a job, or `null` when it runs, succeeded, or failed with an error none of
 * the paths covers (then the generic error copy shows). `canRestart` says whether this window can
 * start a failed job again (`joborigins`): a network failure of a job it cannot restart falls
 * back to the generic copy, because "Retry" would do nothing.
 */
export function jobFailurePath(j: JobUi, canRestart: (id: JobId) => boolean): JobFailurePath | null {
  const f = jobFailure(j);
  if (!f) return null;
  const interrupted = j.status === 'interrupted';
  const path = (copy: Copy, action: JobFailureAction): JobFailurePath => ({ failure: f, copy, action, held: false });
  switch (f.kind) {
    case 'lowSpace':
      return path(COPY.lowSpace, 'openStorage');
    case 'network':
      if (interrupted) return path(COPY.network, 'resume');
      return canRestart(j.id) ? path(COPY.network, 'restart') : null;
    case 'pruned':
      return path(COPY.pruned, 'checkForUpdates');
    case 'interrupted':
      // Held for a running game (dialog 7): "Resume now" is a Resume by hand.
      return j.held ? { ...path(COPY.held, 'resume'), held: true } : path(COPY.interrupted, 'resume');
    default:
      return null;
  }
}

/** The status a job row shows: "Paused while you play" for a job held for a running game. */
export function jobStatusText(j: Pick<JobUi, 'status' | 'held'>): string {
  return j.status === 'interrupted' && j.held ? strings.downloads.status.held : strings.downloads.status[j.status];
}

/** Jobs that open small test windows (the canary-window copy, ARCHITECTURE §16.2 `/welcome`). */
export const GRAPHICS_CHECK_KINDS: ReadonlySet<JobKindTag> = new Set<JobKindTag>(['runCanaries', 'buildTemplate', 'onboard']);

/** What Pause stops and Resume continues: the core's `jobs::pausable` (CCR-1.9-3). */
export const PAUSABLE_KINDS: ReadonlySet<JobKindTag> = new Set<JobKindTag>(['installArtifact', 'onboard', 'steamInstall', 'steamUpdate']);

/**
 * A job's title once it is done: the core titles jobs as they run ("Installing the game engine",
 * "Installing Fallout Shelter"), so a Done row would still say "Installing…" (block 8 of the M3
 * sitting). The first word takes its finished form from the catalog (`downloads.finishedVerbs`), a
 * trailing ellipsis goes, and a title whose first word is not listed stays as the core wrote it.
 */
export function finishedLabel(label: string): string {
  const text = label.replace(/(?:…|\.\.\.)\s*$/, '').trimEnd();
  const m = /^(\S+)(.*)$/s.exec(text);
  if (!m) return label;
  const verbs = strings.downloads.finishedVerbs as Record<string, string>;
  const done = verbs[m[1] as string];
  return done ? `${done}${m[2] ?? ''}` : label;
}

/**
 * The title a job row shows: the core's title in plain words (never its label, which names ids
 * and paths, contract-changes "M4.5: polish" item 1), in its finished wording once it succeeded.
 * A job an event announced before its `started` has no title yet: "Working…".
 */
export function jobTitle(j: Pick<JobUi, 'title' | 'status'>): string {
  const title = j.title.trim() || strings.downloads.untitled;
  return j.status === 'succeeded' ? finishedLabel(title) : title;
}

/**
 * Where a job is, in plain words: the step's title, else the phase's (`downloads.phases`: "fetch"
 * is "Downloading"); nothing for a step or phase the core gave no words for, never its key.
 */
export function jobWhere(j: Pick<JobUi, 'stepTitle' | 'phase'>): string {
  if (j.stepTitle.trim()) return j.stepTitle.trim();
  const phases = strings.downloads.phases as Record<string, string>;
  return phases[j.phase.trim().toLowerCase()] ?? '';
}
