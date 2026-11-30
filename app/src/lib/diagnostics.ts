// "Copy diagnostics" (ARCHITECTURE §16.4: the root error boundary offers "Reload" and "Copy
// diagnostics"). Plain text the user pastes into a report: versions, the route, the error. No
// environment values or tokens reach the UI, but an error's message and detail often name paths
// under the home folder, so the text goes through the diagnostics bundle's redaction
// (`diag_redact`: the home folder as `~`, account and host names, Steam ids, tokens) before the
// clipboard (contract-changes "M4.5: polish" item 2); `scrubPaths` is the backstop when the core
// cannot answer.
import { commands, type AppInfo, type IpcError } from '#lib/bindings.ts';

export type DiagnosticsInput = {
  info: AppInfo | null;
  route: string;
  error?: unknown;
  ipcError?: IpcError | null;
};

function describe(error: unknown): string[] {
  if (error instanceof Error) return [`error: ${error.name}: ${error.message}`, `stack:\n${error.stack ?? '<none>'}`];
  if (error === undefined) return [];
  try {
    return [`error: ${JSON.stringify(error)}`];
  } catch {
    return [`error: ${String(error)}`];
  }
}

export function diagnosticsText(d: DiagnosticsInput): string {
  const lines = ['jmac diagnostics'];
  if (d.info) {
    lines.push(
      `version: ${d.info.version}`,
      `contract: ${d.info.contractVersion}`,
      `build: ${d.info.build}`,
      `data: ${d.info.dataKind}`,
      `fake core: ${d.info.fakeCore}`
    );
  } else {
    lines.push('version: unknown (the core did not answer)');
  }
  lines.push(`route: ${d.route}`, `webview: ${typeof navigator === 'undefined' ? 'n/a' : navigator.userAgent}`);
  if (d.ipcError) {
    lines.push(`kind: ${d.ipcError.kind}`, `message: ${d.ipcError.message}`);
    if (d.ipcError.detail) lines.push(`detail: ${d.ipcError.detail}`);
  }
  lines.push(...describe(d.error));
  return lines.join('\n');
}

/**
 * The backstop for a text the core could not redact: a home folder's path (`/Users/<name>/…`,
 * and Wine's `drive_c/users/<name>`, `C:\\users\\<name>`) loses its account name. `Shared` and
 * `Public` are no one's.
 */
export function scrubPaths(text: string): string {
  return text
    .replace(/\/Users\/(?!Shared\b)[^/\s"'`]+/g, '/Users/<user>')
    .replace(/(drive_c\/users\/|[Cc]:\\{1,2}users\\{1,2})(?!Public\b)[^\\/\s"'`]+/g, '$1<user>');
}

/** `text` as a diagnostics bundle would carry it (`diag_redact`), else with `scrubPaths` only. */
export async function redactedText(text: string): Promise<string> {
  try {
    const r = await commands.diagRedact(text);
    if (r.status === 'ok' && typeof r.data === 'string') return scrubPaths(r.data);
  } catch {
    // No core to ask (the root error screen): the backstop below.
  }
  return scrubPaths(text);
}

/**
 * Copy Diagnostics: `diagnosticsText(d)`, redacted, to the pasteboard. Call it straight from the
 * click handler, with no `await` before it: the clipboard call happens before the redaction's
 * round trip (see `copyLater`).
 */
export function copyDiagnostics(d: DiagnosticsInput): Promise<boolean> {
  return copyLater(redactedText(diagnosticsText(d)));
}

/**
 * Copies text that is still on its way. WebKit lets a page write the pasteboard only during the
 * user's click, and that permission can lapse while the core redacts the text; a `ClipboardItem`
 * whose value is a promise is WebKit's way to claim the pasteboard during the click and fill it
 * later. Without `ClipboardItem` (or if the write is refused), the text is awaited and copied
 * with `copyText`.
 */
export async function copyLater(text: Promise<string>): Promise<boolean> {
  try {
    if (typeof ClipboardItem !== 'undefined' && navigator.clipboard?.write) {
      const blob = text.then((t) => new Blob([t], { type: 'text/plain' }));
      await navigator.clipboard.write([new ClipboardItem({ 'text/plain': blob })]);
      return true;
    }
  } catch {
    // fall through to copyText
  }
  return copyText(await text);
}

/** Copies text to the pasteboard (async Clipboard API, with the selection fallback). */
export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // fall through to the selection fallback
  }
  const area = document.createElement('textarea');
  area.value = text;
  area.setAttribute('readonly', '');
  area.className = 'offscreen';
  document.body.appendChild(area);
  area.select();
  let ok = false;
  try {
    ok = document.execCommand('copy');
  } catch {
    ok = false;
  }
  area.remove();
  return ok;
}
