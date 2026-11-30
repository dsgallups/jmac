// Which errors ErrorNotice shows in the core's own words (WP-4.5.2, G12). For these kinds the
// catalog copy can only be generic ("It may have been removed"), while the core's message says
// what happened and what to do ("… is not installed; install it on the Engines page"). The core
// keeps CLI hints in `detail`, but a message is shown only when it is plain words: no command or
// flag, no Wine vocabulary (ARCHITECTURE §16.1: "prefix", "wineserver" and "DLL override" only
// under Advanced) and no internal id or path. Anything else falls back to the kind's copy, and the
// notice then offers Copy Diagnostics, whose text has the raw message and its detail. A failed
// job's native notification follows the same rule (`app/src-tauri/src/errorwords.rs`, checked
// against the same cases, `__fixtures__/withheld.json`).
import type { ErrorKind } from '#lib/bindings.ts';

/** The kinds whose notice shows the core's message. */
export const CORE_WORDS: ReadonlySet<ErrorKind> = new Set<ErrorKind>([
  'needsUserAction',
  'conflict',
  'notFound',
  'invalidInput',
  'unsupported',
  'timeout'
]);

/**
 * A command in backticks, a flag (`--manifest-only`, `-x`), a `jmac <command>` line (the CLI's
 * top-level commands, `crates/wintomac-cli/tests/snapshots/tree__clap_tree.snap`; also under its
 * name from before the rename, `wintomac`), an environment variable (`$DEV`, `$HOME`) or a
 * developer tool.
 */
const DEVELOPER =
  /`|(^|\s)--?[a-z]|\b(jmac|wintomac) (artifacts|bench|canary|controllers|d3dmetal|diag|doctor|export|export-prepare|game|library-folder|onboard|plan|prefix|recipe|replay|run|sessions|steam|storage|template|uninstall|update)\b|\$[A-Z][A-Z_]+\b|\bcargo\b|\bxtask\b/i;

/**
 * Wine vocabulary: at least the words `strings.test.ts` bans from the copy ("prefix",
 * "wineserver", "DLL override", "wine"), and Wine's own programs (`winecfg`, `winetricks`, …).
 */
const WINE = /\bprefix(es)?\b|\bwine\w*|\bdll overrides?\b/i;

/**
 * An internal id: a template id (`tmpl-<sha8>-r1`), a `cx-…` build, any `<word>-<8 hex>` (the
 * prefix ids `steam-local-<sha8>`, `g-<slug>-<sha8>`, `s-<name>-<sha8>`), a library folder id
 * (`lf-2`, `wtm-store` libraries.rs; the app labels folders only by their location), or a bare
 * run of 8 or more hex digits with a letter and a digit (a sha). A game id (`steam:123`) is not
 * one. The core keeps these ids in `detail`; this is the backstop for a message that still names
 * one.
 */
const INTERNAL_ID =
  /\btmpl-|\bcx-[\w.]|\blf-\d+\b|\b[\w.]+-[0-9a-f]{8}\b|\b(?=[0-9a-f]*[a-f])(?=[0-9a-f]*\d)[0-9a-f]{8,}\b/i;
/** A session id (a ULID): 26 Crockford base-32 characters, upper case. */
const ULID = /\b[0-9A-HJKMNP-TV-Z]{26}\b/;

/**
 * A path: absolute or from the home folder (`/Users/…`, `~/Library`, `./x`), or a relative one
 * whose part after a slash has a digit, dot, hyphen or underscore (`runtime/sikarugir-11.0_1`,
 * `MacOS/jmac-rosetta`). Plain "and/or" is no path.
 */
const PATH = /(^|[\s("'=])(~|\.{1,2})?\/[\w.~-]|\b[a-z][\w-]*\/[\w.-]*[\d._-]/i;

/** What keeps `message` from being shown in the core's words, or `null` when it is plain words. */
export function withheld(message: string): 'empty' | 'command' | 'wine' | 'id' | 'path' | null {
  if (message.trim() === '') return 'empty';
  if (DEVELOPER.test(message)) return 'command';
  if (WINE.test(message)) return 'wine';
  if (INTERNAL_ID.test(message) || ULID.test(message)) return 'id';
  if (PATH.test(message)) return 'path';
  return null;
}

/** Whether `message` is words the UI may show: not empty; no command, Wine word, id or path. */
export function plainWords(message: string): boolean {
  return withheld(message) === null;
}

/**
 * Starts that keep their case: the product's name, which is written in lower case ("jmac does
 * not know …"; and "wintomac", its name before WP-4.5.10), Apple's "macOS" ("macOS 26.1 is …"),
 * a file name with its extension ("steam.exe did not start", "d3d11.dll is missing") and an id
 * token (`steam:123 is set to play …`).
 */
const KEEP_CASE = /^(jmac\b|wintomac\b|macOS\b|[\w-]+\.[a-z0-9]{2,4}\b|[a-z][\w-]*:\d)/;

/** `message` as a sentence: a capital first letter (unless its start keeps its case) and a closing full stop. */
export function sentence(message: string): string {
  const t = message.trim();
  const s = KEEP_CASE.test(t) ? t : t.charAt(0).toUpperCase() + t.slice(1);
  return /[.!?…]$/.test(s) ? s : `${s}.`;
}
