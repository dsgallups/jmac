// The WP-1.9 routes rendered against mocked IPC: /welcome (with a failure path), /engines,
// /downloads, /storage, /diagnostics and /settings. SvelteKit's `$app` modules are stubbed.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { ArtifactView, DoctorReport } from '#lib/bindings.ts';
import { core } from './core.svelte.ts';
import { onboarding } from './onboarding.svelte.ts';
import { emptyState } from './reduce.ts';
import en from './strings/en.json';
import { artifact, doctorReport, jobUi, steamStatus, tick } from './testing.ts';

const goto = vi.fn(async (_url: string) => undefined);
vi.mock('$app/navigation', () => ({ goto: (url: string) => goto(url) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/welcome'), status: 200, error: null } }));

const Welcome = (await import('../routes/welcome/+page.svelte')).default;
const Engines = (await import('../routes/engines/+page.svelte')).default;
const Downloads = (await import('../routes/downloads/+page.svelte')).default;
const Storage = (await import('../routes/storage/+page.svelte')).default;
const Diagnostics = (await import('../routes/diagnostics/+page.svelte')).default;
const Settings = (await import('../routes/settings/+page.svelte')).default;

let calls: Array<[string, Record<string, unknown>]> = [];
let doctor: DoctorReport = doctorReport();
let artifacts: ArtifactView[] = [];
let confirmAnswer = true;

function serve(over: Record<string, (a: Record<string, unknown>) => unknown> = {}) {
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push([cmd, a]);
    if (over[cmd]) return over[cmd](a);
    switch (cmd) {
      case 'doctor':
        return doctor;
      case 'artifacts_list':
        return artifacts;
      case 'settings_get':
        return {
          steamClientIdleTimeoutMin: 10,
          speculativeWarm: true,
          maxGuiSessions: 1,
          stopGamesOnQuit: true,
          pauseDownloadsWhilePlaying: true,
          verboseLogs: false,
          checkForUpdates: true,
          experimentalRenderers: false
        };
      case 'settings_set':
        return { ...(a.patch as object) };
      case 'd3dmetal_detect':
        return null;
      case 'storage_report':
        return {
          free: 80_000_000_000,
          reserve: 5_000_000_000,
          games: [{ game: 'steam:1', title: 'Alpha', files: 812_000_000, prefix: 41_000_000, snapshots: 4_000_000 }],
          artifacts: 1_240_000_000,
          archives: 310_000_000,
          caches: 96_000_000,
          logs: 12_000_000
        };
      case 'confirm_destructive':
        return confirmAnswer;
      case 'onboard':
      case 'artifact_install':
      case 'artifact_verify':
      case 'artifact_uninstall':
      case 'storage_purge':
      case 'diag_bundle':
      case 'canaries_run':
        return { job: 42 };
      case 'artifact_uninstall_preview':
        return {
          items: [
            { kind: 'artifact', label: 'renderer/dxmt-0.80', size: 18_000_000, keep: false },
            { kind: 'prefix', label: 'g-alpha', size: 41_000_000, keep: true }
          ],
          total: 18_000_000,
          blockers: []
        };
      case 'experimental_set':
      case 'job_cancel':
      case 'job_resume':
        return null;
      default:
        throw new Error(`unexpected ${cmd}`);
    }
  });
}

const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);

beforeEach(() => {
  calls = [];
  doctor = doctorReport();
  confirmAnswer = true;
  artifacts = [
    artifact('runtime/sikarugir-11.0_1', { onboarding: true, size: 167_000_000, licence: 'LGPL-2.1-or-later', referents: 4 }),
    artifact('renderer/dxmt-0.80', { onboarding: true, size: 18_000_000 }),
    artifact('renderer/moltenvk-1.4.2', { onboarding: true, size: 59_000_000, state: 'available', licence: 'Apache-2.0' }),
    artifact('renderer/vkd3d-proton-4.8', { tier: 'experimental', state: 'userFetched' }),
    artifact('component/steamsetup-20240520', { redistributable: false, state: 'broken' })
  ];
  core.ui = emptyState();
  core.ui.steam = steamStatus();
  Object.assign(onboarding, {
    report: null,
    artifacts: null,
    storage: null,
    engineJobs: [],
    graphicsJob: null,
    importJob: null,
    candidate: undefined,
    steamSkipped: false,
    d3dSkipped: false,
    error: null,
    note: null
  });
  goto.mockClear();
});

afterEach(() => {
  cleanup();
  clearMocks();
});

describe('/welcome', () => {
  it('runs the system check and offers the engine install', async () => {
    serve();
    render(Welcome);
    await tick(5);
    expect(screen.getAllByTestId('doctor-check').map((c) => c.getAttribute('data-status'))).toEqual(['ok', 'ok', 'ok', 'ok']);
    expect(screen.getByTestId('step-check').getAttribute('data-status')).toBe('done');
    expect(screen.getAllByTestId('engine-part')).toHaveLength(3);
    expect(screen.getByTestId('step-engine').textContent).toContain('Apache-2.0');
    expect((screen.getByTestId('welcome-finish') as HTMLButtonElement).disabled).toBe(true);
    await fireEvent.click(screen.getByTestId('engine-install'));
    await tick();
    expect(called('onboard')).toHaveLength(1);
    expect(screen.getByTestId('step-engine').getAttribute('data-status')).toBe('active');
  });

  it('shows a failure path with its one action instead of the install', async () => {
    doctor = doctorReport({ apfs: 'The data root is on HFS+' });
    serve();
    render(Welcome);
    await tick(5);
    const f = screen.getByTestId('failure');
    expect(f.getAttribute('data-kind')).toBe('apfs');
    expect(f.textContent).toContain(en.welcome.failure.apfs.title);
    expect(f.textContent).toContain('The data root is on HFS+');
    expect((screen.getByTestId('engine-install') as HTMLButtonElement).disabled).toBe(true);
    await fireEvent.click(screen.getByTestId('failure-action'));
    await tick(5);
    expect(called('doctor')).toHaveLength(2);
  });

  it('lets the user finish once the engine is installed, and shows the optional steps', async () => {
    artifacts = artifacts.map((a) => ({ ...a, state: 'installed' as const }));
    core.ui.steam = steamStatus({ signedIn: true, persona: 'Player' });
    serve({
      d3dmetal_detect: () => ({ path: '/Users/x/Downloads/GPTK.dmg', name: 'GPTK.dmg', size: 1_010_000_000 }),
      notifications_ask: () => true
    });
    render(Welcome);
    await tick(5);
    expect(screen.getByTestId('engine-installed')).toBeTruthy();
    expect(screen.getByTestId('steam-signed-in').textContent).toContain('Player');
    // Downloads is read only when the user asks (M4.5 G10).
    expect(called('d3dmetal_detect')).toHaveLength(0);
    await fireEvent.click(screen.getByTestId('d3dmetal-look'));
    await tick();
    expect(screen.getByTestId('d3dmetal-found').textContent).toContain('GPTK.dmg (1.0 GB)');
    const finish = screen.getByTestId('welcome-finish') as HTMLButtonElement;
    expect(finish.disabled).toBe(false);
    await fireEvent.click(finish);
    await tick();
    expect(called('notifications_ask')).toHaveLength(1);
    expect(goto).toHaveBeenCalledWith('/library');
  });
});

describe('/engines', () => {
  it('lists artifacts by group, hides experimental ones until asked', async () => {
    serve();
    render(Engines);
    await tick(5);
    const ids = () => screen.getAllByTestId('artifact-row').map((r) => r.getAttribute('data-id'));
    expect(ids()).toEqual(['runtime/sikarugir-11.0_1', 'renderer/dxmt-0.80', 'renderer/moltenvk-1.4.2', 'component/steamsetup-20240520']);
    expect(screen.getAllByTestId('artifact-row')[0]?.textContent).toContain('Used by 4');
    await fireEvent.click(screen.getByTestId('experimental-toggle'));
    await tick();
    expect(called('experimental_set')).toEqual([{ enabled: true }]);
    expect(ids()).toContain('renderer/vkd3d-proton-4.8');
    expect(screen.getByTestId('validation-empty')).toBeTruthy();
  });

  it('installs, repairs and verifies', async () => {
    serve();
    render(Engines);
    await tick(5);
    const row = (id: string) => screen.getAllByTestId('artifact-row').find((r) => r.getAttribute('data-id') === id)!;
    await fireEvent.click(row('renderer/moltenvk-1.4.2').querySelector('[data-testid="artifact-install"]')!);
    await fireEvent.click(row('component/steamsetup-20240520').querySelector('[data-testid="artifact-repair"]')!);
    await fireEvent.click(row('renderer/dxmt-0.80').querySelector('[data-testid="artifact-verify"]')!);
    await tick();
    expect(called('artifact_install')).toEqual([
      { id: 'renderer/moltenvk-1.4.2', refetch: false },
      { id: 'component/steamsetup-20240520', refetch: true }
    ]);
    expect(called('artifact_verify')).toEqual([{ id: 'renderer/dxmt-0.80' }]);
  });

  it('uninstalls only after the referents preview and a native confirmation', async () => {
    serve();
    render(Engines);
    await tick(5);
    const row = screen.getAllByTestId('artifact-row').find((r) => r.getAttribute('data-id') === 'renderer/dxmt-0.80')!;
    await fireEvent.click(row.querySelector('[data-testid="artifact-uninstall"]')!);
    await tick();
    const preview = screen.getByTestId('uninstall-preview');
    expect(preview.textContent).toContain('g-alpha');
    expect(preview.textContent).toContain(en.engines.previewKept);
    confirmAnswer = false;
    await fireEvent.click(screen.getByTestId('uninstall-confirm'));
    await tick();
    expect(called('confirm_destructive')).toHaveLength(1);
    expect(called('artifact_uninstall')).toHaveLength(0);
    confirmAnswer = true;
    await fireEvent.click(screen.getByTestId('uninstall-confirm'));
    await tick();
    expect(called('confirm_destructive')[1]).toMatchObject({ prompt: { title: 'Uninstall dxmt-0.80?', confirm: en.engines.confirm } });
    expect(called('artifact_uninstall')).toEqual([{ id: 'renderer/dxmt-0.80' }]);
    expect(screen.queryByTestId('uninstall-preview')).toBeNull();
  });

  it('a blocked uninstall cannot be confirmed', async () => {
    serve({
      artifact_uninstall_preview: () => ({ items: [], total: 0, blockers: ['Used by 4 prefixes and templates'] })
    });
    render(Engines);
    await tick(5);
    const row = screen.getAllByTestId('artifact-row')[0]!;
    await fireEvent.click(row.querySelector('[data-testid="artifact-uninstall"]')!);
    await tick();
    expect(screen.getByTestId('uninstall-blocked')).toBeTruthy();
    expect((screen.getByTestId('uninstall-confirm') as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('/downloads', () => {
  it('groups jobs and offers Cancel, Pause for a download, and Resume', async () => {
    serve();
    core.ui.jobs = {
      1: jobUi(1, { label: 'Done', status: 'succeeded' }),
      2: jobUi(2, { label: 'Running', kind: 'steamInstall', done: 1, total: 4 }),
      3: jobUi(3, { label: 'Stopped', status: 'interrupted', error: null })
    };
    core.ui.jobOrder = [1, 2, 3];
    render(Downloads);
    expect(screen.getAllByTestId('downloads-group').map((g) => g.getAttribute('data-group'))).toEqual(['active', 'attention', 'finished']);
    await fireEvent.click(screen.getAllByTestId('job-cancel')[0] as HTMLElement);
    await fireEvent.click(screen.getByTestId('job-pause'));
    await fireEvent.click(screen.getByTestId('job-resume'));
    await tick();
    expect(called('job_cancel')).toEqual([{ id: 2 }]);
    expect(called('job_pause')).toEqual([{ id: 2 }]);
    expect(called('job_resume')).toEqual([{ id: 3 }]);
  });

  it('labels a download paused for a running game and resumes it now by hand', async () => {
    serve();
    core.ui.jobs = {
      3: jobUi(3, { label: 'Stopped', kind: 'steamInstall', status: 'interrupted', error: null }),
      4: jobUi(4, { label: 'Held', kind: 'steamUpdate', status: 'interrupted', error: null, held: true })
    };
    core.ui.jobOrder = [3, 4];
    render(Downloads);
    const row = (job: number) => document.querySelector(`[data-testid="job-row"][data-job="${job}"]`) as HTMLElement;
    const status = (job: number) => row(job).querySelector('[data-testid="job-status"]')?.textContent;
    expect(status(4)).toBe(en.downloads.status.held);
    expect(en.downloads.status.held).toBe('Paused while you play');
    expect(status(3)).toBe(en.downloads.status.interrupted);
    expect(row(4).dataset.held).toBe('true');
    expect(row(3).dataset.held).toBeUndefined();
    const panel = (job: number) => screen.getAllByTestId('job-failure').find((p) => p.dataset.job === String(job)) as HTMLElement;
    const held = panel(4);
    expect(held.dataset.held).toBe('true');
    expect(held.dataset.action).toBe('resume');
    expect(held.querySelector('[data-testid="failure-title"]')?.textContent).toBe('Paused while you play');
    expect(held.querySelector('[data-testid="failure-body"]')?.textContent).toBe('It continues by itself when your last game ends.');
    expect(held.querySelector('[data-testid="failure-action"]')?.textContent).toBe('Resume now');
    expect(panel(3).querySelector('[data-testid="failure-title"]')?.textContent).toBe(en.downloads.failure.interrupted.title);
    await fireEvent.click(held.querySelector('[data-testid="failure-action"]') as HTMLElement);
    await tick();
    expect(called('job_resume')).toEqual([{ id: 4 }]);
  });

  it('offers no Pause for a job the core cannot pause', () => {
    serve();
    core.ui.jobs = { 2: jobUi(2, { label: 'Scanning', kind: 'scanGame' }) };
    core.ui.jobOrder = [2];
    render(Downloads);
    expect(screen.queryByTestId('job-pause')).toBeNull();
  });

  it('says when nothing runs', () => {
    serve();
    render(Downloads);
    expect(screen.getByTestId('downloads-empty').textContent).toBe(en.downloads.empty);
  });
});

describe('/storage, /diagnostics, /settings', () => {
  it('storage: free space, totals, games, and a confirmed purge', async () => {
    serve();
    render(Storage);
    await tick(5);
    expect(screen.getByTestId('storage-free').textContent).toBe('80 GB free');
    expect(screen.getAllByTestId('storage-total')).toHaveLength(5);
    expect(screen.getByTestId('storage-game').textContent).toContain('812 MB');
    confirmAnswer = false;
    await fireEvent.click(screen.getByTestId('purge-caches'));
    await tick();
    expect(called('storage_purge')).toHaveLength(0);
    confirmAnswer = true;
    await fireEvent.click(screen.getByTestId('purge-caches'));
    await tick();
    expect(called('storage_purge')).toEqual([{ spec: { targets: ['caches'] } }]);
  });

  it('diagnostics: the system check, sessions, and the bundle', async () => {
    serve();
    core.ui.sessions = {
      's-1': { id: 's-1', game: 'steam:1', title: 'Alpha', state: { state: 'running', gameMode: 'on' }, p50Milli: 8330, p99Milli: 16670, fallback: null }
    };
    render(Diagnostics);
    await tick(5);
    expect(screen.getAllByTestId('diag-check')).toHaveLength(4);
    expect(screen.getByTestId('diag-session').textContent).toContain('8.3');
    await fireEvent.click(screen.getByTestId('diag-bundle'));
    await tick();
    expect(called('diag_bundle')).toEqual([{ scope: { kind: 'all' } }]);
  });

  it('settings: a change is sent as a partial patch', async () => {
    serve();
    render(Settings);
    await tick(5);
    await fireEvent.click(screen.getByTestId('setting-verboseLogs'));
    await tick();
    expect(called('settings_set')).toEqual([{ patch: { verboseLogs: true } }]);
  });
});
