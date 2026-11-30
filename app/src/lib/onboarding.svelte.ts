// The `/welcome` flow (ARCHITECTURE §16.2): system check → "Install the game engine" → template and
// canary progress ("Checking graphics…") → optional Steam sign-in → optional D3DMetal import.
//
// Truth lives in Rust: the controller keeps only what it asked for (the job ids it started, the
// steps the user skipped); every status comes from the core's answers and the job states reduced
// from its events (`core.ui`). After a reload it adopts the onboarding jobs still running.
//
// "Install" is one `onboard` job (§8.3): the onboarding set, then the template and its five
// canaries, so the graphics step follows that job's last steps. "Check Graphics" stays for an engine
// this window did not install: it runs the validation canaries (`canaries_run`, matrix scope).
import {
  commands,
  type ArtifactView,
  type DmgCandidate,
  type DoctorReport,
  type IpcError,
  type JobId
} from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { RECHECK_POLL_MS, recheckUntil } from '#lib/activation.ts';
import { call, normalizeError } from '#lib/ipc.ts';
import { isActive, jobPercent, type JobUi, type UiState } from '#lib/reduce.ts';
import { fmt, strings } from '#lib/strings/index.ts';
import {
  FAILURE_ACTION,
  combinedPercent,
  doctorFailure,
  engineReady,
  engineSet,
  isInstalled,
  jobFailure,
  type EngineSet,
  type Failure
} from '#lib/welcome.ts';

export type StepId = 'check' | 'engine' | 'graphics' | 'steam' | 'd3dmetal';
export type StepStatus = 'pending' | 'active' | 'done' | 'failed' | 'skipped';

export const STEPS: StepId[] = ['check', 'engine', 'graphics', 'steam', 'd3dmetal'];

/** Starts the engine install; returns the job ids. */
export type EngineStarter = () => Promise<JobId[]>;

/** The one onboarding job (§8.3, §16.2). */
export const startOnboarding: EngineStarter = async () => [(await call(commands.onboard())).job];

/** The onboarding job's steps after its artifacts: the template, then its canaries' verdicts. */
const GRAPHICS_STEPS = new Set(['template', 'canaries']);

/** What "Install Rosetta" does. */
export type RosettaAction = (w: Onboarding) => Promise<void>;

/** The removers of the "checks again when the app is active again" watches, per controller. */
const rosettaWatches = new WeakMap<Onboarding, () => void>();

/**
 * Ends the Rosetta watch of `w`. The watch also ends by itself once Rosetta passes or after
 * `RECHECK_FOR_MS`; a page that goes away may end it sooner.
 */
export function stopRosettaWatch(w: Onboarding): void {
  rosettaWatches.get(w)?.();
  rosettaWatches.delete(w);
}

/**
 * "Install Rosetta", the default action (CCR-1.9-2; WP-4.5.2, G5): `rosetta_install` opens the
 * app's x86_64 helper through LaunchServices, so macOS shows its own Rosetta install window and
 * Apple's licence, which the user answers there. wintomac then checks again each time the app is
 * active again (and, after macOS was asked, every few seconds for a few minutes, since the install
 * may end while wintomac is already in front), until Rosetta passes or the watch's time is up
 * (`recheckUntil`). `RosettaHelp`'s Terminal command stays as the fallback, also shown when the
 * helper could not be opened (a dev build has none). wintomac never installs Rosetta itself and
 * never accepts the licence for the user.
 */
export const installRosetta: RosettaAction = async (w) => {
  await showRosettaHelp(w);
  let asked = false;
  try {
    await call(commands.rosettaInstall());
    w.note = strings.recovery.rosetta.asked;
    asked = true;
  } catch (e) {
    console.warn('rosetta_install failed; showing the Terminal steps', normalizeError(e));
    w.note = strings.recovery.rosetta.noWindow;
  }
  stopRosettaWatch(w);
  const stop = recheckUntil(
    async () => {
      if (w.checking) return false;
      await w.check();
      if (w.failure?.kind === 'rosetta') return false;
      rosettaWatches.delete(w);
      if (w.note === strings.recovery.rosetta.asked || w.note === strings.recovery.rosetta.noWindow) w.note = null;
      return true;
    },
    { pollMs: asked ? RECHECK_POLL_MS : 0 }
  );
  rosettaWatches.set(w, stop);
};

/**
 * macOS's own Terminal command, which asks for Apple's licence itself (kickoff 11a, decision 1;
 * contract-changes "M4: WP-4.8" R1): `RosettaHelp`, the fallback of [`installRosetta`]. wintomac
 * never runs it and never accepts the licence for the user.
 */
export const showRosettaHelp: RosettaAction = async (w) => {
  w.rosettaHelp = true;
};

export type Nav = { goto: (url: string) => Promise<void> };

export class Onboarding {
  report = $state<DoctorReport | null>(null);
  artifacts = $state<ArtifactView[] | null>(null);
  /** Free space and reserve (`storage_report`), fetched for the low-space path. */
  storage = $state<{ free: number; reserve: number } | null>(null);
  checking = $state(false);
  busy = $state(false);
  engineJobs = $state<Array<{ id: JobId; weight: number }>>([]);
  graphicsJob = $state<JobId | null>(null);
  importJob = $state<JobId | null>(null);
  candidate = $state<DmgCandidate | null | undefined>(undefined);
  steamSkipped = $state(false);
  d3dSkipped = $state(false);
  /** The last command error, shown with its catalog copy. */
  error = $state<IpcError | null>(null);
  /**
   * The Steam card's own state: Show Code waits on Steam for a code (`steam_signin_begin`), and a
   * failure shows on the card. Before, both went through the page-wide `busy` and `error`: the
   * button only greyed out and the error appeared at the top of the page, far above the card, so
   * a slow or failed press looked like nothing happened (row 38 of the M3 sitting).
   */
  steamBusy = $state(false);
  steamError = $state<IpcError | null>(null);
  /** An answer to show (the update check's result). */
  note = $state<string | null>(null);
  /**
   * Why "Check for Updates" (the `pruned` path) got no answer: shown as "Couldn't check for
   * updates" (`UpdateFailed`), whose Try Again checks for updates again ([`retryUpdateCheck`]), not
   * the system check, and apart from `error`.
   */
  updateError = $state<IpcError | null>(null);
  /** "Install Rosetta" was pressed: the page shows how (`RosettaHelp`) until the check passes. */
  rosettaHelp = $state(false);
  /**
   * What each part of the engine downloads, as first seen while it was not installed. The catalog
   * reports an artifact's archive size until it is installed and its installed size after, so the
   * sum moved during the install (495 MB → 624 MB → 2.0 GB, M3 sitting); the card shows these.
   */
  downloadSizes = $state<Record<string, number>>({});

  #ui: () => UiState;
  #start: EngineStarter;
  #rosetta: RosettaAction;

  constructor(opts: { ui?: () => UiState; start?: EngineStarter; rosetta?: RosettaAction } = {}) {
    this.#ui = opts.ui ?? (() => core.ui);
    this.#start = opts.start ?? startOnboarding;
    this.#rosetta = opts.rosetta ?? installRosetta;
  }

  job(id: JobId | null): JobUi | undefined {
    return id === null ? undefined : this.#ui().jobs[id];
  }

  get engine(): EngineSet | null {
    return this.artifacts ? engineSet(this.artifacts) : null;
  }

  get engineReady(): boolean {
    return this.artifacts !== null && engineReady(this.artifacts);
  }

  /** A part's download size when known (`downloadSizes`), else what the catalog reports now. */
  partSize(a: ArtifactView): number | null {
    return this.downloadSizes[a.id] ?? a.size;
  }

  /**
   * The engine's one download size: the sum of what each part downloads, fixed once seen, so the
   * card says the same before, during and after the install. `null` when no part was ever seen
   * missing (the engine was installed before this window opened).
   */
  get downloadSize(): number | null {
    const items = this.engine?.items ?? [];
    const known = items.filter((a) => this.downloadSizes[a.id] !== undefined);
    if (known.length === 0) return null;
    return known.reduce((t, a) => t + (this.downloadSizes[a.id] ?? 0), 0);
  }

  /**
   * How many engine jobs have ended. Each end changes what is installed, so `/welcome` reads the
   * artifact list again (`load`) on every change of this count, whatever `artifact` events came
   * before (row 38 of the M3 sitting: a finished onboarding sat at "Installing… 100%"
   * because the list was never read again).
   */
  get engineJobsEnded(): number {
    return this.engineJobs.filter((e) => {
      const j = this.job(e.id);
      return j !== undefined && !isActive(j);
    }).length;
  }

  /** The engine's one progress: the onboarding job across its steps, adopted jobs by weight. */
  get enginePercent(): number | null {
    const only = this.engineJobs.length === 1 ? this.job(this.engineJobs[0]!.id) : undefined;
    if (only?.kind === 'onboard' && only.of > 0) {
      return Math.round(((Math.max(only.step, 1) - 1 + (jobPercent(only) ?? 0) / 100) / only.of) * 100);
    }
    return combinedPercent(this.engineJobs.map((e) => ({ job: this.job(e.id), weight: e.weight })));
  }

  /** The failure path to show, if any: the system check's first, then the engine jobs'. */
  get failure(): Failure | null {
    const f = (this.report && doctorFailure(this.report)) ?? this.#engineFailure();
    return f ? this.#withSpace(f) : null;
  }

  #engineFailure(): Failure | null {
    for (const e of this.engineJobs) {
      const j = this.job(e.id);
      const f = j ? jobFailure(j) : null;
      if (f) return f;
    }
    return null;
  }

  /** An engine job that failed with an error none of the failure paths covers. */
  get engineError(): IpcError | null {
    for (const e of this.engineJobs) {
      const j = this.job(e.id);
      if (j && (j.status === 'failed' || j.status === 'interrupted') && !jobFailure(j) && j.error) {
        return { ...j.error, notImplemented: false };
      }
    }
    return null;
  }

  /** Low space without the core's numbers: what is missing (plus the reserve) against what is free. */
  #withSpace(f: Failure): Failure {
    if (f.kind !== 'lowSpace' || (f.required !== null && f.available !== null)) return f;
    const missing = this.engine?.missingSize ?? 0;
    return {
      ...f,
      required: f.required ?? (this.storage ? missing + this.storage.reserve : null),
      available: f.available ?? this.storage?.free ?? null
    };
  }

  get steps(): Record<StepId, StepStatus> {
    const ui = this.#ui();
    const docFail = this.report ? doctorFailure(this.report) : null;
    const check: StepStatus = this.checking ? 'active' : !this.report ? 'pending' : docFail ? 'failed' : 'done';

    const jobs = this.engineJobs.map((e) => this.job(e.id));
    let engine: StepStatus = 'pending';
    if (this.engineReady) engine = 'done';
    else if (jobs.some((j) => j && (j.status === 'failed' || j.status === 'interrupted' || j.status === 'cancelled'))) engine = 'failed';
    else if (jobs.some((j) => !j || isActive(j)) && jobs.length > 0) engine = 'active';
    else if (jobs.length > 0 && jobs.every((j) => j?.status === 'succeeded')) engine = 'active'; // waiting for the artifact list

    const g = this.job(this.graphicsJob);
    const onboard = jobs.find((j) => j?.kind === 'onboard');
    let graphics: StepStatus = 'pending';
    if (g) graphics = g.status === 'succeeded' ? 'done' : isActive(g) ? 'active' : 'failed';
    else if (this.graphicsJob !== null) graphics = 'active';
    else if (onboard?.status === 'succeeded') graphics = 'done';
    else if (onboard && isActive(onboard) && GRAPHICS_STEPS.has(onboard.stepLabel)) graphics = 'active';
    else if (Object.values(ui.validations).some((r) => r.ready)) graphics = 'done';

    let steam: StepStatus = 'pending';
    if (ui.steam?.signedIn) steam = 'done';
    else if (ui.qr) steam = 'active';
    else if (this.steamSkipped) steam = 'skipped';

    const imp = this.job(this.importJob);
    let d3dmetal: StepStatus = 'pending';
    if (this.artifacts?.some((a) => a.kind === 'imported' && isInstalled(a)) || imp?.status === 'succeeded') d3dmetal = 'done';
    else if ((imp && isActive(imp)) || (!imp && this.importJob !== null)) d3dmetal = 'active';
    else if (imp) d3dmetal = 'failed';
    else if (this.d3dSkipped) d3dmetal = 'skipped';

    return { check, engine, graphics, steam, d3dmetal };
  }

  /** "Start Playing" is allowed once this Mac passed the check and the engine is installed. */
  get canFinish(): boolean {
    const s = this.steps;
    return s.check === 'done' && s.engine === 'done';
  }

  async #run(fn: () => Promise<void>): Promise<void> {
    this.busy = true;
    this.error = null;
    try {
      await fn();
    } catch (e) {
      this.error = normalizeError(e);
    } finally {
      this.busy = false;
    }
  }

  /** Reads the catalog's artifacts (again after an `artifact` event). */
  async load(): Promise<void> {
    try {
      const list = await call(commands.artifactsList());
      this.#latchSizes(list);
      this.artifacts = list;
    } catch (e) {
      this.error = normalizeError(e);
    }
  }

  /** Keeps the archive size of each onboarding part the first time it is seen not installed. */
  #latchSizes(list: ArtifactView[]): void {
    const add: Record<string, number> = {};
    for (const a of list) {
      if (a.onboarding && !isInstalled(a) && a.size !== null && this.downloadSizes[a.id] === undefined) add[a.id] = a.size;
    }
    if (Object.keys(add).length > 0) this.downloadSizes = { ...this.downloadSizes, ...add };
  }

  /** Adopts onboarding jobs that are still running (after a reload of the window). */
  adopt(): void {
    const ui = this.#ui();
    const live = ui.jobOrder.map((id) => ui.jobs[id]).filter((j): j is JobUi => !!j && isActive(j));
    if (this.engineJobs.length === 0) {
      this.engineJobs = live
        .filter((j) => j.kind === 'onboard' || j.kind === 'installArtifact')
        .map((j) => ({ id: j.id, weight: 1 }));
    }
    if (this.graphicsJob === null) this.graphicsJob = live.find((j) => j.kind === 'runCanaries')?.id ?? null;
    if (this.importJob === null) this.importJob = live.find((j) => j.kind === 'importGptk')?.id ?? null;
  }

  /** The system check (`doctor`), plus the artifact list and, for low space, the free space. */
  async check(): Promise<void> {
    this.checking = true;
    this.error = null;
    try {
      this.report = await call(commands.doctor());
      await this.load();
      if (this.failure?.kind === 'lowSpace') {
        const s = await call(commands.storageReport());
        this.storage = { free: s.free, reserve: s.reserve };
      }
      if (this.failure?.kind !== 'rosetta') this.rosettaHelp = false;
    } catch (e) {
      this.error = normalizeError(e);
    } finally {
      this.checking = false;
    }
  }

  /**
   * The system check again, quietly, once an engine job ended: "Check this Mac" lists what is
   * installed, so it said "no runtime installed" after the install until the page was opened again
   * (M3 sitting). The step does not turn "Checking…", and a failed read keeps the last report.
   */
  async recheck(): Promise<void> {
    if (this.checking) return;
    try {
      this.report = await call(commands.doctor());
    } catch (e) {
      console.warn('doctor failed after an engine job', normalizeError(e));
    }
  }

  /** "Install the game engine". */
  installEngine(): Promise<void> {
    return this.#run(async () => {
      if ((this.engine?.missing.length ?? 0) === 0) return;
      this.engineJobs = (await this.#start()).map((id) => ({ id, weight: 1 }));
    });
  }

  /** "Check Graphics": the validation canaries, for an engine this window did not install. */
  checkGraphics(): Promise<void> {
    return this.#run(async () => {
      const { job } = await call(
        commands.canariesRun({ kind: 'matrix', runtime: null, renderer: null, fullscreen: false, full: false })
      );
      this.graphicsJob = job;
    });
  }

  /** The one action of a failure path. */
  act(f: Failure, nav: Nav): Promise<void> {
    return this.#run(async () => {
      this.note = null;
      this.updateError = null;
      switch (FAILURE_ACTION[f.kind]) {
        case 'checkAgain':
          await this.check();
          return;
        case 'installRosetta':
          await this.#rosetta(this);
          await this.check();
          return;
        case 'openStorage':
          await nav.goto('/storage');
          return;
        case 'retry': {
          const j = this.job(f.job);
          if (j?.status === 'interrupted') {
            await call(commands.jobResume(j.id));
            return;
          }
          if (f.job === null) {
            await this.check();
            return;
          }
          // A failed install: the job again (the core keeps `.part` files and what it installed,
          // and a template that failed is built again).
          await this.load();
          this.engineJobs = [];
          if ((this.engine?.missing.length ?? 0) > 0 || j?.kind === 'onboard') {
            this.engineJobs = (await this.#start()).map((id) => ({ id, weight: 1 }));
          }
          return;
        }
        case 'checkForUpdates':
          await this.#checkForUpdates();
          return;
      }
    });
  }

  /** Try Again on "Couldn't check for updates": the update check again. */
  retryUpdateCheck(): Promise<void> {
    return this.#run(async () => {
      this.note = null;
      await this.#checkForUpdates();
    });
  }

  /** The update check: its answer as `note`, or why it got none as `updateError`. */
  async #checkForUpdates(): Promise<void> {
    this.updateError = null;
    try {
      const r = await call(commands.updateCheck());
      this.note = r ? fmt(strings.welcome.updateFound, { version: r.version }) : strings.welcome.updateNone;
    } catch (e) {
      this.updateError = normalizeError(e);
    }
  }

  /**
   * Optional Steam sign-in. The QR code arrives as a `qrChallenge` event, which the core sends
   * before the command answers; the card shows that one (it also rotates the code).
   */
  async signInSteam(): Promise<void> {
    this.steamSkipped = false;
    this.steamBusy = true;
    this.steamError = null;
    try {
      await call(commands.steamSigninBegin());
    } catch (e) {
      this.steamError = normalizeError(e);
    } finally {
      this.steamBusy = false;
    }
  }

  async skipSteam(): Promise<void> {
    this.steamSkipped = true;
    if (this.#ui().qr) await call(commands.steamSigninCancel()).catch(() => undefined);
  }

  /** Looks for a GPTK disk image in Downloads. */
  async detectD3dMetal(): Promise<void> {
    try {
      this.candidate = await call(commands.d3dmetalDetect());
    } catch (e) {
      this.candidate = null;
      this.error = normalizeError(e);
    }
  }

  /** Imports the found disk image, or one the user picks. */
  importD3dMetal(path?: string): Promise<void> {
    return this.#run(async () => {
      const dmg = path ?? (await call(commands.pickPath('dmg')));
      if (!dmg) return;
      this.d3dSkipped = false;
      this.importJob = (await call(commands.d3dmetalImport(dmg))).job;
    });
  }

  skipD3dMetal(): void {
    this.d3dSkipped = true;
  }
}

export const onboarding = new Onboarding();
