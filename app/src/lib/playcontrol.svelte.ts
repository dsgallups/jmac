// The Play button's controller, shared by `/game/[id]` and the library tiles (Return = Play):
// the phase comes from `play.ts`; this file sends the commands and remembers only what it asked
// for (the command in flight per game, the jobs it started, the first-launch Cloud question).
import {
  commands,
  type GameDetail,
  type GameId,
  type GameSummary,
  type IpcError,
  type JobId,
  type PlayOptions,
  type SessionId
} from '#lib/bindings.ts';
import { core } from '#lib/core.svelte.ts';
import { call, normalizeError } from '#lib/ipc.ts';
import { jobOrigins, type JobOrigins } from '#lib/joborigins.svelte.ts';
import { playPhase, type Pending, type PlayPhase } from '#lib/play.ts';
import { jobList, type ConcurrencyAsk, type JobUi, type SessionUi, type UiState } from '#lib/reduce.ts';
import { fmt, strings } from '#lib/strings/index.ts';

/**
 * This game's jobs, oldest first, as the core reports them: every job the core names the game on,
 * whoever started it (another window, the CLI, a row from before a restart), and the prefix jobs
 * this window started, which the core ties to a prefix, not a game.
 */
export function gameJobs(ui: UiState, origins: JobOrigins, game: GameId): JobUi[] {
  const own = new Set(origins.forGame(game));
  return jobList(ui)
    .filter((j) => j.game === game || own.has(j.id))
    .sort((a, b) => a.id - b.id);
}

/** This game's sessions, oldest first. */
export function gameSessions(ui: UiState, game: GameId): SessionUi[] {
  return Object.values(ui.sessions).filter((s) => s.game === game);
}

/** The steam appid of a `steam:<appid>` game id. */
export function steamAppid(game: GameId): number | null {
  const m = /^steam:(\d+)$/.exec(game);
  return m ? Number(m[1]) : null;
}

/** The button text of a phase. */
export function phaseLabel(p: PlayPhase): string {
  const t = strings.play;
  switch (p.kind) {
    case 'get':
      return t.get;
    case 'unsupported':
      return t.unsupported;
    case 'installing':
      return p.percent === null ? t.installingUnknown : fmt(t.installing, { percent: `${p.percent}%` });
    case 'preparing':
      return t.preparing;
    case 'interrupted':
      return t.resume;
    case 'failed':
      return t.retry;
    case 'play':
      return t.play;
    case 'starting':
      return t.starting;
    case 'running':
      return t.stop;
    case 'stopping':
      return t.stopping;
    case 'unavailable':
      return t.unavailable;
  }
}

/** Whether the first launch of a title must ask first: its saves are not synced with Steam Cloud (§12.3). */
export function needsCloudQuestion(d: Pick<GameDetail, 'cloud' | 'lastSession'>): boolean {
  return d.cloud === 'not-synced' && d.lastSession === null;
}

/** How long "Stop X and start Y?" waits for X (the stop ladder, §7.5: about 26 s at most). */
export const STOP_WAIT_MS = 30_000;

export class PlayControl {
  /** The command in flight, per game. */
  pending = $state<Record<GameId, Pending>>({});
  /** The last failed command, per game (shown with its catalog copy). */
  errors = $state<Record<GameId, IpcError>>({});
  /** The game whose first launch waits for the Cloud question's answer. */
  ask = $state<GameSummary | null>(null);
  /** Titles whose question was answered in this run (the core records the first session). */
  #asked = new Set<GameId>();
  #ui: () => UiState;
  #origins: JobOrigins;

  constructor(opts: { ui?: () => UiState; origins?: JobOrigins } = {}) {
    this.#ui = opts.ui ?? (() => core.ui);
    this.#origins = opts.origins ?? jobOrigins;
  }

  phase(game: GameSummary): PlayPhase {
    const ui = this.#ui();
    return playPhase({
      game,
      jobs: gameJobs(ui, this.#origins, game.id),
      sessions: gameSessions(ui, game.id),
      pending: this.pending[game.id] ?? null
    });
  }

  /** The newest session of the game (live or ended), for the log tail and frame times. */
  session(game: GameId): SessionUi | undefined {
    return gameSessions(this.#ui(), game).at(-1);
  }

  async #run<T>(game: GameId, pending: Pending, f: () => Promise<T>): Promise<T | null> {
    delete this.errors[game];
    if (pending) this.pending[game] = pending;
    try {
      return await f();
    } catch (e) {
      const err = normalizeError(e);
      // The session limit: the same facts arrived as `concurrencyPrompt`, and the dialog answers.
      if (!(err.kind === 'conflict' && this.#ui().concurrency?.wanted === game)) this.errors[game] = err;
      return null;
    } finally {
      if (pending) delete this.pending[game];
    }
  }

  /** Get: installs a Steam title with the default downloader. */
  install(game: GameSummary): Promise<JobId | null> {
    const appid = steamAppid(game.id);
    if (appid === null) return Promise.resolve(null);
    return this.#run(game.id, 'install', async () => {
      const { job } = await call(commands.steamInstall(appid, {}));
      this.#origins.record(job, { kind: 'steamInstall', game: game.id, appid });
      return job;
    });
  }

  /**
   * Play. A title whose saves are not synced with Steam Cloud asks first at its first launch
   * (`detail` known, or fetched); `confirmed` skips the question (its answer).
   */
  async play(game: GameSummary, opts: { detail?: GameDetail | null; confirmed?: boolean; options?: PlayOptions } = {}): Promise<SessionId | null> {
    if (!opts.confirmed && !this.#asked.has(game.id)) {
      let detail = opts.detail ?? null;
      if (!detail) {
        const r = await commands.gameGet(game.id).catch(() => null);
        detail = r && r.status === 'ok' ? r.data : null;
      }
      if (detail && needsCloudQuestion(detail)) {
        this.ask = game;
        return null;
      }
    }
    if (opts.confirmed) this.#asked.add(game.id);
    return this.#run(game.id, 'play', async () => (await call(commands.gamePlay(game.id, opts.options ?? {}))).session);
  }

  /** The Cloud question's answer. */
  async answer(game: GameSummary, play: boolean): Promise<SessionId | null> {
    this.ask = null;
    if (!play) return null;
    return this.play(game, { confirmed: true });
  }

  /** "Stop X and start Y?" answered no. */
  keepRunning(): void {
    this.#ui().concurrency = null;
  }

  /** "Stop X and start Y?" answered yes: X goes down the stop ladder, then Y starts. */
  async stopAndStart(ask: ConcurrencyAsk, opts: { waitMs?: number; pollMs?: number } = {}): Promise<SessionId | null> {
    const ui = this.#ui();
    ui.concurrency = null;
    const game = ask.wanted;
    if (game === null) return null;
    return this.#run(game, 'play', async () => {
      for (const s of ask.running) await call(commands.sessionStop(s, 'graceful'));
      const end = Date.now() + (opts.waitMs ?? STOP_WAIT_MS);
      const live = () => ask.running.some((id) => ui.sessions[id] && ui.sessions[id].state.state !== 'exited');
      while (live() && Date.now() < end) await new Promise((r) => setTimeout(r, opts.pollMs ?? 100));
      return (await call(commands.gamePlay(game, {}))).session;
    });
  }

  stop(game: GameId, session: SessionId): Promise<null> {
    return this.#run(game, null, async () => call(commands.sessionStop(session, 'graceful')));
  }

  resume(game: GameId, job: JobId): Promise<null> {
    return this.#run(game, null, async () => call(commands.jobResume(job)));
  }

  cancel(game: GameId, job: JobId): Promise<null> {
    return this.#run(game, null, async () => call(commands.jobCancel(job)));
  }

  retry(game: GameId, job: JobId): Promise<JobId | null> {
    return this.#run(game, 'install', async () => {
      const again = await this.#origins.restart(job);
      if (again !== null) return again;
      // A job the CLI or another window started: this window has no origin, and Get is the same work.
      const appid = steamAppid(game);
      if (appid === null) return null;
      const id = (await call(commands.steamInstall(appid, {}))).job;
      this.#origins.record(id, { kind: 'steamInstall', game, appid });
      return id;
    });
  }

  /** The phase's main action. */
  async primary(game: GameSummary, p: PlayPhase, detail?: GameDetail | null): Promise<void> {
    switch (p.kind) {
      case 'get':
        await this.install(game);
        return;
      case 'play':
        await this.play(game, { detail });
        return;
      case 'running':
        if (p.session) await this.stop(game.id, p.session);
        return;
      case 'interrupted':
        await this.resume(game.id, p.job);
        return;
      case 'failed':
        await this.retry(game.id, p.job);
        return;
      default:
        return;
    }
  }

  /** Forgets the per-game answers (tests). */
  reset(): void {
    this.pending = {};
    this.errors = {};
    this.ask = null;
    this.#asked.clear();
  }
}

export const playControl = new PlayControl();
