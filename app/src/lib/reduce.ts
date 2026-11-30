// The UI's view of the core: a Snapshot (from `subscribe`) with CoreEvents reduced onto it
// (ARCHITECTURE §16.3 "One event bus"). Pure functions, so they are tested without a webview; the
// store in core.svelte.ts holds the result in $state. Truth lives in Rust: nothing here invents
// state the core did not report.
import type {
  ArtifactId,
  CoreError,
  CoreEvent,
  GameId,
  JobId,
  JobKindTag,
  JobView,
  Notice,
  ProgressUnit,
  RendererId,
  SessionId,
  SessionState,
  SessionView,
  Snapshot,
  SteamStatus,
  ValidationReport
} from '#lib/bindings.ts';
import { percent } from '#lib/format.ts';

export type JobStatus = 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled' | 'interrupted';

export type JobUi = {
  id: JobId;
  kind: JobKindTag | null;
  /** The game the core says the job works on (`JobKind::game`, CCR-3.5-2). */
  game: GameId | null;
  /** The core's own name for the job (ids, paths): the CLI's. Never shown (`title` is). */
  label: string;
  /** The job in plain words (`JobEvent.started.title`, `JobView.title`): what a row shows. */
  title: string;
  status: JobStatus;
  step: number;
  of: number;
  /** The step's key (`template`, `canaries`, an artifact id), for logic only. */
  stepLabel: string;
  /** The step in plain words, empty when the core has none (`JobEvent.step.title`). */
  stepTitle: string;
  done: number;
  total: number | null;
  /** What `done`/`total` count; known only from a snapshot (progress events carry no unit). */
  unit: ProgressUnit | null;
  phase: string;
  error: CoreError | null;
  retryable: boolean;
  elapsedMs: number | null;
  /**
   * Interrupted for a running game ("Pause downloads while playing", decision 17): it continues
   * by itself when the last game ends (`JobView.held`, `JobEvent::Interrupted.held`).
   */
  held: boolean;
};

export type SessionUi = {
  id: SessionId;
  game: GameId | null;
  title: string;
  state: SessionState;
  /** Last frame times, thousandths of a millisecond. */
  p50Milli: number | null;
  p99Milli: number | null;
  /** The last renderer fallback of this session (§10.5). */
  fallback: { from: RendererId; to: RendererId; reason: string } | null;
};

/** A Play beyond `max_gui_sessions` (§7.5 "Concurrency"), as `concurrencyPrompt` reports it. */
export type ConcurrencyAsk = {
  running: SessionId[];
  runningTitles: string[];
  wanted: GameId | null;
  wantedTitle: string;
};

export type UiState = {
  contractVersion: number;
  jobs: Record<number, JobUi>;
  /** Job ids, oldest first. */
  jobOrder: number[];
  sessions: Record<string, SessionUi>;
  steam: SteamStatus | null;
  /** The live QR challenge while signing in. */
  qr: { svg: string; expiresInS: number } | null;
  /**
   * DepotDownloader's own QR (M4 contracts D6: `qrChallenge` with `source = depotDownloader`): a
   * download asks the user to approve it with the Steam app. Not a sign-in, so it never lands in
   * `qr`. The event names no job, so `job` is the Steam download that was running when it came,
   * if there was exactly one: the QR goes when that job ends or stops (`interrupted`, a pause
   * included). With no such job it goes once no Steam download is left running
   * (contract-changes "M4: WP-4.8" R11 asks for the job id).
   */
  downloadQr: { svg: string; expiresInS: number; job: JobId | null } | null;
  /** Why the last sign-in ended without an account, until the next one starts. */
  signInError: string | null;
  /** "Stop X and start Y?": the last Play the session limit refused, until it is answered. */
  concurrency: ConcurrencyAsk | null;
  notices: Notice[];
  /**
   * The core refuses writing jobs because the disk is full (`coreReadOnly`, M4 contracts C9): set
   * by the snapshot's notices and by the notice event. Dismissing the notice in the notice bar
   * leaves it set; only a new snapshot clears it (contract-changes "M4: WP-4.8" R10 asks for an
   * event when the core leaves read-only).
   */
  readOnly: boolean;
  /** Bumped on every library change: pages that list games refetch. */
  libraryRev: number;
  /** Bumped on every artifact change: the engines page refetches. */
  artifactsRev: number;
  /** Template validation reports (`artifact validated`), by template id. */
  validations: Record<string, ValidationReport>;
  /** Integrity problems the core found, by artifact (cleared when it is installed again). */
  integrity: Record<ArtifactId, string>;
  /** Bumped when a game's art arrives. */
  artRev: number;
  /** Bumped when a session ends (`exited`): a game page refetches its last session (§16.2). */
  sessionsEndedRev: number;
  /** Events reduced since the snapshot. */
  events: number;
};

/** Notices kept (newest last). */
export const MAX_NOTICES = 20;

export function emptyState(): UiState {
  return {
    contractVersion: 0,
    jobs: {},
    jobOrder: [],
    sessions: {},
    steam: null,
    qr: null,
    downloadQr: null,
    signInError: null,
    concurrency: null,
    notices: [],
    readOnly: false,
    libraryRev: 0,
    artifactsRev: 0,
    validations: {},
    integrity: {},
    artRev: 0,
    sessionsEndedRev: 0,
    events: 0
  };
}

function jobFromView(v: JobView): JobUi {
  const j = newJob(v.id, v.kind, v.label);
  j.title = v.title;
  j.game = v.game ?? null;
  switch (v.state.state) {
    case 'queued':
      j.status = 'queued';
      break;
    case 'running':
      j.status = 'running';
      j.step = v.state.step;
      j.of = v.state.of;
      j.done = v.state.progress.done;
      j.total = v.state.progress.total;
      j.unit = v.state.progress.unit;
      j.phase = v.state.progress.phase;
      break;
    case 'succeeded':
      j.status = 'succeeded';
      break;
    case 'failed':
      j.status = 'failed';
      j.error = v.state.error;
      j.retryable = v.state.retryable;
      break;
    case 'cancelled':
      j.status = 'cancelled';
      break;
    case 'interrupted':
      j.status = 'interrupted';
      j.error = v.state.error;
      j.retryable = true;
      j.held = v.held ?? false;
      break;
  }
  return j;
}

function newJob(id: JobId, kind: JobKindTag | null, label: string): JobUi {
  return {
    id,
    kind,
    game: null,
    label,
    title: '',
    status: 'running',
    step: 0,
    of: 0,
    stepLabel: '',
    stepTitle: '',
    done: 0,
    total: null,
    unit: null,
    phase: '',
    error: null,
    retryable: false,
    elapsedMs: null,
    held: false
  };
}

function sessionFromView(v: SessionView): SessionUi {
  return { id: v.id, game: v.game, title: v.title, state: v.state, p50Milli: null, p99Milli: null, fallback: null };
}

export function fromSnapshot(s: Snapshot): UiState {
  const st = emptyState();
  st.contractVersion = s.contractVersion;
  for (const v of s.jobs) {
    st.jobs[v.id] = jobFromView(v);
    st.jobOrder.push(v.id);
  }
  for (const v of s.sessions) st.sessions[v.id] = sessionFromView(v);
  st.steam = s.steam;
  st.notices = s.notices.slice(-MAX_NOTICES);
  st.readOnly = s.notices.some((n) => n.code === 'coreReadOnly');
  return st;
}

/** The job, created if the snapshot did not have it (an event can race the snapshot). */
function job(st: UiState, id: JobId): JobUi {
  let j = st.jobs[id];
  if (!j) {
    j = newJob(id, null, '');
    st.jobs[id] = j;
    st.jobOrder.push(id);
  }
  return j;
}

function session(st: UiState, id: SessionId, game: GameId | null): SessionUi {
  let s = st.sessions[id];
  if (!s) {
    s = { id, game, title: '', state: { state: 'starting' }, p50Milli: null, p99Milli: null, fallback: null };
    st.sessions[id] = s;
  }
  return s;
}

/**
 * A job that ended (done, failed or cancelled) has no current step: it reads as a snapshot taken
 * now would show it (`jobFromView` keeps no step for a terminal state), so `/downloads` never
 * labels a finished job "Step 3 of 4 · …" (block 7 of the M3 sitting). An interrupted job keeps
 * where it stopped, with its progress, until it is resumed.
 */
function ended(j: JobUi): void {
  j.held = false;
  j.step = 0;
  j.of = 0;
  j.stepLabel = '';
  j.stepTitle = '';
  j.phase = '';
}

/**
 * A step or progress report means the job runs. `job_resume` emits no new `started`, so this is
 * also how an interrupted job comes back; a finished job never reports again (the core flushes
 * progress before its terminal event).
 */
function running(j: JobUi): void {
  if (j.status === 'queued' || j.status === 'interrupted') {
    j.status = 'running';
    j.error = null;
    j.retryable = false;
    j.held = false;
  }
}

/** Jobs that download a Steam title, the ones DepotDownloader's QR belongs to. */
const STEAM_DOWNLOADS: ReadonlySet<string> = new Set(['steamInstall', 'steamUpdate', 'steamVerify']);

const isSteamDownload = (j: JobUi) => j.kind !== null && STEAM_DOWNLOADS.has(j.kind);

/** The Steam download a DepotDownloader QR belongs to: the one running now, if only one is. */
function qrJob(st: UiState): JobId | null {
  const running = Object.values(st.jobs).filter((j) => isSteamDownload(j) && isActive(j));
  return running.length === 1 ? (running[0]?.id ?? null) : null;
}

/**
 * A Steam download ended or stopped: the QR goes if it was that job's, or, when the QR names no
 * job, once no Steam download is left running. Another title's download ending leaves it.
 */
function downloadEnded(st: UiState, j: JobUi): void {
  const qr = st.downloadQr;
  if (!qr || !isSteamDownload(j)) return;
  const done = qr.job !== null ? qr.job === j.id : !Object.values(st.jobs).some((x) => isSteamDownload(x) && isActive(x));
  if (done) st.downloadQr = null;
}

/** Reduces one event onto `st` (mutating it; with a $state proxy that updates the UI). */
export function applyEvent(st: UiState, ev: CoreEvent): void {
  st.events += 1;
  switch (ev.type) {
    case 'job': {
      const j = job(st, ev.job);
      switch (ev.kind) {
        case 'started':
          j.kind = ev.jobKind;
          j.game = ev.game ?? null;
          j.label = ev.label;
          j.title = ev.title;
          j.status = 'running';
          j.error = null;
          j.held = false;
          break;
        case 'progress':
          j.done = ev.done;
          j.total = ev.total;
          j.phase = ev.phase;
          running(j);
          break;
        case 'step':
          // Progress is per step (`Progress`: "within the current step"): a new step starts at 0,
          // so a step's leftover 100% never shows as progress of the next one.
          if (ev.step !== j.step) j.done = 0;
          j.step = ev.step;
          j.of = ev.of;
          j.stepLabel = ev.label;
          j.stepTitle = ev.title;
          running(j);
          break;
        case 'finished':
          j.status = 'succeeded';
          j.elapsedMs = ev.elapsed;
          if (j.total !== null) j.done = j.total;
          ended(j);
          downloadEnded(st, j);
          break;
        case 'failed':
          j.status = 'failed';
          j.error = ev.error;
          j.retryable = ev.retryable;
          ended(j);
          downloadEnded(st, j);
          break;
        case 'cancelled':
          j.status = 'cancelled';
          ended(j);
          downloadEnded(st, j);
          break;
        case 'interrupted':
          j.status = 'interrupted';
          j.error = ev.error;
          j.retryable = true;
          j.held = ev.held ?? false;
          downloadEnded(st, j);
          break;
      }
      return;
    }
    case 'session': {
      // Names no one session: the Play that raised it failed `conflict` with the same facts.
      if (ev.kind === 'concurrencyPrompt') {
        st.concurrency = {
          running: ev.running,
          runningTitles: ev.runningTitles,
          wanted: ev.wanted,
          wantedTitle: ev.wantedTitle
        };
        return;
      }
      const s = session(st, ev.session, ev.kind === 'state' ? ev.game : null);
      switch (ev.kind) {
        case 'state':
          s.state = ev.state;
          if (ev.game) s.game = ev.game;
          break;
        case 'gameMode':
          if (s.state.state === 'running') s.state = { state: 'running', gameMode: ev.gameMode };
          break;
        case 'frame':
          s.p50Milli = ev.p50Milli;
          s.p99Milli = ev.p99Milli;
          break;
        case 'exited':
          s.state = { state: 'exited', outcome: ev.outcome };
          st.sessionsEndedRev += 1;
          break;
        case 'fallbackAdvanced':
          s.fallback = { from: ev.from, to: ev.to, reason: ev.reason };
          break;
      }
      return;
    }
    case 'library':
      if (ev.kind === 'artReady') st.artRev += 1;
      else st.libraryRev += 1;
      return;
    case 'artifact':
      switch (ev.kind) {
        case 'validated':
          st.validations[ev.report.template] = ev.report;
          break;
        case 'integrityProblem':
          st.integrity[ev.artifact] = ev.detail;
          break;
        case 'installed':
          delete st.integrity[ev.artifact.id];
          break;
        case 'removed':
          delete st.integrity[ev.artifact];
          break;
      }
      st.artifactsRev += 1;
      return;
    case 'steam':
      switch (ev.kind) {
        case 'qrChallenge':
          if (ev.source === 'depotDownloader') {
            st.downloadQr = { svg: ev.svg, expiresInS: ev.expiresInS, job: st.downloadQr?.job ?? qrJob(st) };
            break;
          }
          st.qr = { svg: ev.svg, expiresInS: ev.expiresInS };
          st.signInError = null;
          break;
        case 'qrRotated':
          break;
        case 'signedIn':
          st.qr = null;
          st.signInError = null;
          if (st.steam) {
            st.steam.signedIn = true;
            st.steam.persona = ev.persona;
          }
          break;
        case 'clientState':
          if (st.steam) st.steam.clientState = ev.state;
          break;
        case 'needsReauth':
          if (st.steam) st.steam.signedIn = false;
          break;
        case 'signedOut':
          st.qr = null;
          if (st.steam) {
            st.steam.signedIn = false;
            st.steam.persona = null;
          }
          break;
        case 'signInFailed':
          st.qr = null;
          st.signInError = ev.reason;
          break;
      }
      return;
    case 'notice':
      if (ev.code === 'coreReadOnly') st.readOnly = true;
      st.notices.push({ level: ev.level, code: ev.code, message: ev.message });
      if (st.notices.length > MAX_NOTICES) st.notices.splice(0, st.notices.length - MAX_NOTICES);
      return;
  }
}

/** Whether a job is still going (queued or running). */
export function isActive(j: JobUi): boolean {
  return j.status === 'running' || j.status === 'queued';
}

/** Every job, oldest first. */
export function jobList(st: UiState): JobUi[] {
  return st.jobOrder.map((id) => st.jobs[id]).filter((j): j is JobUi => !!j);
}

/** Jobs that are still going (the sidebar badge; the Dock badge counts the same in Rust). */
export function activeJobs(st: UiState): JobUi[] {
  return jobList(st).filter(isActive);
}

/** A job's progress in whole percent (100 once it succeeded), `null` when unknown. */
export function jobPercent(j: JobUi): number | null {
  if (j.status === 'succeeded') return 100;
  return percent(j.done, j.total);
}
