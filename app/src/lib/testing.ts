// Test helpers (Vitest + @tauri-apps/api mocks). Not imported by the app.
import type { Channel } from '@tauri-apps/api/core';
import { CONTRACT_VERSION } from '#lib/bindings.ts';
import type {
  AppInfo,
  ArtifactView,
  CoreError,
  DoctorCheck,
  DoctorReport,
  GameSummary,
  SteamStatus,
  Snapshot
} from '#lib/bindings.ts';
import { emptyState, type JobUi, type UiState } from '#lib/reduce.ts';

type Internals = { runCallback: (id: number, payload: unknown) => void };

/**
 * Delivers a message the way Rust's `Channel::send` does: `runCallback(channel.id, { index,
 * message })`. The JS `Channel` re-orders by `index`. (Relies on an internal of @tauri-apps/api
 * 2.12; S05 §4b.)
 */
export function rustSend<T>(ch: Channel<T>, index: number, message: T): void {
  (window as unknown as { __TAURI_INTERNALS__: Internals }).__TAURI_INTERNALS__.runCallback(ch.id, { index, message });
}

export function appInfo(over: Partial<AppInfo> = {}): AppInfo {
  return { version: '0.1.0', contractVersion: CONTRACT_VERSION, build: 'debug', dataKind: 'fake', fakeCore: true, macos: '26.0', ...over };
}

export function snapshot(over: Partial<Snapshot> = {}): Snapshot {
  return { contractVersion: CONTRACT_VERSION, jobs: [], sessions: [], steam: null, notices: [], ...over };
}

export function game(id: string, title: string, over: Partial<GameSummary> = {}): GameSummary {
  return {
    id,
    title,
    state: 'installed',
    rating: 'gold',
    renderer: null,
    needsSteamClient: false,
    macNative: false,
    linuxOnly: false,
    ...over
  };
}

export const tick = (ms = 0) => new Promise<void>((r) => setTimeout(r, ms));

export function artifact(id: string, over: Partial<ArtifactView> = {}): ArtifactView {
  return {
    id,
    kind: id.startsWith('runtime/') ? 'runtime' : id.startsWith('component/') ? 'component' : 'renderer',
    version: '1.0',
    state: 'installed',
    sha256: null,
    size: 100_000_000,
    licence: 'MIT',
    redistributable: true,
    tier: null,
    onboarding: false,
    referents: 0,
    ...over
  };
}

export function doctorReport(fail: Record<string, string> = {}, extra: DoctorCheck[] = []): DoctorReport {
  const ids = ['macos', 'rosetta', 'apfs', 'space'];
  return {
    checks: [
      ...ids.map((id): DoctorCheck => ({ id, status: id in fail ? 'fail' : 'ok', message: fail[id] ?? `${id} ok` })),
      ...extra
    ],
    installed: 3,
    leaks: [],
    stagingLeftovers: 0,
    reindexed: null,
    killed: null
  };
}

export function coreError(kind: CoreError['kind'], message: string = kind, over: Partial<CoreError> = {}): CoreError {
  return { kind, message, detail: null, space: null, ...over };
}

export function steamStatus(over: Partial<SteamStatus> = {}): SteamStatus {
  return {
    signedIn: false,
    persona: null,
    clientState: 'stopped',
    downloader: 'steamroom',
    keychainService: 'svc',
    libraryFolders: 0,
    apps: [],
    ...over
  };
}

/** A job as the reducer holds it. */
export function jobUi(id: number, over: Partial<JobUi> = {}): JobUi {
  return {
    id,
    kind: 'installArtifact',
    game: null,
    label: `job ${id}`,
    title: `Job ${id}`,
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
    held: false,
    ...over
  };
}

/** A UI state holding `jobs`. */
export function uiWith(jobs: JobUi[] = []): UiState {
  const st = emptyState();
  for (const j of jobs) {
    st.jobs[j.id] = j;
    st.jobOrder.push(j.id);
  }
  return st;
}
