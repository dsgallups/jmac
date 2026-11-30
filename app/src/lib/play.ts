// The Play state machine of `/game/[id]` (ARCHITECTURE §16.2):
//
//   Get → Installing 42% → Preparing… → Play → Starting… → Running (Stop) → Play
//
// as a pure function of what the core reported: the game's summary (`GameState`), its jobs (the
// ones the core names it on, `gameJobs`), its sessions (`SessionEvent`s reduced in `core.ui`),
// and the command the user just sent and the core has not answered yet. Truth lives in Rust:
// nothing here moves a game forward on its own, so a reload rebuilds the same phase.
import type { GameModeState, GameSummary, JobId, JobKindTag, SessionId } from '#lib/bindings.ts';
import { isActive, type JobUi, type SessionUi } from '#lib/reduce.ts';

export type PlayPhase =
  /** A Steam title that is not installed: Get starts the install. */
  | { kind: 'get' }
  /** Linux-only (M8): nothing to press yet. */
  | { kind: 'unsupported' }
  | { kind: 'installing'; job: JobId | null; percent: number | null }
  /** The files are down; the install job (or a job of its own) gets the game ready. */
  | { kind: 'preparing'; job: JobId | null }
  /** The install stopped (wintomac quit, the network dropped, the disk filled): Resume. */
  | { kind: 'interrupted'; job: JobId }
  /** The install failed: Try Again (with the error's copy). */
  | { kind: 'failed'; job: JobId }
  | { kind: 'play'; attention: boolean }
  | { kind: 'starting'; session: SessionId | null }
  | { kind: 'running'; session: SessionId | null; gameMode: GameModeState | null }
  | { kind: 'stopping'; session: SessionId | null }
  /** Its library folder's drive is not connected. */
  | { kind: 'unavailable' };

export type PlayPhaseKind = PlayPhase['kind'];

/** A command the user sent that the core has not answered yet. */
export type Pending = 'install' | 'play' | null;

export type PlayInput = {
  game: GameSummary;
  /** This game's jobs, oldest first. */
  jobs: JobUi[];
  /** This game's sessions, oldest first. */
  sessions: SessionUi[];
  pending: Pending;
};

/** Jobs that bring a game's files onto the Mac. */
export const INSTALL_KINDS: ReadonlySet<JobKindTag> = new Set<JobKindTag>(['steamInstall', 'steamUpdate', 'steamAdopt', 'runInstaller']);

/** Jobs that get an installed game ready (its own settings and saves, its redistributables, a scan). */
export const PREPARE_KINDS: ReadonlySet<JobKindTag> = new Set<JobKindTag>([
  'installRedists',
  'createPrefix',
  'scanGame',
  'migrateSaves',
  'resetPrefix',
  'rollbackPrefix',
  'steamVerify'
]);

/**
 * Steps of an install job that come after the download (ARCHITECTURE §12.2 steps 6–8: verify,
 * dependencies, adopt, routing). An install job whose current step or phase is one of these shows
 * "Preparing…" (contract-changes CCR-3.5-3 asks WP-3.1 to label its steps from this list).
 */
export const PREPARING_STEPS: ReadonlySet<string> = new Set([
  'verify',
  'dependencies',
  'redists',
  'redistributables',
  'adopt',
  'acf',
  'scan',
  'prepare',
  'settings',
  'snapshot'
]);

function preparingStep(j: JobUi): boolean {
  const step = j.stepLabel.trim().toLowerCase();
  const phase = j.phase.trim().toLowerCase();
  return PREPARING_STEPS.has(step) || (step === '' && PREPARING_STEPS.has(phase));
}

/** A job's overall progress across its steps, in whole percent; `null` when nothing is known. */
export function overallPercent(j: JobUi): number | null {
  if (j.status === 'succeeded') return 100;
  const frac = j.total !== null && j.total > 0 ? Math.max(0, Math.min(1, j.done / j.total)) : null;
  if (j.of > 0 && j.step > 0) {
    const p = (j.step - 1 + (frac ?? 0)) / j.of;
    return Math.max(0, Math.min(99, Math.floor(p * 100)));
  }
  return frac === null ? null : Math.min(99, Math.floor(frac * 100));
}

function liveSession(sessions: SessionUi[]): SessionUi | undefined {
  // Warming is speculative (§11.5): the server is up, nothing is launched, Play still shows.
  return sessions.filter((s) => s.state.state !== 'exited' && s.state.state !== 'warming').at(-1);
}

/** The phase to show. */
export function playPhase(i: PlayInput): PlayPhase {
  const s = liveSession(i.sessions);
  if (s) {
    switch (s.state.state) {
      case 'starting':
      case 'waitingWindow':
        return { kind: 'starting', session: s.id };
      case 'running':
        return { kind: 'running', session: s.id, gameMode: s.state.gameMode };
      case 'stopping':
        return { kind: 'stopping', session: s.id };
    }
  }
  if (i.pending === 'play') return { kind: 'starting', session: null };

  const active = i.jobs.filter(isActive).at(-1);
  if (active?.kind && INSTALL_KINDS.has(active.kind)) {
    return preparingStep(active) ? { kind: 'preparing', job: active.id } : { kind: 'installing', job: active.id, percent: overallPercent(active) };
  }
  if (active?.kind && PREPARE_KINDS.has(active.kind)) return { kind: 'preparing', job: active.id };
  if (i.pending === 'install') return { kind: 'installing', job: null, percent: null };

  const lastInstall = i.jobs.filter((j) => j.kind !== null && INSTALL_KINDS.has(j.kind)).at(-1);
  switch (i.game.state) {
    case 'running':
      // A session this window did not see start (the CLI, or before a reload): no Stop target.
      return { kind: 'running', session: null, gameMode: null };
    case 'installing':
      return { kind: 'installing', job: null, percent: null };
    case 'unavailable':
      return { kind: 'unavailable' };
    case 'needsAttention':
      return { kind: 'play', attention: true };
    case 'installed':
      return { kind: 'play', attention: false };
    case 'notInstalled':
      if (lastInstall?.status === 'interrupted') return { kind: 'interrupted', job: lastInstall.id };
      if (lastInstall?.status === 'failed') return { kind: 'failed', job: lastInstall.id };
      // The job finished; the library has not answered with the new state yet.
      if (lastInstall?.status === 'succeeded') return { kind: 'preparing', job: lastInstall.id };
      return i.game.linuxOnly ? { kind: 'unsupported' } : { kind: 'get' };
  }
}

/** Whether the phase's button does something (the rest are progress labels). */
export function actionable(p: PlayPhase): boolean {
  switch (p.kind) {
    case 'get':
    case 'interrupted':
    case 'failed':
    case 'play':
      return true;
    case 'running':
      return p.session !== null;
    default:
      return false;
  }
}

/**
 * The library tile's state chip for a phase: the coarse `GameState` copy, or the live phase while
 * something happens (Installing 42%, Preparing…, Starting…, Running).
 */
export function busy(p: PlayPhase): boolean {
  return p.kind === 'installing' || p.kind === 'preparing' || p.kind === 'starting' || p.kind === 'running' || p.kind === 'stopping';
}
