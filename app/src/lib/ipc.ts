// Calling the generated commands (CLAUDE.md "Frontend": only `commands.*` from bindings.ts, never a
// raw invoke). A command resolves to `{ status, data | error }`; `call` turns that into a value or a
// thrown `CommandError` carrying a well-formed `IpcError`, whatever the rejection was.
import type { ErrorKind, IpcError } from '#lib/bindings.ts';

export type CommandResult<T> = { status: 'ok'; data: T } | { status: 'error'; error: IpcError };

/** A command failed; `error` is always a complete `IpcError`. */
export class CommandError extends Error {
  readonly error: IpcError;
  constructor(error: IpcError) {
    super(`${error.kind}: ${error.message}`);
    this.name = 'CommandError';
    this.error = error;
  }
}

const KINDS: ReadonlySet<string> = new Set<ErrorKind>([
  'notFound',
  'invalidInput',
  'conflict',
  'busy',
  'needsUserAction',
  'network',
  'noSpace',
  'integrity',
  'unsupported',
  'timeout',
  'internal'
]);

function ipcError(kind: ErrorKind, message: string, detail: string | null): IpcError {
  return { kind, message, detail, space: null, notImplemented: false };
}

/**
 * Any rejection as an `IpcError`. A command's own error is already one. Tauri's framework errors
 * (bad arguments, an unknown or forbidden command) arrive as plain strings: bad arguments become
 * `invalidInput`, the rest `internal`. A thrown JS `Error` becomes `internal` with its stack as detail.
 */
export function normalizeError(e: unknown): IpcError {
  if (e instanceof CommandError) return e.error;
  if (e && typeof e === 'object' && 'kind' in e && 'message' in e) {
    const o = e as Partial<IpcError> & { kind: unknown; message: unknown };
    const kind = typeof o.kind === 'string' && KINDS.has(o.kind) ? (o.kind as ErrorKind) : 'internal';
    return {
      kind,
      message: String(o.message),
      detail: typeof o.detail === 'string' ? o.detail : null,
      space: o.space ?? null,
      notImplemented: o.notImplemented === true
    };
  }
  if (typeof e === 'string') {
    const badArgs = /invalid args|missing required key|invalid type|unknown variant|invalid value/i.test(e);
    return ipcError(badArgs ? 'invalidInput' : 'internal', e, e);
  }
  if (e instanceof Error) return ipcError('internal', e.message, e.stack ?? null);
  return ipcError('internal', 'Unknown error', String(e));
}

/** Awaits a generated command and returns its data, or throws a `CommandError`. */
export async function call<T>(p: Promise<CommandResult<T>>): Promise<T> {
  let r: CommandResult<T>;
  try {
    r = await p;
  } catch (e) {
    throw new CommandError(normalizeError(e));
  }
  if (r.status === 'ok') return r.data;
  throw new CommandError(normalizeError(r.error));
}
