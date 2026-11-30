// How to start each job this window started again, and the game of the ones the core cannot name.
//
// The core's job events name a job's game (`JobEvent::Started.game`, `JobView.game`,
// contract-changes CCR-3.5-2), so `/game/[id]` reads that first, and a job started elsewhere or
// before a restart shows too. What only this window knows is here: how to run a failed job again
// for `/downloads`, and the game of a prefix job (reset, rollback), which the core ties to a prefix.
// The map is UI state, not core state: it is kept in sessionStorage so a WebView reload (§16.4
// crash handling) keeps it, and it never invents a job: a job is shown only while the core's own
// events (`core.ui.jobs`) report it.
import { commands, type GameId, type JobId } from '#lib/bindings.ts';
import { call } from '#lib/ipc.ts';

export type JobOrigin =
  | { kind: 'steamInstall'; game: GameId; appid: number }
  | { kind: 'steamVerify'; game: GameId; appid: number }
  | { kind: 'prefixRollback'; game: GameId; snapshot: string }
  | { kind: 'prefixReset'; game: GameId; keepSaves: boolean }
  | { kind: 'steamClientRepair'; rebuild: boolean }
  | { kind: 'steamLibraryRefresh' }
  | { kind: 'steamAdopt' };

const KEY = 'wintomac.jobOrigins';
/** Origins kept (oldest dropped first). */
export const MAX_ORIGINS = 200;

function load(): Record<number, JobOrigin> {
  try {
    const raw = globalThis.sessionStorage?.getItem(KEY);
    const v: unknown = raw ? JSON.parse(raw) : {};
    return v && typeof v === 'object' ? (v as Record<number, JobOrigin>) : {};
  } catch {
    return {};
  }
}

export class JobOrigins {
  map = $state<Record<number, JobOrigin>>(load());

  record(job: JobId, origin: JobOrigin): void {
    this.map[job] = origin;
    const ids = Object.keys(this.map).map(Number).sort((a, b) => a - b);
    for (const id of ids.slice(0, Math.max(0, ids.length - MAX_ORIGINS))) delete this.map[id];
    this.#save();
  }

  get(job: JobId): JobOrigin | undefined {
    return this.map[job];
  }

  /** This game's jobs, oldest first. */
  forGame(game: GameId): JobId[] {
    return Object.entries(this.map)
      .filter(([, o]) => 'game' in o && o.game === game)
      .map(([id]) => Number(id))
      .sort((a, b) => a - b);
  }

  /** Whether a failed job can be started again from here. */
  canRestart(job: JobId): boolean {
    const o = this.map[job];
    return !!o && o.kind !== 'steamAdopt';
  }

  /**
   * Starts the same work again (a failed job does not resume; a new job does it). The new job is
   * recorded with the same origin. `null` when this window does not know how.
   */
  async restart(job: JobId): Promise<JobId | null> {
    const o = this.map[job];
    if (!o) return null;
    let id: JobId;
    switch (o.kind) {
      case 'steamInstall':
        id = (await call(commands.steamInstall(o.appid, {}))).job;
        break;
      case 'steamVerify':
        id = (await call(commands.steamVerify(o.appid))).job;
        break;
      case 'prefixRollback':
        id = (await call(commands.prefixRollback(o.game, o.snapshot))).job;
        break;
      case 'prefixReset':
        id = (await call(commands.prefixReset(o.game, o.keepSaves))).job;
        break;
      case 'steamClientRepair':
        id = (await call(commands.steamClientRepair(o.rebuild))).job;
        break;
      case 'steamLibraryRefresh':
        id = (await call(commands.steamLibraryRefresh())).job;
        break;
      case 'steamAdopt':
        return null;
    }
    this.record(id, o);
    return id;
  }

  clear(): void {
    this.map = {};
    this.#save();
  }

  #save(): void {
    try {
      globalThis.sessionStorage?.setItem(KEY, JSON.stringify(this.map));
    } catch {
      // storage full or unavailable: the map still works for this page
    }
  }
}

export const jobOrigins = new JobOrigins();
