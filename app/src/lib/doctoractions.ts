// What /diagnostics offers for each doctor check that is not ok (WP-4.5.2, G12): plain copy
// (strings/en.json "recovery.checks") and one action, never a CLI command. The core's check
// `message` stays beside it as the detail; it names no CLI command either (the CLI prints its own
// hint after it).
//
// The ids are `wtm_diag::doctor::CHECK_IDS` plus the core's `data_root_depth`
// (docs/design/interfaces/cli.md "doctor"); `crates/wintomac-core/tests/doctor_copy.rs` checks
// that this file lists every one of them.
import type { CheckStatus, DoctorCheck } from '#lib/bindings.ts';
import { strings } from '#lib/strings/index.ts';

/** What a check's button does. `none`: plain steps only. */
export type DoctorAction =
  | 'checkAgain'
  | 'installRosetta'
  | 'openStorage'
  | 'openEngines'
  | 'openSteam'
  | 'stopLeftovers'
  | 'rebuildIndex'
  | 'graphicsCheck'
  | 'none';

/** The actions that only open another page. */
export const PAGE_OF: Partial<Record<DoctorAction, string>> = {
  openStorage: '/storage',
  openEngines: '/engines',
  openSteam: '/steam'
};

/** Per check id: the copy key in `recovery.checks`, and the action of a warning and of a failure
 *  (`null`: the check never has that status). */
type Entry = { copy: string; warn: DoctorAction | null; fail: DoctorAction | null };

export const DOCTOR_ACTIONS = {
  lanes: { copy: 'lanes', warn: 'openEngines', fail: 'openEngines' },
  moltenvk_icd: { copy: 'moltenvk_icd', warn: 'openEngines', fail: 'openEngines' },
  macos: { copy: 'macos', warn: 'graphicsCheck', fail: 'none' },
  rosetta: { copy: 'rosetta', warn: 'checkAgain', fail: 'installRosetta' },
  apfs: { copy: 'apfs', warn: 'checkAgain', fail: 'none' },
  space: { copy: 'space', warn: 'openStorage', fail: 'openStorage' },
  screen_lock: { copy: 'screen_lock', warn: 'checkAgain', fail: null },
  displays: { copy: 'displays', warn: 'checkAgain', fail: null },
  artifacts: { copy: 'artifacts', warn: 'openEngines', fail: 'rebuildIndex' },
  locks: { copy: 'locks', warn: 'none', fail: null },
  // The copy key avoids the Wine word on primary surfaces (strings.test.ts).
  prefixes: { copy: 'gameFolders', warn: 'rebuildIndex', fail: null },
  leaks: { copy: 'leaks', warn: 'stopLeftovers', fail: 'checkAgain' },
  staging: { copy: 'staging', warn: 'none', fail: null },
  windowserver: { copy: 'windowserver', warn: 'none', fail: null },
  steam: { copy: 'steam', warn: 'openSteam', fail: null },
  sessions: { copy: 'sessions', warn: null, fail: null },
  data_root_depth: { copy: 'data_root_depth', warn: 'none', fail: 'none' }
} satisfies Record<string, Entry>;

export type DoctorCheckId = keyof typeof DOCTOR_ACTIONS;
export const DOCTOR_CHECK_IDS = Object.keys(DOCTOR_ACTIONS) as DoctorCheckId[];

/** What the page shows under a check that is not ok. */
export type DoctorFix = { copy: string; action: DoctorAction };

const COPY = strings.recovery.checks as unknown as Record<string, Partial<Record<CheckStatus, string>> | string>;

/** The plain copy of `id` for `status`, if the catalog has it. */
export function fixCopy(id: string, status: CheckStatus): string | null {
  const e = (DOCTOR_ACTIONS as Record<string, Entry>)[id];
  const c = e ? COPY[e.copy] : undefined;
  return typeof c === 'object' ? (c[status] ?? null) : null;
}

/** The copy and action for a check that warns or fails; `null` for one that is ok. A check id the
 *  app does not know yet gets "Check Again" and the catch-all copy. */
export function doctorFix(c: Pick<DoctorCheck, 'id' | 'status'>): DoctorFix | null {
  if (c.status === 'ok') return null;
  const e = (DOCTOR_ACTIONS as Record<string, Entry>)[c.id];
  return {
    copy: fixCopy(c.id, c.status) ?? strings.recovery.checks.other,
    action: e?.[c.status] ?? 'checkAgain'
  };
}
