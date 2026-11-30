// The string catalog (ARCHITECTURE §16.3 "Error copy"): every ErrorKind and every NoticeCode has
// user copy and a next action. The typed records below make svelte-check fail when the core adds a
// kind or code without copy; the Rust test `strings_cover_every_error_kind_and_notice_code` and
// `strings.test.ts` check the same at runtime, extra keys included.
import en from './en.json';
import type { ErrorKind, IpcError, NoticeCode } from '#lib/bindings.ts';
import type { FailureKind } from '#lib/welcome.ts';

/** User copy for one error kind or notice code. */
export type Copy = { title: string; body: string; action: string };

/** What the action button of an error or notice does. */
export type NextAction =
  | 'retry'
  | 'refresh'
  | 'continue'
  | 'openDownloads'
  | 'openStorage'
  | 'copyDiagnostics'
  | 'repair'
  | 'showDetails'
  | 'download'
  | 'dismiss';

export const strings = en;

export const errorCopy: Record<ErrorKind, Copy> = en.error;
export const noticeCopy: Record<NoticeCode, Copy> = en.notice;
/** The onboarding failure paths of `/welcome` (ARCHITECTURE §16.2), each with one action. */
export const failureCopy: Record<FailureKind, Copy> = en.welcome.failure;

/** Fills `{name}` placeholders; an unknown placeholder is left as is. */
export function fmt(template: string, vars: Record<string, string | number>): string {
  return template.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m));
}

/** The next action per error kind (the button label is `errorCopy[kind].action`). */
export const errorNext: Record<ErrorKind, NextAction> = {
  notFound: 'refresh',
  invalidInput: 'retry',
  conflict: 'retry',
  busy: 'openDownloads',
  needsUserAction: 'continue',
  network: 'retry',
  noSpace: 'openStorage',
  integrity: 'repair',
  unsupported: 'dismiss',
  timeout: 'retry',
  internal: 'copyDiagnostics'
};

/** The next action per notice code. */
export const noticeNext: Record<NoticeCode, NextAction> = {
  coreReadOnly: 'openStorage',
  crashedLastRun: 'copyDiagnostics',
  leakedProcess: 'dismiss',
  windowServerFlood: 'showDetails',
  activationRefused: 'dismiss',
  shaderWarmup: 'dismiss',
  driveNotConnected: 'dismiss',
  cloudNotSynced: 'dismiss',
  applaunchNoGameMode: 'dismiss',
  updateAvailable: 'download',
  needsAttention: 'showDetails',
  steamClientRestart: 'dismiss',
  installingRuntime: 'openDownloads',
  steamRestartForDisplays: 'dismiss'
};

/** Every error kind at runtime (keys of the exhaustive record above). */
export const ERROR_KINDS = Object.keys(errorNext) as ErrorKind[];
/** Every notice code at runtime. */
export const NOTICE_CODES = Object.keys(noticeNext) as NoticeCode[];

/** The copy for an IPC error: a stubbed command gets "Coming soon" whatever its kind. */
export function copyForError(e: IpcError): Copy {
  return e.notImplemented ? en.notImplemented : errorCopy[e.kind];
}

/** The next action for an IPC error. */
export function nextForError(e: IpcError): NextAction {
  return e.notImplemented ? 'dismiss' : errorNext[e.kind];
}
