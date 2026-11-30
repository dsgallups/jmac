// Row 38 of the M3 sitting (a clean machine, end to end) replayed against mocked IPC through the
// real store: the core's answers and events arrive over the subscribe channel as Rust sends them,
// and each page must leave its stale state (fix/m3-ui-events). Every test here fails on what the
// sitting saw: /welcome at "Installing… 100%" after the onboarding job, the sign-in card on
// "Waiting" after a QR sign-in, an empty Library while the owned list was on its way, and a Done
// job labelled "Step 3 of 4 · first client start (pinned)" on /downloads.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { Channel } from '@tauri-apps/api/core';
import type { ArtifactView, CoreEvent, GameSummary, JobKindTag, Snapshot, SteamStatus } from './bindings.ts';
import { core } from './core.svelte.ts';
import { onboarding } from './onboarding.svelte.ts';
import en from './strings/en.json';
import { appInfo, artifact, doctorReport, game, rustSend, snapshot, steamStatus, tick } from './testing.ts';
import LibraryView from './components/LibraryView.svelte';

vi.mock('$app/navigation', () => ({ goto: vi.fn(async () => undefined) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/welcome'), status: 200, error: null, params: {} } }));

const Welcome = (await import('../routes/welcome/+page.svelte')).default;
const Downloads = (await import('../routes/downloads/+page.svelte')).default;

type Handler = (a: Record<string, unknown>) => unknown;

let channel: Channel<CoreEvent> | null = null;
let index = 0;
let calls: string[] = [];
/** What the mocked core answers. */
let world: { snapshot: Snapshot; artifacts: ArtifactView[]; steam: SteamStatus; games: GameSummary[] };

function serve(over: Record<string, Handler> = {}) {
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push(cmd);
    if (over[cmd]) return over[cmd](a);
    switch (cmd) {
      case 'app_info':
        return appInfo({ fakeCore: false, dataKind: 'custom' });
      case 'subscribe':
        channel = a.onEvent as Channel<CoreEvent>;
        index = 0;
        return world.snapshot;
      case 'doctor':
        return doctorReport();
      case 'artifacts_list':
        return world.artifacts;
      case 'd3dmetal_detect':
        return null;
      case 'onboard':
        return { job: 1 };
      case 'steam_signin_begin':
        return { svg: '<svg xmlns="http://www.w3.org/2000/svg"/>', expiresInS: 30 };
      case 'steam_status':
        return world.steam;
      case 'games_list':
        return { games: world.games, total: world.games.length, offset: 0 };
      default:
        throw new Error(`unexpected ${cmd}`);
    }
  });
}

/** Connects the app's store to the mocked core (as `+layout.svelte` does). */
async function connect(over: Record<string, Handler> = {}) {
  serve(over);
  await core.reconnect();
  expect(core.status).toBe('ready');
}

/** Delivers events as Rust's `Channel::send` does, then lets the pages react. */
async function send(...evs: CoreEvent[]) {
  if (!channel) throw new Error('not subscribed');
  for (const ev of evs) rustSend<CoreEvent>(channel, index++, ev);
  await tick(5);
}

const count = (cmd: string) => calls.filter((c) => c === cmd).length;
const status = (testid: string) => screen.getByTestId(testid).getAttribute('data-status');

/** A started job titled `title`; its label is the core's own text, which no row shows. */
const started = (job: number, jobKind: JobKindTag, title = `Job ${job}`, label = `core label ${job}`): CoreEvent => ({
  type: 'job',
  kind: 'started',
  job,
  jobKind,
  label,
  title
});
const step = (job: number, n: number, of: number, label: string, title = ''): CoreEvent => ({ type: 'job', kind: 'step', job, step: n, of, label, title });
const finished = (job: number): CoreEvent => ({ type: 'job', kind: 'finished', job, elapsed: 115_000 });

beforeEach(() => {
  calls = [];
  channel = null;
  world = {
    snapshot: snapshot({ steam: steamStatus({ signedIn: false, clientState: 'absent' }) }),
    artifacts: [
      artifact('runtime/sikarugir-11.0_1', { onboarding: true, state: 'available' }),
      artifact('renderer/dxmt-0.80', { onboarding: true, state: 'available' }),
      artifact('component/steamsetup-20240520', { onboarding: true, state: 'available' })
    ],
    steam: steamStatus({ signedIn: false, clientState: 'absent' }),
    games: []
  };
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
    steamBusy: false,
    steamError: null,
    note: null,
    updateError: null,
    rosettaHelp: false,
    downloadSizes: {}
  });
});

afterEach(() => {
  cleanup();
  clearMocks();
});

const installEverything = () => {
  world.artifacts = world.artifacts.map((a) => ({ ...a, state: 'installed' as const }));
};

/** /welcome with "Install" pressed and the onboarding job at its last step. */
async function onboardingAtItsLastStep() {
  await connect();
  render(Welcome);
  await tick(5);
  await fireEvent.click(screen.getByTestId('engine-install'));
  await tick();
  await send(started(1, 'onboard', 'Installing the game engine'), step(1, 5, 5, 'canaries'), {
    type: 'job',
    kind: 'progress',
    job: 1,
    done: 5,
    total: 5,
    unit: 'items',
    phase: 'hello64 pass'
  });
  expect(status('step-engine')).toBe('active');
}

describe('/welcome after the onboarding job (row 38: it stayed "Installing… 100%")', () => {
  it('reads the artifact list again as the core announces each installed artifact', async () => {
    await onboardingAtItsLastStep();
    const before = count('artifacts_list');
    installEverything();
    await send({
      type: 'artifact',
      kind: 'installed',
      artifact: { id: 'runtime/sikarugir-11.0_1', version: '11.0_1', sha256: '00'.repeat(32) }
    });
    expect(count('artifacts_list')).toBeGreaterThan(before);
    expect(status('step-engine')).toBe('done');
    expect(screen.getByTestId('engine-installed')).toBeTruthy();
  });

  it('reads it again when the job ends, even when no artifact event came', async () => {
    await onboardingAtItsLastStep();
    installEverything();
    await send(finished(1));
    expect(status('step-engine')).toBe('done');
    expect(screen.getByTestId('step-engine').textContent).not.toContain(en.welcome.status.active);
    expect(status('step-graphics')).toBe('done');
    expect((screen.getByTestId('welcome-finish') as HTMLButtonElement).disabled).toBe(false);
  });
});

describe('the sign-in card after a QR sign-in (row 38: it stayed "Waiting")', () => {
  async function scanned() {
    render(Welcome);
    await tick(5);
    expect(status('step-steam')).toBe('pending');
    await fireEvent.click(screen.getByTestId('steam-signin'));
    await send({ type: 'steam', kind: 'qrChallenge', svg: '<svg xmlns="http://www.w3.org/2000/svg"/>', expiresInS: 30 });
    expect(screen.getByTestId('qr')).toBeTruthy();
    expect(status('step-steam')).toBe('active');
    world.steam = steamStatus({ signedIn: true, persona: 'Player', clientState: 'absent' });
    await send({ type: 'steam', kind: 'signedIn', persona: 'Player' });
  }

  it('lands on the Steam status the snapshot carries', async () => {
    await connect();
    await scanned();
    expect(status('step-steam')).toBe('done');
    expect(screen.getByTestId('steam-signed-in').textContent).toContain('Player');
    expect(count('steam_status')).toBe(0);
  });

  it('reads the status itself when the snapshot had none (the product core before this fix)', async () => {
    world.snapshot = snapshot({ steam: null });
    await connect();
    await scanned();
    expect(count('steam_status')).toBe(1);
    expect(status('step-steam')).toBe('done');
    expect(screen.getByTestId('steam-signed-in').textContent).toContain('Player');
  });

  // Row 38's "Show Code did nothing" (cause not in the evidence): while Steam is asked for a code
  // the button says so, and a failed press shows on the card, not only at the top of the page.
  it('says it is asking Steam for a code, and shows a failed press on the card', async () => {
    let answer: (v: unknown) => void = () => undefined;
    let fail = false;
    await connect({
      steam_signin_begin: () => {
        if (fail) throw { kind: 'network', message: 'Steam did not answer', detail: null, space: null, notImplemented: false };
        return new Promise((r) => (answer = r));
      }
    });
    render(Welcome);
    await tick(5);
    const button = () => screen.getByTestId('steam-signin') as HTMLButtonElement;
    await fireEvent.click(button());
    await tick();
    expect(button().disabled).toBe(true);
    expect(button().textContent).toBe(en.welcome.steam.asking);
    answer({ svg: '<svg xmlns="http://www.w3.org/2000/svg"/>', expiresInS: 30 });
    await tick(5);
    expect(button().disabled).toBe(false);
    expect(button().textContent).toBe(en.welcome.steam.action);
    fail = true;
    await fireEvent.click(button());
    await tick(5);
    const card = screen.getByTestId('step-steam');
    expect(card.querySelector('[data-testid="steam-signin-error"] [role="alert"]')).toBeTruthy();
    expect(button().disabled).toBe(false);
  });

  it('goes back to "Show Code" when the account signs out', async () => {
    world.snapshot = snapshot({ steam: steamStatus({ signedIn: true, persona: 'Player' }) });
    await connect();
    render(Welcome);
    await tick(5);
    expect(status('step-steam')).toBe('done');
    await send({ type: 'steam', kind: 'signedOut' });
    expect(status('step-steam')).toBe('pending');
    expect(screen.getByTestId('steam-signin')).toBeTruthy();
  });
});

describe('the Library after a fresh sign-in (row 38: blank until a refresh from the CLI)', () => {
  it('says the owned list is on its way, then shows it as the core announces it', async () => {
    await connect();
    render(LibraryView);
    await tick(5);
    expect(screen.getByTestId('library-empty').textContent).toBe(en.library.empty);
    expect(screen.queryByTestId('library-refreshing')).toBeNull();

    // The core's sign-in started the refresh: the empty list is a loading one.
    await send(started(2, 'steamRefreshLibrary', 'Refresh the Steam library'), step(2, 1, 2, 'library'));
    expect(screen.getByTestId('library-refreshing').textContent).toBe(en.library.refreshed);
    expect(screen.getByTestId('library-empty').textContent).toBe(en.library.loading);

    // The owned list is cached: the core says so before its store step.
    world.games = [
      game('steam:588430', 'Fallout Shelter', { state: 'notInstalled' }),
      game('steam:356670', "Spooky's Jump Scare Mansion", { state: 'notInstalled' })
    ];
    await send({ type: 'library', kind: 'changed', ids: ['steam:588430', 'steam:356670'] }, step(2, 2, 2, 'store'));
    expect(screen.getAllByTestId('game-tile')).toHaveLength(2);
    expect(screen.getByTestId('library-count').textContent).toContain('2');
    expect(screen.getByTestId('library-refreshing')).toBeTruthy();

    await send({ type: 'library', kind: 'changed', ids: ['steam:588430', 'steam:356670'] }, finished(2));
    expect(screen.queryByTestId('library-refreshing')).toBeNull();
    expect(screen.getAllByTestId('game-tile')).toHaveLength(2);
  });

  it('keeps "No games match" for a search while the list is on its way', async () => {
    await connect();
    render(LibraryView);
    await tick(5);
    await fireEvent.input(screen.getByTestId('library-search'), { target: { value: 'shelter' } });
    await send(started(2, 'steamRefreshLibrary'));
    expect(screen.getByTestId('library-empty').textContent).toBe(en.library.emptySearch);
  });
});

describe('/downloads (block 7: a Done job read "Step 3 of 4 · first client start (pinned)")', () => {
  it('shows no step for a job that ended, and keeps it for one that runs or was interrupted', async () => {
    await connect();
    render(Downloads);
    await tick(5);
    const label = 'first client start (pinned)';
    const words = 'Starting Steam for the first time';
    await send(
      started(3, 'steamRepairClient', 'Rebuilding the Steam client'),
      step(3, 3, 4, label, words),
      finished(3),
      started(4, 'steamRepairClient', 'Rebuilding the Steam client'),
      step(4, 3, 4, label, words),
      { type: 'job', kind: 'cancelled', job: 4 },
      started(5, 'steamRepairClient', 'Rebuilding the Steam client'),
      step(5, 3, 4, label, words),
      { type: 'job', kind: 'failed', job: 5, error: { kind: 'internal', message: 'boom', detail: null, space: null }, retryable: false },
      started(6, 'steamRepairClient', 'Rebuilding the Steam client'),
      step(6, 3, 4, label, words),
      started(7, 'installArtifact', 'Installing DXMT 0.80', 'Installing renderer/dxmt-0.80'),
      step(7, 2, 8, 'fetch'),
      { type: 'job', kind: 'interrupted', job: 7, error: null }
    );
    const row = (id: number) => {
      const r = screen.getAllByTestId('job-row').find((x) => x.getAttribute('data-job') === String(id));
      if (!r) throw new Error(`no row for job ${id}`);
      return r;
    };
    const step3 = en.downloads.step.replace('{step}', '3').replace('{of}', '4');
    for (const ended of [3, 4, 5]) {
      expect(row(ended).textContent, `job ${ended}`).not.toContain(step3);
      expect(row(ended).textContent, `job ${ended}`).not.toContain(words);
    }
    expect(row(3).getAttribute('data-status')).toBe('succeeded');
    expect(row(4).getAttribute('data-status')).toBe('cancelled');
    expect(row(6).textContent).toContain(`${step3} · ${words}`);
    expect(row(6).textContent).not.toContain(label);
    expect(row(7).textContent).toContain(en.downloads.step.replace('{step}', '2').replace('{of}', '8'));
  });
});

describe('job rows say what a person reads (M4.5 polish item 1)', () => {
  it("shows the core's title and step words, never its label, step key or phase key", async () => {
    await connect();
    render(Downloads);
    await tick(5);
    await send(
      started(1, 'onboard', 'Installing the game engine', 'Installing the game engine'),
      step(1, 2, 9, 'component/steamsetup-20240520', "Valve's Steam installer"),
      { type: 'job', kind: 'progress', job: 1, done: 5, total: 10, unit: 'bytes', phase: 'fetch' },
      started(2, 'resetPrefix', 'Resetting the settings of Alpha (keeping saves)', 'Resetting g-alpha-67e29fb3 (keeping saves)'),
      step(2, 1, 1, 'reset', 'Resetting'),
      started(3, 'steamAdopt', 'Adopting a Steam library', 'Adopt the Steam library at /Users/someone/Library/Steam'),
      // A step the core has no words for shows none; a phase is shown in words.
      step(3, 1, 2, 'brand-new-step'),
      started(4, 'installArtifact', 'Installing DXMT 0.80', 'Installing renderer/dxmt-0.80'),
      { type: 'job', kind: 'progress', job: 4, done: 5, total: 10, unit: 'bytes', phase: 'fetch' },
      started(5, 'buildDiagBundle', 'Creating a diagnostics bundle for Fallout Shelter', 'diagnostics bundle for steam:588430'),
      finished(5)
    );
    const rows = screen.getAllByTestId('job-row');
    const text = rows.map((r) => r.textContent ?? '').join('\n');
    for (const raw of ['component/', 'g-alpha-67e29fb3', '/Users/', 'renderer/', 'steam:588430', 'brand-new-step', 'reset ·', 'fetch']) {
      expect(text, raw).not.toContain(raw);
    }
    const row = (id: number) => rows.find((x) => x.getAttribute('data-job') === String(id));
    expect(row(1)?.textContent).toContain("Valve's Steam installer");
    expect(row(2)?.querySelector('[data-testid="job-title"]')?.textContent).toBe('Resetting the settings of Alpha (keeping saves)');
    expect(row(3)?.textContent).toContain(en.downloads.step.replace('{step}', '1').replace('{of}', '2'));
    expect(row(4)?.textContent).toContain(en.downloads.phases.fetch);
    expect(row(5)?.querySelector('[data-testid="job-title"]')?.textContent).toBe('Created a diagnostics bundle for Fallout Shelter');
    for (const r of rows) expect(r.querySelector('progress')?.getAttribute('aria-label') ?? '').not.toContain('/');
  });
});

// The M3 sitting's small leftovers (WP-4.8): the engine card's size moved 495 MB → 624 MB → 2.0 GB
// while it installed, "Check this Mac" still said "no runtime installed" after the install, and a
// Done row on /downloads kept the title "Installing…".
describe('M3 sitting leftovers', () => {
  it('the engine card shows one download size from start to end', async () => {
    await onboardingAtItsLastStep();
    const size = () => screen.getByTestId('engine-size').textContent?.trim();
    const parts = () => screen.getAllByTestId('engine-part').map((p) => p.querySelector('.hint')?.textContent);
    expect(size()).toBe(en.welcome.engine.body.replace('{size}', '300 MB'));
    expect(parts()).toEqual(['100 MB', '100 MB', '100 MB']);
    // Installed, the catalog reports each part's size on disk instead (larger), one at a time.
    world.artifacts = world.artifacts.map((a, i) => (i === 0 ? { ...a, state: 'installed' as const, size: 1_400_000_000 } : a));
    await send({ type: 'artifact', kind: 'installed', artifact: { id: 'runtime/sikarugir-11.0_1', version: '11.0_1', sha256: '00'.repeat(32) } });
    expect(size()).toBe(en.welcome.engine.body.replace('{size}', '300 MB'));
    world.artifacts = world.artifacts.map((a) => ({ ...a, state: 'installed' as const, size: 700_000_000 }));
    await send(finished(1));
    expect(status('step-engine')).toBe('done');
    expect(size()).toBe(en.welcome.engine.body.replace('{size}', '300 MB'));
    expect(parts()).toEqual(['100 MB', '100 MB', '100 MB']);
  });

  it('an engine installed before the window opened shows no download size', async () => {
    installEverything();
    await connect();
    render(Welcome);
    await tick(5);
    expect(screen.getByTestId('engine-size').textContent?.trim()).toBe(en.welcome.engine.bodyInstalled);
  });

  it('"Check this Mac" reads the system again when the engine job ends, without turning "Checking…"', async () => {
    let installed = false;
    await connect({
      doctor: () =>
        doctorReport({}, [{ id: 'runtime', status: installed ? 'ok' : 'warn', message: installed ? 'runtime installed' : 'no runtime installed' }])
    });
    render(Welcome);
    await tick(5);
    await fireEvent.click(screen.getByTestId('engine-install'));
    await tick();
    await send(started(1, 'onboard', 'Installing the game engine'), step(1, 5, 5, 'canaries'));
    expect(screen.getAllByTestId('doctor-check').some((c) => c.textContent?.includes('no runtime installed'))).toBe(true);
    const checks = () => screen.getAllByTestId('doctor-check').map((c) => c.textContent?.trim() ?? '');
    const before = count('doctor');
    installed = true;
    installEverything();
    await send(finished(1));
    expect(count('doctor')).toBe(before + 1);
    expect(checks().some((c) => c.includes('runtime installed') && !c.includes('no runtime'))).toBe(true);
    expect(status('step-check')).toBe('done');
  });

  it('a Done row says what was done, not "Installing…"', async () => {
    await connect();
    render(Downloads);
    await tick(5);
    await send(started(1, 'onboard', 'Installing the game engine'), finished(1), started(2, 'onboard', 'Installing the game engine'));
    const title = (id: number) =>
      screen.getAllByTestId('job-row').find((x) => x.getAttribute('data-job') === String(id))?.querySelector('[data-testid="job-title"]')?.textContent;
    expect(title(1)).toBe('Installed the game engine');
    expect(title(2)).toBe('Installing the game engine');
  });

  it('"Install Rosetta" shows macOS\'s own command (kickoff 11a, decision 1), and the FAQ is there', async () => {
    await connect({ doctor: () => doctorReport({ rosetta: 'Rosetta 2 is not installed' }) });
    render(Welcome);
    await tick(5);
    const panel = screen.getAllByTestId('failure').find((f) => f.dataset.kind === 'rosetta') as HTMLElement;
    expect(panel.querySelectorAll('button')).toHaveLength(1);
    expect(screen.getByTestId('rosetta-faq').querySelectorAll('[data-testid="faq-q"]')).toHaveLength(en.faq.rosetta.items.length);
    expect(screen.queryByTestId('rosetta-help')).toBeNull();
    const before = count('doctor');
    await fireEvent.click(panel.querySelector('button') as HTMLButtonElement);
    await tick(5);
    expect(screen.queryByTestId('error-notice')).toBeNull();
    expect(screen.getByTestId('rosetta-command').textContent).toBe('softwareupdate --install-rosetta');
    expect(screen.getByTestId('rosetta-help').querySelector('[data-testid="rosetta-faq"]')).not.toBeNull();
    expect(count('doctor')).toBe(before + 1);
  });

  it('the Rosetta help: the command to copy, Check Again and the FAQ', async () => {
    await connect({ doctor: () => doctorReport({ rosetta: 'Rosetta 2 is not installed' }) });
    const writeText = vi.fn(async (_t: string) => undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    try {
      render(Welcome);
      await tick(5);
      expect(screen.queryByTestId('rosetta-help')).toBeNull();
      // What `showRosettaHelp`, the default Rosetta action, does.
      onboarding.rosettaHelp = true;
      await tick(5);
      expect(screen.queryByTestId('error-notice')).toBeNull();
      expect(screen.getByTestId('rosetta-command').textContent).toBe('softwareupdate --install-rosetta');
      await fireEvent.click(screen.getByTestId('rosetta-copy'));
      await tick();
      expect(writeText).toHaveBeenCalledWith('softwareupdate --install-rosetta');
      expect(screen.getByTestId('rosetta-note').textContent).toBe(en.welcome.rosetta.copied);
      expect(screen.getByTestId('rosetta-help').querySelector('[data-testid="rosetta-faq"]')).not.toBeNull();
      const before = count('doctor');
      await fireEvent.click(screen.getByTestId('rosetta-check'));
      await tick(5);
      expect(count('doctor')).toBe(before + 1);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
