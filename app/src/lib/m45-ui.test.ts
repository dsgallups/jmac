// M4.5 WP-4.5.1 "First run and library" against mocked IPC: /welcome reads Downloads only when
// asked (G10), shows the four checks in plain words with the doctor's own lines under Details
// (G31), offers the /engines D3DMetal wizard with Apple's page (G14), says the Steam sign-in needs
// the Steam Mobile app and is optional (G17), and asks for notifications at Start Playing (G37);
// the empty library offers Add Game…, Run Installer… and Steam's sign-in (G13); the game page
// offers Remove or Uninstall after a native alert (G19), "Sign In to Steam" when Steam's window
// waits for the user (G6), and the Local Network line before a first Play (G36).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { ArtifactView, DoctorCheck, DoctorReport, GameDetail, GameSummary } from './bindings.ts';
import { core } from './core.svelte.ts';
import { jobOrigins } from './joborigins.svelte.ts';
import { onboarding } from './onboarding.svelte.ts';
import { playControl } from './playcontrol.svelte.ts';
import { emptyState } from './reduce.ts';
import en from './strings/en.json';
import { appInfo, artifact, doctorReport, game, jobUi, steamStatus, tick } from './testing.ts';
import { FAILURE_ACTION, plainChecks } from './welcome.ts';
import { warmer } from './warm.ts';
import GameView from './components/GameView.svelte';
import LibraryView from './components/LibraryView.svelte';

const goto = vi.fn(async (_url: string) => undefined);
vi.mock('$app/navigation', () => ({ goto: (url: string) => goto(url) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/welcome'), status: 200, error: null, params: {} } }));

const Welcome = (await import('../routes/welcome/+page.svelte')).default;
const Engines = (await import('../routes/engines/+page.svelte')).default;

const f = en.firstRun;
const LOCAL = 'local:0b5e6f3a-2c1d-4e8f-9a7b-1c2d3e4f5a6b';
const STEAM = 'steam:588430';

let calls: Array<[string, Record<string, unknown>]> = [];
let doctor: DoctorReport = doctorReport();
let artifacts: ArtifactView[] = [];
let games: GameSummary[] = [];
let details: Record<string, GameDetail> = {};
let confirmAnswer = true;
let picked: string | null = null;
const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);

function detailOf(s: GameSummary, over: Partial<GameDetail> = {}): GameDetail {
  return {
    summary: s,
    builds: [{ platform: 'windows', arches: ['x86_64'], drm: { kind: 'none' } }],
    scan: null,
    prefix: 'g-alpha-67e29fb3',
    chain: ['dxmt-0.80'],
    gameMode: null,
    cloud: null,
    steamLaunch: null,
    flags: [],
    lastSession: null,
    installDir: null,
    ...over
  };
}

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
        return { experimentalRenderers: false };
      case 'd3dmetal_detect':
        return { path: '/Users/x/Downloads/Evaluation_environment_for_Windows_games_3.0.dmg', name: 'Evaluation_environment_for_Windows_games_3.0.dmg', size: 25_000_000 };
      case 'games_list':
        return { games, total: games.length, offset: 0 };
      case 'game_get':
        return details[a.id as string];
      case 'confirm_destructive':
        return confirmAnswer;
      case 'pick_path':
        return picked;
      case 'game_add_local':
        return game(LOCAL, 'Hello');
      case 'game_run_installer':
      case 'game_remove':
      case 'steam_uninstall':
      case 'd3dmetal_import':
        return { job: 42 };
      case 'notifications_ask':
        return true;
      case 'snapshots_list':
        return [];
      default:
        // Everything else a page asks for in passing (hints, the log tail, the warm-up).
        return null;
    }
  });
}

beforeEach(() => {
  calls = [];
  doctor = doctorReport();
  confirmAnswer = true;
  picked = null;
  artifacts = [
    artifact('runtime/sikarugir-11.0_1', { onboarding: true }),
    artifact('renderer/dxmt-0.80', { onboarding: true })
  ];
  games = [];
  details = {};
  core.ui = emptyState();
  core.info = null;
  core.ui.steam = steamStatus({ signedIn: true, persona: 'Player', clientState: 'ready' });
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
    busy: false,
    error: null,
    note: null,
    updateError: null,
    rosettaHelp: false
  });
  sessionStorage.clear();
  jobOrigins.clear();
  playControl.reset();
  warmer.enabled = false;
  goto.mockClear();
  serve();
});

afterEach(() => {
  cleanup();
  clearMocks();
});

describe('/welcome (M4.5)', () => {
  it('G10: opening /welcome reads no Downloads; Look in Downloads does, with a line that macOS may ask', async () => {
    render(Welcome);
    await tick(5);
    expect(screen.getByTestId('step-check').getAttribute('data-status')).toBe('done');
    expect(called('d3dmetal_detect')).toHaveLength(0);
    expect(screen.queryByTestId('d3dmetal-found')).toBeNull();
    expect(screen.getByTestId('d3dmetal-look-note').textContent).toBe(f.d3dmetalLookNote);
    await fireEvent.click(screen.getByTestId('d3dmetal-look'));
    await tick();
    expect(called('d3dmetal_detect')).toHaveLength(1);
    expect(screen.getByTestId('d3dmetal-found').textContent).toContain('Evaluation_environment_for_Windows_games_3.0.dmg');
    await fireEvent.click(screen.getByTestId('d3dmetal-import-found'));
    await tick();
    expect(called('d3dmetal_import')).toEqual([{ dmg: '/Users/x/Downloads/Evaluation_environment_for_Windows_games_3.0.dmg' }]);
  });

  it('G10: /engines reads no Downloads until asked either', async () => {
    render(Engines);
    await tick(5);
    expect(screen.getAllByTestId('wizard-step')).toHaveLength(3);
    expect(called('d3dmetal_detect')).toHaveLength(0);
    await fireEvent.click(screen.getByTestId('d3dmetal-look'));
    await tick();
    expect(called('d3dmetal_detect')).toHaveLength(1);
  });

  it('G31: four plain checks, and the doctor\'s own lines only under Details', async () => {
    doctor = doctorReport({}, [
      { id: 'lanes', status: 'warn', message: 'no runtime installed: run `jmac artifacts import-local`' },
      { id: 'moltenvk_icd', status: 'ok', message: 'MoltenVK ICD present' }
    ]);
    core.info = appInfo({ macos: '26.1' });
    render(Welcome);
    await tick(5);
    const plain = screen.getAllByTestId('welcome-check');
    expect(plain.map((c) => c.getAttribute('data-id'))).toEqual(['macos', 'rosetta', 'apfs', 'space']);
    expect(plain.map((c) => c.textContent?.replace(/^\s*✓\s*/, '').trim())).toEqual([
      'macOS 26.1 works with jmac',
      f.check.rosetta.ok,
      f.check.apfs.ok,
      f.check.space.ok
    ]);
    const plainText = plain.map((c) => c.textContent).join(' ');
    expect(plainText).not.toContain('jmac artifacts');
    const details = screen.getByTestId('doctor-details');
    expect(details.tagName).toBe('DETAILS');
    expect((details as HTMLDetailsElement).open).toBe(false);
    expect(details.querySelector('summary')?.textContent).toBe(f.check.details);
    const raw = [...details.querySelectorAll('[data-testid="doctor-check"]')].map((c) => c.getAttribute('data-id'));
    expect(raw).toEqual(['macos', 'rosetta', 'apfs', 'space', 'lanes', 'moltenvk_icd']);
  });

  it('G31: a missing Rosetta reads plainly and its button still runs the onboarding store\'s Rosetta action', async () => {
    doctor = doctorReport({ rosetta: 'Rosetta 2 is not installed' });
    const act = vi.spyOn(onboarding, 'act');
    try {
      render(Welcome);
      await tick(5);
      const row = screen.getAllByTestId('welcome-check').find((c) => c.getAttribute('data-id') === 'rosetta')!;
      expect(row.getAttribute('data-status')).toBe('fail');
      expect(row.textContent).toContain(f.check.rosetta.fail);
      expect(screen.getByTestId('failure').getAttribute('data-kind')).toBe('rosetta');
      const before = called('doctor').length;
      await fireEvent.click(screen.getByTestId('failure-action'));
      await tick(5);
      // The button goes through the store's failure action, which runs its Rosetta action (what
      // that does is WP-4.5.2's) and then checks again; this test pins only the wiring.
      expect(act).toHaveBeenCalledTimes(1);
      expect(act.mock.calls[0]?.[0].kind).toBe('rosetta');
      expect(FAILURE_ACTION.rosetta).toBe('installRosetta');
      expect(called('doctor').length).toBeGreaterThan(before);
    } finally {
      act.mockRestore();
    }
  });

  it('G32: "Check for Updates" with no answer says "Couldn\'t check for updates", and Try Again checks for updates again', async () => {
    let fails = true;
    serve({
      update_check: () => {
        if (fails) throw { kind: 'notFound', message: "Couldn't check for updates: no published release list was found", detail: null, space: null, notImplemented: false };
        return null;
      }
    });
    render(Welcome);
    await tick(5);
    const doctorCalls = called('doctor').length;
    await onboarding.act({ kind: 'pruned', detail: '', required: null, available: null, job: 7 }, { goto });
    await tick();
    const failed = screen.getByTestId('update-failed');
    expect(failed.dataset.kind).toBe('notFound');
    expect(failed.textContent).toContain(en.recovery.update.failed);
    expect(failed.textContent).toContain(en.recovery.update.notFound);
    expect(failed.textContent).not.toContain(en.error.notFound.title);
    expect(screen.queryByTestId('error-notice')).toBeNull();
    fails = false;
    await fireEvent.click(failed.querySelector('button')!);
    await tick(3);
    expect(called('update_check')).toHaveLength(2);
    expect(called('doctor')).toHaveLength(doctorCalls);
    expect(screen.queryByTestId('update-failed')).toBeNull();
    expect(screen.getByTestId('welcome-note').textContent).toBe(en.welcome.updateNone);
  });

  it('G5: leaving /welcome ends Install Rosetta\'s "check again when jmac is active" watch', async () => {
    doctor = doctorReport({ rosetta: 'Rosetta 2 is not installed' });
    render(Welcome);
    await tick(5);
    await fireEvent.click(screen.getByTestId('failure-action'));
    await tick(5);
    expect(called('rosetta_install')).toHaveLength(1);
    const before = called('doctor').length;
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(called('doctor')).toHaveLength(before + 1);
    // The page goes away: wintomac active again checks nothing more.
    cleanup();
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(called('doctor')).toHaveLength(before + 1);
  });

  it('G14: the D3DMetal step is optional, names Apple\'s toolkit, the Apple Account and the file, and opens Apple\'s page', async () => {
    render(Welcome);
    await tick(5);
    const step = screen.getByTestId('step-d3dmetal');
    expect(step.textContent).toContain(en.welcome.d3dmetal.optional);
    expect(step.textContent).toContain('Game Porting Toolkit');
    expect(step.textContent).toContain('Apple Account');
    expect(step.textContent).toContain('Evaluation environment for Windows games');
    expect(step.textContent).toContain('never downloads');
    await fireEvent.click(screen.getByTestId('d3dmetal-open-apple'));
    await tick();
    expect(called('open_known_page')).toEqual([{ page: 'gptkDownload' }]);
    expect(step.textContent).toContain(en.engines.d3dmetalWizard.opened);
    await fireEvent.click(screen.getByTestId('d3dmetal-skip'));
    expect(screen.getByTestId('step-d3dmetal').getAttribute('data-status')).toBe('skipped');
  });

  it('G17: before the QR, the Steam step says it needs the Steam Mobile app and is optional', async () => {
    core.ui.steam = steamStatus({ signedIn: false });
    render(Welcome);
    await tick(5);
    expect(screen.getByTestId('steam-needs-phone').textContent).toContain('Steam Mobile app');
    expect(screen.getByTestId('steam-optional').textContent).toBe(f.steamOptional);
    expect(f.steamOptional).toContain('without Steam');
  });

  it('G37: Start Playing asks for notifications (with a line on why), then opens the library', async () => {
    artifacts = artifacts.map((a) => ({ ...a, state: 'installed' as const }));
    render(Welcome);
    await tick(5);
    expect(screen.getByTestId('welcome-notify-note').textContent).toBe(f.notify);
    expect(called('notifications_ask')).toHaveLength(0);
    await fireEvent.click(screen.getByTestId('welcome-finish'));
    await tick();
    expect(called('notifications_ask')).toHaveLength(1);
    expect(goto).toHaveBeenCalledWith('/library');
  });

  it('G37: a failed ask never keeps the user from the library', async () => {
    serve({
      notifications_ask: () => {
        throw { kind: 'internal', message: 'x', detail: null, space: null, notImplemented: false };
      }
    });
    artifacts = artifacts.map((a) => ({ ...a, state: 'installed' as const }));
    render(Welcome);
    await tick(5);
    await fireEvent.click(screen.getByTestId('welcome-finish'));
    await tick();
    expect(goto).toHaveBeenCalledWith('/library');
  });
});

describe('plainChecks (G31)', () => {
  it('reads a macOS warning as fine, keeps the other verdicts, and leaves out what the report lacks', () => {
    const r = doctorReport({ space: 'below the 5.0 GB reserve' });
    r.checks[0]!.status = 'warn';
    r.checks = r.checks.filter((c) => c.id !== 'apfs');
    expect(plainChecks(r, f.check, '26.1')).toEqual([
      { id: 'macos', status: 'ok', text: 'macOS 26.1 works with jmac' },
      { id: 'rosetta', status: 'ok', text: f.check.rosetta.ok },
      { id: 'space', status: 'fail', text: f.check.space.fail }
    ]);
    expect(plainChecks(doctorReport({ macos: '14.6' }), f.check, null)[0]).toEqual({ id: 'macos', status: 'fail', text: f.check.macos.fail });
    expect(plainChecks(doctorReport(), f.check, null)[0]?.text).toBe(f.check.macos.okUnknown);
  });

  it('says so when the macOS version could not be read, and tells an old macOS from a known problem', () => {
    const unreadable = doctorReport();
    unreadable.checks[0] = { id: 'macos', status: 'warn', message: 'unreadable: sysctl failed' };
    expect(plainChecks(unreadable, f.check, '')[0]).toEqual({ id: 'macos', status: 'warn', text: f.check.macos.unknown });
    expect(f.check.macos.unknown).not.toContain('works');
    const broken = doctorReport();
    broken.checks[0] = { id: 'macos', status: 'fail', message: 'macOS 26.1 (25B78) is known broken for dxmt-0.80: …' };
    expect(plainChecks(broken, f.check, '26.1')[0]?.text).toBe(f.check.macos.fail);
    expect(f.check.macos.fail).not.toContain('too old');
    expect(f.check.macos.fail).toContain('newer jmac');
    expect(plainChecks(doctorReport({ macos: '14.6' }), f.check, '14.6')[0]?.text).toBe(f.check.macos.failOld);
  });

  it('says free space could not be read for an unreadable space warning, not that it is getting low', () => {
    const unreadable = doctorReport();
    unreadable.checks = unreadable.checks.map(
      (c): DoctorCheck => (c.id === 'space' ? { id: 'space', status: 'warn', message: 'unreadable: statfs failed' } : c)
    );
    const line = plainChecks(unreadable, f.check, '26.1').find((c) => c.id === 'space');
    expect(line).toEqual({ id: 'space', status: 'warn', text: f.check.space.unknown });
    expect(f.check.space.unknown).not.toContain('low');
    const low = doctorReport();
    low.checks = low.checks.map((c): DoctorCheck => (c.id === 'space' ? { id: 'space', status: 'warn', message: '6.0 GB free (low)' } : c));
    expect(plainChecks(low, f.check, '26.1').find((c) => c.id === 'space')?.text).toBe(f.check.space.warn);
  });
});

describe('the empty library (G13)', () => {
  it('offers Add Game… and Run Installer… (the File menu\'s actions) and Steam\'s sign-in while signed out', async () => {
    core.ui.steam = steamStatus({ signedIn: false });
    render(LibraryView, { goto });
    await tick(5);
    expect(screen.getByTestId('library-empty').textContent).toBe(en.library.empty);
    expect(screen.getByTestId('library-add-game').textContent).toBe(f.library.addGame);
    expect(screen.getByTestId('library-run-installer').textContent).toBe(f.library.runInstaller);

    picked = '/Users/x/Games/hello64.exe';
    await fireEvent.click(screen.getByTestId('library-add-game'));
    await tick();
    expect(called('pick_path')).toEqual([{ kind: 'executable' }]);
    expect(called('game_add_local')).toEqual([{ request: { exe: '/Users/x/Games/hello64.exe', title: null } }]);

    picked = '/Users/x/Downloads/setup_game.exe';
    await fireEvent.click(screen.getByTestId('library-run-installer'));
    await tick();
    expect(called('pick_path')[1]).toEqual({ kind: 'installer' });
    expect(called('game_run_installer')).toEqual([{ path: '/Users/x/Downloads/setup_game.exe' }]);
    expect(goto).toHaveBeenCalledWith('/downloads');

    await fireEvent.click(screen.getByTestId('library-steam-signin'));
    expect(goto).toHaveBeenCalledWith('/steam');
  });

  it('a cancelled picker adds nothing; signed in, there is no Steam sign-in', async () => {
    render(LibraryView, { goto });
    await tick(5);
    expect(screen.queryByTestId('library-steam-signin')).toBeNull();
    await fireEvent.click(screen.getByTestId('library-add-game'));
    await tick();
    expect(called('pick_path')).toHaveLength(1);
    expect(called('game_add_local')).toHaveLength(0);
  });

  it('a search with no match is not an empty library', async () => {
    render(LibraryView, { goto });
    await tick(5);
    const search = screen.getByTestId('library-search') as HTMLInputElement;
    await fireEvent.input(search, { target: { value: 'nothing' } });
    await tick(5);
    expect(screen.getByTestId('library-empty').textContent).toBe(en.library.emptySearch);
    expect(screen.queryByTestId('library-start')).toBeNull();
  });
});

describe('the game page (M4.5)', () => {
  function local(over: Partial<GameDetail> = {}) {
    const s = game(LOCAL, 'Alpha');
    details[LOCAL] = detailOf(s, over);
    games = [s];
  }
  function steam(over: Partial<GameSummary> = {}, d: Partial<GameDetail> = {}) {
    const s = game(STEAM, 'Fallout Shelter', over);
    details[STEAM] = detailOf(s, { builds: [{ platform: 'windows', arches: ['x86_64'], drm: { kind: 'steamworks' } }], ...d });
    games = [s];
  }

  it('G19: a game added here offers Remove, which asks first and keeps the picked files', async () => {
    local();
    const onremoved = vi.fn();
    render(GameView, { id: LOCAL, onremoved });
    await screen.findByTestId('game-title');
    expect(screen.queryByTestId('game-uninstall')).toBeNull();
    confirmAnswer = false;
    await fireEvent.click(screen.getByTestId('game-remove'));
    await tick();
    expect(called('confirm_destructive')).toHaveLength(1);
    expect(called('game_remove')).toHaveLength(0);
    confirmAnswer = true;
    await fireEvent.click(screen.getByTestId('game-remove'));
    await tick();
    const prompt = called('confirm_destructive')[1]?.prompt as { title: string; message: string; confirm: string };
    expect(prompt.title).toBe('Remove Alpha from your library?');
    expect(prompt.message).toBe(f.game.removeBodyKeep.replace('{title}', 'Alpha'));
    expect(prompt.message).toContain('stay where they are');
    expect(prompt.message).toContain('saves jmac kept for it stay on this Mac');
    expect(prompt.message).not.toContain('forgets');
    expect(prompt.confirm).toBe(f.game.removeConfirm);
    expect(called('game_remove')).toEqual([{ id: LOCAL, deleteFiles: false }]);
    // The job ends: the game is gone, and the route goes back to the library.
    core.ui.jobs[42] = jobUi(42, { kind: 'removeGame', status: 'succeeded' });
    await tick();
    expect(screen.getByTestId('game-removed').textContent).toBe(f.game.removed);
    expect(onremoved).toHaveBeenCalledTimes(1);
  });

  it('G19: a game jmac installed takes its files with it, and the alert says so', async () => {
    local({ filesDeletable: true });
    render(GameView, { id: LOCAL });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-remove'));
    await tick();
    const prompt = called('confirm_destructive')[0]?.prompt as { message: string };
    expect(prompt.message).toBe(f.game.removeBodyDelete.replace('{title}', 'Alpha'));
    expect(prompt.message).toContain('saved inside its own folder is deleted');
    expect(prompt.message).toContain('stay on this Mac');
    expect(called('game_remove')).toEqual([{ id: LOCAL, deleteFiles: true }]);
  });

  it('G19: an installed Steam title offers Uninstall, which deletes its files and keeps it in the library', async () => {
    steam();
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.queryByTestId('game-remove')).toBeNull();
    await fireEvent.click(screen.getByTestId('game-uninstall'));
    await tick();
    const prompt = called('confirm_destructive')[0]?.prompt as { title: string; message: string; confirm: string };
    expect(prompt.title).toBe('Uninstall Fallout Shelter?');
    expect(prompt.message).toBe(f.game.uninstallBody);
    expect(prompt.message).toContain('stays in your library');
    // Its install folder goes, and with it any save a game keeps next to its files.
    expect(prompt.message).toContain('saved inside its own folder is deleted');
    expect(prompt.confirm).toBe(f.game.uninstallConfirm);
    expect(called('steam_uninstall')).toEqual([{ appid: 588430, deleteFiles: true }]);
    // The note shows beside the buttons at the foot of the page, not at the top: in the same
    // section as the buttons, and after them.
    const manage = screen.getByTestId('game-manage');
    const notes = screen.getAllByTestId('game-note');
    expect(notes).toHaveLength(1);
    expect(notes[0]!.textContent).toBe(en.game.started);
    expect(notes[0]!.parentElement).toBe(manage.parentElement);
    expect(manage.compareDocumentPosition(notes[0]!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('G19: the Uninstall note goes when its job ends, and when Uninstall is no longer offered', async () => {
    steam();
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-uninstall'));
    await tick();
    expect(screen.getByTestId('game-note').textContent).toBe(en.game.started);
    // While the job runs, the note stays.
    core.ui.jobs[42] = jobUi(42, { kind: 'steamUninstall', status: 'running' });
    await tick();
    expect(screen.getByTestId('game-note').textContent).toBe(en.game.started);
    // It failed: its error shows, and the note is gone.
    core.ui.jobs[42] = jobUi(42, {
      kind: 'steamUninstall',
      status: 'failed',
      error: { kind: 'internal', message: 'the files could not be deleted', detail: null, space: null }
    });
    await tick();
    expect(screen.queryByTestId('game-note')).toBeNull();
    cleanup();
    // Uninstall is no longer offered (the game is not installed any more): the note goes too.
    core.ui.jobs = {};
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-uninstall'));
    await tick();
    expect(screen.getByTestId('game-note').textContent).toBe(en.game.started);
    steam({ state: 'notInstalled' });
    core.ui.libraryRev++;
    await tick(3);
    expect(screen.queryByTestId('game-uninstall')).toBeNull();
    expect(screen.queryByTestId('game-note')).toBeNull();
  });

  it('G19: a refused Uninstall shows its error beside the buttons', async () => {
    serve({
      steam_uninstall: () => {
        throw { kind: 'conflict', message: 'Fallout Shelter is running: stop it before you uninstall it', detail: null, space: null, notImplemented: false };
      }
    });
    steam();
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-uninstall'));
    await tick();
    const manage = screen.getByTestId('game-manage');
    const errors = screen.getAllByTestId('error-notice');
    expect(errors).toHaveLength(1);
    expect(errors[0]!.dataset.kind).toBe('conflict');
    // After the buttons, in the same section: not up at the top of the page.
    expect(errors[0]!.parentElement).toBe(manage.parentElement);
    expect(manage.compareDocumentPosition(errors[0]!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.queryByTestId('game-note')).toBeNull();
  });

  it('G19: an extra copy plays on after Uninstall, and the alert says which', async () => {
    steam({}, { otherCopies: [{ folder: 'lf-2', drive: 't', path: 'library-folder:lf-2', connected: true, bytes: null }] });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-uninstall'));
    await tick();
    const prompt = called('confirm_destructive')[0]?.prompt as { message: string };
    expect(prompt.message).toBe(f.game.uninstallBodyExtra.replace('{drive}', 'T'));
    expect(prompt.message).toContain("saved inside that copy's own folder is deleted");
  });

  it('G19: a Steam title that is not installed offers neither', async () => {
    steam({ state: 'notInstalled' });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.queryByTestId('game-uninstall')).toBeNull();
    expect(screen.queryByTestId('game-remove')).toBeNull();
  });

  it('G6: a session that ended needing Steam, with Steam waiting for the sign-in, offers Valve\'s window', async () => {
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    steam({ needsSteamClient: true }, { lastSession: { outcome: { kind: 'steamNotReady' }, renderer: null, p50Milli: null, p99Milli: null } });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    const card = screen.getByTestId('steam-signin-needed');
    expect(card.dataset.client).toBe('needsLogin');
    expect(card.textContent).toContain(f.game.steamSignIn.title);
    expect(card.textContent).toContain('press Play again');
    // It is the Windows Steam app's own sign-in, apart from the code scanned in wintomac.
    expect(card.textContent).toContain('Windows Steam app');
    expect(card.textContent).toContain('apart from the code you scanned');
    expect(screen.getByTestId('game-steam-signin').textContent).toBe(f.game.steamSignIn.action);
    await fireEvent.click(screen.getByTestId('game-steam-signin'));
    await tick();
    expect(called('steam_client_show')).toHaveLength(1);
    expect(screen.getByTestId('steam-window-opened').textContent).toBe(f.game.steamSignIn.opened);
  });

  it('G6: while Steam\'s window opens the button waits and says so, and a sign-in leaves "Press Play"', async () => {
    let answer: (v: null) => void = () => undefined;
    serve({ steam_client_show: () => new Promise<null>((resolve) => (answer = resolve)) });
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'stopped' });
    steam({}, { lastSession: { outcome: { kind: 'steamNotReady' }, renderer: null, p50Milli: null, p99Milli: null } });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    const button = screen.getByTestId('game-steam-signin') as HTMLButtonElement;
    await fireEvent.click(button);
    await tick();
    // The call is still waiting (a stopped client returns only after the sign-in).
    expect(button.disabled).toBe(true);
    expect(screen.getByTestId('steam-window-opening').textContent).toBe(f.game.steamSignIn.opening);
    expect(screen.queryByTestId('steam-window-opened')).toBeNull();
    // A click while it waits asks nothing more.
    await fireEvent.click(button);
    expect(called('steam_client_show')).toHaveLength(1);
    // The client starts: the card stays while the call waits.
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'starting' });
    await tick();
    expect(screen.getByTestId('steam-window-opening')).toBeTruthy();
    // The user signs in: the client is ready, and the card says to press Play.
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'ready' });
    answer(null);
    await tick(3);
    expect(screen.getByTestId('steam-client-signed-in').textContent).toBe(f.game.steamSignIn.signedIn);
    // Not /welcome's "signed in to Steam" line, which has its own id.
    expect(screen.queryByTestId('steam-signed-in')).toBeNull();
    expect(screen.queryByTestId('game-steam-signin')).toBeNull();
  });

  it('G6: a client that stops after the window opened takes the "window is open" line with it', async () => {
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    steam({ needsSteamClient: true }, { lastSession: { outcome: { kind: 'steamNotReady' }, renderer: null, p50Milli: null, p99Milli: null } });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-steam-signin'));
    await tick();
    expect(screen.getByTestId('steam-window-opened').textContent).toBe(f.game.steamSignIn.opened);
    expect(screen.getByTestId('steam-signin-needed').dataset.ask).toBe('shown');
    // The user quit Valve's window without signing in (or stopped Steam on the Steam page).
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'stopped' });
    await tick(3);
    const card = screen.getByTestId('steam-signin-needed');
    expect(card.dataset.client).toBe('stopped');
    expect(card.dataset.ask).toBe('idle');
    expect(card.textContent).toContain(f.game.steamSignIn.bodyStopped);
    expect(screen.queryByTestId('steam-window-opened')).toBeNull();
    expect((screen.getByTestId('game-steam-signin') as HTMLButtonElement).disabled).toBe(false);
    // Nor does it come back when the client asks for the sign-in again.
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    await tick(3);
    expect(screen.getByTestId('steam-signin-needed').dataset.client).toBe('needsLogin');
    expect(screen.queryByTestId('steam-window-opened')).toBeNull();
  });

  it('G6: signed in after the window opened, the card says to press Play, and the old line does not come back', async () => {
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    steam({ needsSteamClient: true }, { lastSession: { outcome: { kind: 'steamNotReady' }, renderer: null, p50Milli: null, p99Milli: null } });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-steam-signin'));
    await tick();
    expect(screen.getByTestId('steam-window-opened')).toBeTruthy();
    // The client logged on (the core's follow says starting, then ready).
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'starting' });
    await tick(3);
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'ready' });
    await tick(3);
    expect(screen.getByTestId('steam-client-signed-in').textContent).toBe(f.game.steamSignIn.signedIn);
    expect(screen.getByTestId('steam-signin-needed').dataset.ask).toBe('done');
    expect(screen.queryByTestId('steam-window-opened')).toBeNull();
    // Signed out later: the card asks again, without the stale "window is open" line.
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    await tick(3);
    expect(screen.getByTestId('steam-signin-needed').dataset.ask).toBe('idle');
    expect(screen.queryByTestId('steam-window-opened')).toBeNull();
    expect(screen.queryByTestId('steam-client-signed-in')).toBeNull();
  });

  it('G6: a failed open shows its error in the card and lets the user try again', async () => {
    serve({
      steam_client_show: () => {
        throw { kind: 'timeout', message: 'Steam did not sign in within 600 s', detail: null, space: null, notImplemented: false };
      }
    });
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    steam({ needsSteamClient: true });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    await fireEvent.click(screen.getByTestId('game-steam-signin'));
    await tick();
    const card = screen.getByTestId('steam-signin-needed');
    expect(card.querySelector('[data-testid="error-notice"]')?.getAttribute('data-kind')).toBe('timeout');
    expect(screen.getAllByTestId('error-notice')).toHaveLength(1);
    expect((screen.getByTestId('game-steam-signin') as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByTestId('steam-window-opening')).toBeNull();
    // The user signs in some other way (Show Steam Window on the Steam page): the client is
    // ready, the error is moot, and the card goes.
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'ready' });
    await tick(3);
    expect(screen.queryByTestId('steam-signin-needed')).toBeNull();
    expect(screen.queryByTestId('error-notice')).toBeNull();
    // Cleared, not only hidden: when the client asks for the sign-in again later, the card is
    // back without the old error (M4.5 polish item 4).
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    await tick(3);
    expect(screen.getByTestId('steam-signin-needed')).toBeTruthy();
    expect(screen.queryByTestId('error-notice')).toBeNull();
  });

  it('M4.5 polish item 6: a Steam title that plays in the Windows Steam app has no Reset Settings', async () => {
    steam({}, { prefix: 'steam-local-67e29fb3', steamPrefix: true });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.queryByTestId('reset-keep-saves')).toBeNull();
    expect(screen.getByTestId('reset-in-steam').textContent).toBe(en.game.resetInSteam);
    expect(en.game.resetInSteam).toContain(en.steam.client.title);
    cleanup();
    // In its own settings it has one.
    steam();
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.getByTestId('reset-keep-saves').textContent).toBe(en.game.reset);
    expect(screen.queryByTestId('reset-in-steam')).toBeNull();
  });

  it('G6: a stopped client after such a session still offers it; a running one does not', async () => {
    const ended = { lastSession: { outcome: { kind: 'steamNotReady' as const }, renderer: null, p50Milli: null, p99Milli: null } };
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'stopped' });
    steam({}, ended);
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.getByTestId('steam-signin-needed').dataset.client).toBe('stopped');
    expect(screen.getByTestId('steam-signin-needed').textContent).toContain(f.game.steamSignIn.bodyStopped);
    cleanup();
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'ready' });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.queryByTestId('steam-signin-needed')).toBeNull();
  });

  it('2026-11-29: the page warms no game that needs the Windows Steam app while that app waits for the sign-in', async () => {
    // A warm starts that app without its window; signed out, Valve's sign-in window flashed and
    // the start stopped the app again, under the user's click on "Sign In to Steam".
    warmer.enabled = true;
    serve({ settings_get: () => ({ speculativeWarm: true, experimentalRenderers: false }) });
    // A game is warmed at most once a minute, so each page view here is another game's.
    const view = async (id: string, clientState: 'needsLogin' | 'ready' | 'stopped', needsSteamClient: boolean) => {
      core.ui.steam = steamStatus({ signedIn: true, clientState });
      const s = game(id, 'Fallout Shelter', { needsSteamClient });
      details[id] = detailOf(s, { builds: [{ platform: 'windows', arches: ['x86_64'], drm: { kind: 'steamworks' } }] });
      games = [s];
      render(GameView, { id });
      await screen.findByTestId('game-title');
      await tick(5);
      cleanup();
    };
    await view('steam:1001', 'needsLogin', true);
    expect(called('game_warm')).toEqual([]);
    await view('steam:1002', 'ready', true);
    expect(called('game_warm')).toEqual([{ id: 'steam:1002' }]);
    await view('steam:1003', 'stopped', true);
    expect(called('game_warm')).toEqual([{ id: 'steam:1002' }, { id: 'steam:1003' }]);
    // A game that does not need that app is warmed whatever its state.
    await view('steam:1004', 'needsLogin', false);
    expect(called('game_warm')).toHaveLength(3);
    expect(called('game_warm')[2]).toEqual({ id: 'steam:1004' });
    // The skipped view did not count as a warm: signed in, the same game is warmed at once.
    await view('steam:1001', 'ready', true);
    expect(called('game_warm')).toHaveLength(4);
    expect(called('game_warm')[3]).toEqual({ id: 'steam:1001' });
  });

  it('2026-11-29: a library tile is not warmed either while the Windows Steam app waits for the sign-in', async () => {
    warmer.enabled = true;
    serve({ settings_get: () => ({ speculativeWarm: true, experimentalRenderers: false }) });
    const s = game('steam:1011', 'Fallout Shelter', { needsSteamClient: true });
    games = [s];
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'needsLogin' });
    render(LibraryView);
    const tile = (await screen.findAllByTestId('game-tile'))[0] as HTMLElement;
    await fireEvent.pointerEnter(tile);
    await tick(5);
    expect(called('game_warm')).toEqual([]);
    core.ui.steam = steamStatus({ signedIn: true, clientState: 'ready' });
    await fireEvent.pointerEnter(tile);
    await tick(5);
    expect(called('game_warm')).toEqual([{ id: 'steam:1011' }]);
  });

  it('G6: the notification says where to go, with or without a game', () => {
    expect(en.notify.steamLogin.body).toContain(f.game.steamSignIn.action);
    expect(en.notify.steamLogin.body).toContain(en.steam.client.show);
    expect(en.notify.steamLogin.body).toContain('Play again');
    expect(en.notify.steamLogin.body).not.toContain('Open the game');
  });

  it('G36: before a first Play, the Local Network line; after a session, none', async () => {
    local();
    render(GameView, { id: LOCAL });
    await screen.findByTestId('game-title');
    expect(screen.getByTestId('local-network-note').textContent).toBe(f.game.localNetwork);
    cleanup();
    local({ lastSession: { outcome: { kind: 'cleanExit', code: 0 }, renderer: 'dxmt-0.80', p50Milli: null, p99Milli: null } });
    render(GameView, { id: LOCAL });
    await screen.findByTestId('game-title');
    expect(screen.queryByTestId('local-network-note')).toBeNull();
  });

  it('G36: a first Play that stopped needing Steam started nothing, so the line stays', async () => {
    steam({}, { lastSession: { outcome: { kind: 'steamNotReady' }, renderer: null, p50Milli: null, p99Milli: null } });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.getByTestId('local-network-note').textContent).toBe(f.game.localNetwork);
  });

  it('G36: a game that is not installed has no Local Network line yet', async () => {
    steam({ state: 'notInstalled' });
    render(GameView, { id: STEAM });
    await screen.findByTestId('game-title');
    expect(screen.queryByTestId('local-network-note')).toBeNull();
  });
});
