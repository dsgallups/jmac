// WP-4.5.2 "no Terminal needed" against mocked IPC: every doctor check that can warn or fail maps
// to plain copy and an action (G12); /diagnostics' Stop Leftover Programs and Rebuild Index ask
// first; Install Rosetta asks macOS and checks again when the app is active again (G5); Settings'
// "Use jmac in Terminal" (G11); "Couldn't check for updates" instead of "up to date" (G32); and
// ErrorNotice's per-kind steps.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import type { CliLinkView, DoctorCheck, DoctorReport, IpcError } from '#lib/bindings.ts';
import { DOCTOR_ACTIONS, DOCTOR_CHECK_IDS, PAGE_OF, doctorFix, fixCopy } from './doctoractions.ts';
import { scrubPaths } from './diagnostics.ts';
import { CommandError } from './ipc.ts';
import { move } from './move.svelte.ts';
import { couldNotCheck } from './selftest/smokereal.ts';
import { updates } from './update.svelte.ts';
import en from './strings/en.json';
import { doctorReport, tick } from './testing.ts';
import ErrorNotice from './components/ErrorNotice.svelte';
import { plainWords, sentence, withheld } from './errorwords.ts';
import withheldCases from './__fixtures__/withheld.json';

vi.mock('$app/navigation', () => ({ goto: vi.fn(async () => undefined) }));
vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/diagnostics'), status: 200, error: null, params: {} } }));

const Diagnostics = (await import('../routes/diagnostics/+page.svelte')).default;
const Settings = (await import('../routes/settings/+page.svelte')).default;

/** `wtm_diag::doctor::CHECK_IDS` and the core's `data_root_depth` (docs/design/interfaces/cli.md). */
const RUST_CHECK_IDS = [
  'lanes',
  'moltenvk_icd',
  'macos',
  'rosetta',
  'apfs',
  'space',
  'screen_lock',
  'displays',
  'artifacts',
  'locks',
  'prefixes',
  'leaks',
  'staging',
  'windowserver',
  'steam',
  'sessions',
  'data_root_depth'
];

/** A `wintomac` CLI command in copy ("wintomac doctor --reindex", …). */
const CLI_COMMAND = /\bwintomac (doctor|artifacts|steam|canary|prefix|template|controllers|d3dmetal|update|run|game|library)\b/;

let calls: Array<[string, Record<string, unknown>]> = [];
const called = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);

function serve(handlers: Record<string, (a: Record<string, unknown>) => unknown>) {
  calls = [];
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push([cmd, a]);
    const h = handlers[cmd];
    if (h) return h(a);
    if (cmd === 'canary_reports') return [];
    if (cmd === 'settings_get')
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
    if (cmd === 'library_folders_list') return [];
    throw new Error(`unexpected ${cmd}`);
  });
}

afterEach(() => {
  cleanup();
  clearMocks();
  updates.reset();
});

const check = (id: string, status: DoctorCheck['status'], message = `${id} ${status}`): DoctorCheck => ({ id, status, message });

describe('doctor check ids → plain copy and an action (G12)', () => {
  it('lists every id the core reports', () => {
    expect([...DOCTOR_CHECK_IDS].sort()).toEqual([...RUST_CHECK_IDS].sort());
  });

  it('every check id that can warn or fail has plain copy and an action, and none names a command', () => {
    const labels = en.recovery.actions as Record<string, string>;
    for (const id of DOCTOR_CHECK_IDS) {
      const entry = DOCTOR_ACTIONS[id];
      for (const status of ['warn', 'fail'] as const) {
        const action = entry[status];
        if (action === null) continue;
        const copy = fixCopy(id, status);
        expect(copy, `${id}.${status}`).toBeTruthy();
        for (const banned of ['`', 'wineserver', 'Terminal', 'softwareupdate', 'xtask']) {
          expect(copy, `${id}.${status}`).not.toContain(banned);
        }
        expect(copy, `${id}.${status}`).not.toMatch(CLI_COMMAND);
        expect(doctorFix(check(id, status))).toEqual({ copy, action });
        if (action !== 'none') expect(labels[action] ?? PAGE_OF[action], `${id}.${status} → ${action}`).toBeTruthy();
      }
    }
    // An id the app does not know yet still gets a way forward.
    expect(doctorFix(check('new_check', 'fail'))).toEqual({ copy: en.recovery.checks.other, action: 'checkAgain' });
    expect(doctorFix(check('rosetta', 'ok'))).toBeNull();
  });

  it('the string catalog names no CLI command', () => {
    expect(JSON.stringify(en)).not.toContain('`jmac ');
    expect(JSON.stringify(en)).not.toMatch(CLI_COMMAND);
    expect(JSON.stringify(en.recovery)).not.toContain('wineserver');
  });
});

describe('/diagnostics: actions instead of commands', () => {
  const failing: DoctorReport = {
    ...doctorReport({ rosetta: 'Rosetta 2 is missing' }, [check('leaks', 'warn', '2 Wine process(es)'), check('artifacts', 'fail', 'unreadable')]),
    leaks: [{ pid: 7, prefix: null, command: 'wineserver' }]
  };

  it('shows each failing check with its copy and button; Stop Leftover Programs and Rebuild Index ask first', async () => {
    let confirm = false;
    serve({
      doctor: () => failing,
      confirm_destructive: () => confirm,
      doctor_kill_leaks: () => ({ ...failing, killed: 2, leaks: [] }),
      doctor_reindex: () => ({ ...failing, reindexed: 5 })
    });
    render(Diagnostics);
    await tick(5);
    const fixes = screen.getAllByTestId('diag-fix');
    expect(fixes.map((f) => f.dataset.action)).toEqual(['installRosetta', 'stopLeftovers', 'rebuildIndex']);
    expect(fixes[0]?.textContent).toContain(en.recovery.checks.rosetta.fail);
    expect(document.body.textContent).not.toContain('wineserver -k');
    // Cancelled: nothing runs.
    await fireEvent.click(screen.getByTestId('diag-stop-leftovers'));
    await tick(5);
    expect(called('confirm_destructive')).toHaveLength(1);
    expect(called('doctor_kill_leaks')).toHaveLength(0);
    // Confirmed: the leak kill, then the check again.
    confirm = true;
    const before = called('doctor').length;
    await fireEvent.click(fixes[1]?.querySelector('button') as HTMLButtonElement);
    await tick(5);
    expect(called('doctor_kill_leaks')).toHaveLength(1);
    expect(called('doctor').length).toBe(before + 1);
    expect(screen.getByTestId('diag-fix-note').textContent).toBe(en.recovery.diagnostics.stopped.replace('{n}', '2'));
    await fireEvent.click(screen.getByTestId('diag-rebuild'));
    await tick(5);
    expect(called('doctor_reindex')).toHaveLength(1);
    expect(screen.getByTestId('diag-fix-note').textContent).toBe(en.recovery.diagnostics.rebuilt.replace('{n}', '5'));
  });

  it('a refused leak kill stays shown (no check over it), in its own plain words', async () => {
    // services/diag.rs: another run holds the Wine lock.
    const plain = 'Another jmac task is using Windows programs right now, so nothing was stopped. Try again when it has finished';
    let message = plain;
    serve({
      doctor: () => failing,
      confirm_destructive: () => true,
      doctor_kill_leaks: () => {
        throw { kind: 'busy', message, detail: 'another process holds the dev Wine lock', space: null };
      }
    });
    render(Diagnostics);
    await tick(5);
    await fireEvent.click(screen.getByTestId('diag-stop-leftovers'));
    await tick(5);
    // Not the generic busy copy with its Show Downloads link: nothing waits on Downloads.
    expect(screen.getByTestId('diag-fix-refused').textContent).toBe(`${plain}.`);
    expect(screen.queryByTestId('error-notice')).toBeNull();
    expect(screen.queryByTestId('error-open-downloads')).toBeNull();
    expect(called('doctor')).toHaveLength(1);
    // A busy refusal that is not plain words is still the notice.
    message = 'the dev Wine lock /Users/someone/dev/wine.lock is held';
    await fireEvent.click(screen.getByTestId('diag-stop-leftovers'));
    await tick(5);
    expect(screen.queryByTestId('diag-fix-refused')).toBeNull();
    expect(screen.getByTestId('error-notice').dataset.kind).toBe('busy');
    expect(called('doctor')).toHaveLength(1);
  });

  it('Install Rosetta asks macOS, shows the Terminal steps as the fallback and checks again when the app is active again', async () => {
    let report = failing;
    serve({ doctor: () => report, rosetta_install: () => null });
    render(Diagnostics);
    await tick(5);
    await fireEvent.click(screen.getAllByTestId('diag-fix')[0]?.querySelector('button') as HTMLButtonElement);
    await tick(5);
    expect(called('rosetta_install')).toHaveLength(1);
    expect(screen.getByTestId('diag-fix-note').textContent).toBe(en.recovery.rosetta.asked);
    expect(screen.getByTestId('rosetta-help')).toBeTruthy();
    const before = called('doctor').length;
    report = doctorReport();
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(called('doctor').length).toBe(before + 1);
    expect(screen.queryByTestId('rosetta-help')).toBeNull();
    // The watch ended with the pass.
    window.dispatchEvent(new Event('focus'));
    await tick(5);
    expect(called('doctor').length).toBe(before + 1);
  });
});

describe("smoke-real's update check (G32)", () => {
  it("passes on \"Couldn't check for updates\" while the release list is not visible, and only then", () => {
    const e = (kind: IpcError['kind'], message: string) => new CommandError({ kind, message, detail: null, space: null, notImplemented: false });
    expect(couldNotCheck(e('notFound', "Couldn't check for updates: no published release list was found"))).toBe(true);
    expect(couldNotCheck(e('network', "Couldn't check for updates: GitHub is rate-limiting update checks; try again later"))).toBe(true);
    expect(couldNotCheck(e('internal', "Couldn't check for updates"))).toBe(false);
    expect(couldNotCheck(e('notFound', 'No game local:1 in the library'))).toBe(false);
    expect(couldNotCheck(new Error("Couldn't check for updates"))).toBe(false);
  });
});

describe('/settings: Use jmac in Terminal (G11) and the update check (G32)', () => {
  const view = (over: Partial<CliLinkView> = {}): CliLinkView => ({
    ready: true,
    command: '"$HOME/Library/Application Support/jmac/bin/jmac"',
    userLink: '~/.local/bin/jmac',
    userLinkInstalled: false,
    userLinkTaken: false,
    onPath: false,
    pathLine: "fish_add_path ~/.local/bin",
    ...over
  });

  it('shows and copies the command, makes the link, and says when ~/.local/bin is not on the PATH', async () => {
    const writeText = vi.fn(async (_t: string) => undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    try {
      serve({ cli_link_status: () => view(), cli_link_install: () => view({ userLinkInstalled: true }) });
      render(Settings);
      await tick(5);
      expect(screen.getByTestId('terminal-command').textContent).toBe(view().command);
      await fireEvent.click(screen.getByTestId('terminal-copy'));
      await tick();
      expect(writeText).toHaveBeenCalledWith(view().command);
      await fireEvent.click(screen.getByTestId('terminal-install'));
      await tick(5);
      expect(called('cli_link_install')).toHaveLength(1);
      expect(screen.queryByTestId('terminal-install')).toBeNull();
      expect(screen.getByTestId('terminal-path').textContent).toContain('~/.local/bin');
      // The core's line for the login shell, to paste once.
      expect(screen.getByTestId('terminal-path-line').textContent).toBe('fish_add_path ~/.local/bin');
      await fireEvent.click(screen.getByTestId('terminal-copy-path'));
      await tick();
      expect(writeText).toHaveBeenLastCalledWith('fish_add_path ~/.local/bin');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('on the PATH: jmac is the command; another file there is left alone', async () => {
    serve({
      cli_link_status: () => view({ userLinkTaken: true }),
      cli_link_install: () => view({ userLinkInstalled: true, onPath: true, command: 'jmac' })
    });
    render(Settings);
    await tick(5);
    expect(screen.queryByTestId('terminal-install')).toBeNull();
    expect(screen.getByTestId('terminal-taken')).toBeTruthy();
  });

  it('no command yet: "open it again", or "drag it into Applications" for a translocated copy, which makes none', async () => {
    serve({ cli_link_status: () => view({ ready: false }) });
    render(Settings);
    await tick(5);
    expect(screen.getByTestId('terminal-not-ready').textContent).toBe(en.recovery.terminal.notReady);
    cleanup();
    move.location = { bundle: null, translocated: true, prompt: { kind: 'dragInFinder', original: null } };
    try {
      serve({ cli_link_status: () => view({ ready: false }) });
      render(Settings);
      await tick(5);
      expect(screen.getByTestId('terminal-not-ready').textContent).toBe(en.recovery.terminal.translocated);
    } finally {
      move.location = null;
    }
  });

  it("a copy with its own data folder makes no ~/.local/bin link, and says so in the core's words", async () => {
    const refused: IpcError = {
      kind: 'unsupported',
      message: "This copy of jmac uses its own data folder, so it doesn't add the jmac command to Terminal. Copy the command above instead",
      detail: 'a Dev data root leaves ~/.local/bin/jmac to the installed app',
      space: null,
      notImplemented: false
    };
    serve({
      cli_link_status: () => view(),
      cli_link_install: () => {
        throw refused;
      }
    });
    render(Settings);
    await tick(5);
    await fireEvent.click(screen.getByTestId('terminal-install'));
    await tick(5);
    expect(screen.getByTestId('error-step').textContent).toBe(`${refused.message}.`);
    expect(document.body.textContent).not.toContain('Dev data root');
  });

  it('a 404 from the release list is "Couldn\'t check for updates", never "up to date"', async () => {
    const notFound: IpcError = {
      kind: 'notFound',
      message: "Couldn't check for updates: no published release list was found",
      detail: 'HTTP 404',
      space: null,
      notImplemented: false
    };
    let answer: () => unknown = () => null;
    serve({ cli_link_status: () => view(), update_check: () => answer() });
    render(Settings);
    await tick(5);
    await fireEvent.click(screen.getByTestId('update-check'));
    await tick(5);
    expect(screen.getByTestId('update-none')).toBeTruthy();
    answer = () => {
      throw notFound;
    };
    await fireEvent.click(screen.getByTestId('update-check'));
    await tick(5);
    expect(screen.queryByTestId('update-none')).toBeNull();
    const failed = screen.getByTestId('update-failed');
    expect(failed.textContent).toContain(en.recovery.update.failed);
    expect(failed.textContent).toContain(en.recovery.update.notFound);
    expect(document.body.textContent).not.toContain(en.update.upToDate);
  });

  it('a download page that does not open is its own error, never "Couldn\'t check for updates"', async () => {
    const release = { version: '0.2.0', channel: 'stable' as const, url: 'https://x.invalid', notes: 'Fixes.', published: '2026-11-20' };
    const refused: IpcError = {
      kind: 'notFound',
      message: 'There is no download page to open; check for updates again',
      detail: null,
      space: null,
      notImplemented: false
    };
    serve({
      cli_link_status: () => view(),
      update_check: () => release,
      open_release_page: () => {
        throw refused;
      }
    });
    render(Settings);
    await tick(5);
    await fireEvent.click(screen.getByTestId('update-check'));
    await tick(5);
    await fireEvent.click(screen.getByTestId('update-open'));
    await tick(5);
    expect(called('open_release_page')).toHaveLength(1);
    expect(updates.error).toBeNull();
    expect(updates.openError?.kind).toBe('notFound');
    expect(screen.queryByTestId('update-failed')).toBeNull();
    expect(document.body.textContent).not.toContain(en.recovery.update.failed);
    const notice = screen.getByTestId('error-notice');
    expect(notice.getAttribute('data-kind')).toBe('notFound');
    expect(screen.getByTestId('error-step').textContent).toBe(`${refused.message}.`);
    // The release is still offered.
    expect(screen.getByTestId('update-notice')).toBeTruthy();
    // Check Now again: the page's error belonged to the last answer, and goes.
    await fireEvent.click(screen.getByTestId('update-check'));
    await tick(5);
    expect(updates.openError).toBeNull();
    expect(screen.queryByTestId('error-notice')).toBeNull();
    expect(screen.getByTestId('update-notice')).toBeTruthy();
  });
});

describe('ErrorNotice: a button or plain steps per kind', () => {
  const err = (kind: IpcError['kind'], message = 'x'): IpcError => ({ kind, message, detail: '`jmac steam signin`', space: null, notImplemented: false });
  const CORE_KINDS: Array<IpcError['kind']> = ['needsUserAction', 'conflict', 'notFound', 'invalidInput', 'unsupported', 'timeout'];

  it('busy links to Downloads; needsUserAction shows what to do in the core\'s words, never the CLI detail', () => {
    render(ErrorNotice, { error: err('busy'), route: '/library' });
    expect(screen.getByTestId('error-open-downloads').getAttribute('href')).toBe('/downloads');
    cleanup();
    render(ErrorNotice, { error: err('needsUserAction', 'Sign in to Steam first, on the Steam page'), route: '/library' });
    expect(screen.getByTestId('error-step').textContent).toBe('Sign in to Steam first, on the Steam page.');
    expect(document.body.textContent).not.toContain('jmac steam signin');
  });

  it("a failed onboarding graphics check (conflict) shows the core's next step, not the Downloads page", () => {
    // services/artifacts/onboard.rs: the onboard job's error when a required canary failed (the
    // runtime's id is in `detail`).
    const failed = err(
      'conflict',
      'the game engine is not ready: a required graphics check failed. Check graphics again, or create a diagnostics bundle on the Diagnostics page and report it'
    );
    render(ErrorNotice, { error: failed, route: '/welcome' });
    const notice = screen.getByTestId('error-notice');
    expect(notice.textContent).toContain(en.error.conflict.title);
    expect(screen.getByTestId('error-step').textContent).toBe(
      'The game engine is not ready: a required graphics check failed. Check graphics again, or create a diagnostics bundle on the Diagnostics page and report it.'
    );
    expect(notice.textContent).not.toContain('Downloads');
    expect(notice.textContent).not.toContain('jmac steam signin');
    expect(JSON.stringify(en.error.conflict)).not.toContain('Downloads');
  });

  it("notFound, invalidInput, unsupported and timeout show the core's words too; a message with a command or flag falls back to the kind's copy", () => {
    for (const kind of ['notFound', 'invalidInput', 'unsupported', 'timeout'] as const) {
      render(ErrorNotice, { error: err(kind, 'DepotDownloader is not installed; install it on the Engines page'), route: '/library' });
      expect(screen.getByTestId('error-step').textContent, kind).toBe('DepotDownloader is not installed; install it on the Engines page.');
      cleanup();
    }
    // One class each: a command in backticks, a CLI command without them, a flag, a developer
    // tool, an environment variable, and a blank message.
    for (const message of [
      'run `steam client provision` first',
      'run jmac steam client provision first',
      'Name a game or --exe',
      'rebuild it with cargo xtask testapps',
      'the files under $DEV are in use',
      '  '
    ]) {
      expect(withheld(message), message).toBe(message.trim() === '' ? 'empty' : 'command');
      render(ErrorNotice, { error: err('conflict', message), route: '/library' });
      expect(screen.queryByTestId('error-step'), message).toBeNull();
      expect(screen.getByTestId('error-notice').textContent).toContain(en.error.conflict.body);
      cleanup();
    }
    // Not for the kinds whose copy carries the step, nor for a stub.
    render(ErrorNotice, { error: err('network', 'curl: (6) Could not resolve host'), route: '/library' });
    expect(screen.queryByTestId('error-step')).toBeNull();
    cleanup();
    render(ErrorNotice, { error: { ...err('unsupported', 'Not implemented yet: export'), notImplemented: true }, route: '/library' });
    expect(screen.queryByTestId('error-step')).toBeNull();
  });

  it('Copy Diagnostics redacts with the bundle\'s rules before the clipboard (M4.5 polish item 2)', async () => {
    const writeText = vi.fn(async (_t: string) => undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    // The core's `diag_redact` knows this Mac's home folder; the test's stands in for it.
    serve({ diag_redact: (a) => String(a.text).replaceAll('/Users/alice', '~') });
    const error = {
      ...err('notFound', 'No such file: /Users/alice/Downloads/Evaluation_environment.dmg'),
      detail: 'looked in /Users/alice/Library/Application Support/jmac and C:\\users\\alice\\Documents'
    };
    render(ErrorNotice, { error, route: '/engines' });
    await fireEvent.click(screen.getByTestId('error-copy-diagnostics'));
    await tick(5);
    expect(called('diag_redact')).toHaveLength(1);
    let copied = writeText.mock.calls.at(-1)?.[0] ?? '';
    expect(copied).toContain('message: No such file: ~/Downloads/Evaluation_environment.dmg');
    expect(copied).toContain('detail: looked in ~/Library/Application Support/jmac');
    expect(copied).not.toContain('/Users/alice');
    expect(copied).not.toContain('users\\alice');
    cleanup();
    // With no core to ask, the backstop still keeps the account name out.
    serve({
      diag_redact: () => {
        throw { kind: 'internal', message: 'gone', detail: null, space: null };
      }
    });
    render(ErrorNotice, { error, route: '/engines' });
    await fireEvent.click(screen.getByTestId('error-copy-diagnostics'));
    await tick(5);
    copied = writeText.mock.calls.at(-1)?.[0] ?? '';
    expect(copied).toContain('No such file: /Users/<user>/Downloads/Evaluation_environment.dmg');
    expect(copied).not.toContain('alice');
    expect(scrubPaths('/Users/Shared/x and drive_c/users/Public/y')).toBe('/Users/Shared/x and drive_c/users/Public/y');
    vi.unstubAllGlobals();
  });

  it("a message with Wine vocabulary, an internal id or a path falls back to the kind's copy (ARCHITECTURE §16.1)", async () => {
    const writeText = vi.fn(async (_t: string) => undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    // Messages the core sends for these kinds (services/prefix.rs, wtm-prefix, the gate, …).
    const cases: Array<[IpcError['kind'], string, ReturnType<typeof withheld>]> = [
      // Wine vocabulary: the words strings.test.ts bans, and Wine's own programs.
      ['notFound', 'there is no prefix for this game yet', 'wine'],
      ['conflict', '2 prefixes hold the same role', 'wine'],
      ['busy', 'a wineserver serves it; stop it first', 'wine'],
      ['invalidInput', 'Remove the DLL override first', 'wine'],
      ['unsupported', 'This build of Wine cannot run it', 'wine'],
      ['conflict', 'winetricks could not install it', 'wine'],
      // Internal ids: a prefix id, a template id, a cx- build, <word>-<8 hex>, a bare sha, a ULID.
      ['conflict', 'Steam-local-ab12cd34 is still in use, try again later', 'id'],
      ['conflict', 'tmpl-67e29fb3-r1 is still being built', 'id'],
      ['conflict', 'It is bound to cx-24.0.5, which the catalog has re-pinned', 'id'],
      ['notFound', 'No game g-portal-67e29fb3 here', 'id'],
      ['timeout', 'build 67e29fb3c0 did not finish in time', 'id'],
      ['notFound', 'Session 01JD8W4X3Q9ZK2M5N7P8R0S1T2 is gone', 'id'],
      // A library folder id (lf-<n>, wtm-store libraries.rs): the app labels folders only by
      // their location. The store's own refusal still names it.
      ['conflict', 'The library folder lf-2 still has 3 installed games. Uninstall them first.', 'id'],
      ['notFound', 'no library folder "lf-9"; Settings lists the library folders', 'id'],
      // Paths: absolute, from the home folder, and an artifact id with a slash.
      ['notFound', 'Nothing at /Users/someone/Games/x.exe', 'path'],
      ['invalidInput', 'Choose a folder other than ~/Library', 'path'],
      ['unsupported', 'runtime/sikarugir-11.0_1 is not installed', 'path']
    ];
    for (const [kind, message, why] of cases) {
      expect(withheld(message), message).toBe(why);
      expect(plainWords(message), message).toBe(false);
      if (!CORE_KINDS.includes(kind)) continue;
      const error = err(kind, message);
      render(ErrorNotice, { error, route: '/library' });
      expect(screen.queryByTestId('error-step'), message).toBeNull();
      const notice = screen.getByTestId('error-notice');
      expect(notice.textContent, message).toContain((en.error as Record<string, { body: string }>)[kind]?.body ?? '(no copy)');
      expect(notice.textContent, message).not.toContain(message.trim());
      // The raw message stays in the error, and Copy Diagnostics, which the notice then offers,
      // carries it (and the detail) into a report.
      expect(error.message).toBe(message);
      const copyButton = screen.getByTestId('error-copy-diagnostics');
      expect(copyButton.textContent).toBe(en.errorScreen.copyDiagnostics);
      await fireEvent.click(copyButton);
      await tick();
      // Redacted on the way (no core answers here, so the path backstop): no home path.
      const copied = writeText.mock.calls.at(-1)?.[0] ?? '';
      expect(copied, message).toContain(`message: ${scrubPaths(message)}`);
      expect(copied, message).not.toContain('/Users/someone');
      expect(copyButton.textContent).toBe(en.errorScreen.copied);
      cleanup();
    }
    vi.unstubAllGlobals();
    // Shown in the core's words, the notice needs no Copy Diagnostics of its own.
    render(ErrorNotice, { error: err('notFound', 'DepotDownloader is not installed; install it on the Engines page'), route: '/library' });
    expect(screen.queryByTestId('error-copy-diagnostics')).toBeNull();
    cleanup();
    // Plain words still show, with game ids and ordinary slashes.
    for (const message of [
      'DepotDownloader is not installed; install it on the Engines page',
      "jmac does not know steam:1245620's platforms yet: refresh the Steam library",
      'Choose a game and/or a program',
      'A 2/3 majority',
      'Uninstall the self-2 build first'
    ]) {
      expect(withheld(message), message).toBeNull();
    }
  });

  it('withheld() answers every case of the fixture the Rust mirror (notifications) also checks', () => {
    // app/src-tauri/src/errorwords.rs: a failed job's native notification follows the same rule.
    for (const [message, why] of withheldCases.cases as Array<[string, ReturnType<typeof withheld>]>) {
      expect(withheld(message), message).toBe(why);
    }
  });

  it("a refused library folder action shows the core's step, which names no folder id", () => {
    // services/storage.rs (library_folder_remove), services/steam.rs (install_folder) and
    // services/steam/manage.rs (uninstall_copy): the folder's id is in `detail`.
    for (const [kind, message] of [
      ['conflict', 'This library folder still has 3 installed games. Uninstall them first.'],
      ['conflict', 'Portal 2 is running and uses this library folder. Quit it first.'],
      ['conflict', 'steam:1245620 is already in another library folder; uninstall it first to install it into the folder you picked'],
      ['notFound', 'there is no such library folder; Settings lists the library folders'],
      ['conflict', 'this copy of steam:1245620 is the one that plays: uninstall the game instead'],
      ['notFound', 'steam:1245620 has no copy in this library folder'],
      // A folder whose disk is not connected (services/steam.rs check_connected,
      // services/steam/manage.rs refuse_disconnected and uninstall_copy; M4.5 polish item 3).
      ['conflict', "This library folder's disk isn't connected. Connect it and try again."],
      ['conflict', "This library folder's disk isn't connected. Connect it to verify its files."],
      ['conflict', "This library folder's disk isn't connected. Connect it to delete the copy there."]
    ] as const) {
      expect(withheld(message), message).toBeNull();
      render(ErrorNotice, { error: { ...err(kind, message), detail: 'library folder lf-2' }, route: '/settings' });
      expect(screen.getByTestId('error-step').textContent, message).toBe(sentence(message));
      expect(document.body.textContent, message).not.toContain('lf-2');
      cleanup();
    }
  });

  it('sentence() keeps the product name, macOS, a file name and an id token at the start as they are', () => {
    expect(sentence("jmac does not know steam:1245620's platforms yet: refresh the Steam library")).toBe(
      "jmac does not know steam:1245620's platforms yet: refresh the Steam library."
    );
    expect(sentence('steam:1245620 is set to play its Mac version, in Steam for Mac')).toBe(
      'steam:1245620 is set to play its Mac version, in Steam for Mac.'
    );
    expect(sentence('the game engine is not ready')).toBe('The game engine is not ready.');
    // Apple's spelling, and a file name with its extension, keep their case too.
    expect(sentence('macOS 26.1 has a known problem with this engine')).toBe('macOS 26.1 has a known problem with this engine.');
    expect(sentence('steam.exe did not start')).toBe('steam.exe did not start.');
    expect(sentence('d3d11.dll is missing')).toBe('d3d11.dll is missing.');
    // A plain word still gets its capital, "e.g." is no file name.
    expect(sentence('e.g. try again')).toBe('E.g. try again.');
    expect(sentence('steam needs you')).toBe('Steam needs you.');
    expect(sentence('Sign in to Steam first!')).toBe('Sign in to Steam first!');
    render(ErrorNotice, { error: err('notFound', "jmac does not know steam:1245620's platforms yet: refresh the Steam library"), route: '/library' });
    expect(screen.getByTestId('error-step').textContent).toBe("jmac does not know steam:1245620's platforms yet: refresh the Steam library.");
  });

  it('no kind\'s copy names a CLI command', () => {
    for (const [kind, copy] of Object.entries(en.error)) {
      expect(JSON.stringify(copy), kind).not.toContain('`');
    }
  });
});
