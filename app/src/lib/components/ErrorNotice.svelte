<!-- An IpcError as user copy plus its next action (strings/en.json "error"). A `noSpace` error
     carries the core's numbers (what the job needs, what is free) and links to /storage.
     WP-4.5.2 (G12): every kind names a button or plain steps. `busy` links to /downloads. For the
     kinds whose copy can only be generic (`needsUserAction`, `conflict`, `notFound`,
     `invalidInput`, `unsupported`, `timeout`), the notice shows the core's message, which says
     what happened and what to do in plain words (its CLI hint stays in `detail`, which only the
     CLI and Copy Diagnostics show); a message that still names a command or a flag, uses Wine
     vocabulary (§16.1) or carries an internal id or a path falls back to the kind's copy
     (`errorwords.ts`), and the notice then offers Copy Diagnostics, whose text has the message
     and its detail as a diagnostics bundle would carry them (`diag_redact`: the home folder as
     `~`, no account name, Steam id or token), so the withheld words can still go into a report. -->
<script lang="ts">
  import type { AppInfo, IpcError } from '#lib/bindings.ts';
  import { copyDiagnostics as copyRedacted } from '#lib/diagnostics.ts';
  import { bytes } from '#lib/format.ts';
  import { CORE_WORDS, plainWords, sentence } from '#lib/errorwords.ts';
  import { copyForError, fmt, nextForError, strings } from '#lib/strings/index.ts';

  let {
    error,
    info = null,
    route = '',
    onretry
  }: { error: IpcError; info?: AppInfo | null; route?: string; onretry?: () => void } = $props();

  let copy = $derived(copyForError(error));
  /** What happened and what to do, in the core's words, for a kind whose copy is generic. */
  let step = $derived(CORE_WORDS.has(error.kind) && !error.notImplemented && plainWords(error.message) ? sentence(error.message) : null);
  /** The core's words were withheld (not plain words): Copy Diagnostics carries them. */
  let withheldWords = $derived(CORE_WORDS.has(error.kind) && !error.notImplemented && step === null);
  let copied = $state(false);
  // Another error in the same notice: not copied yet.
  $effect(() => {
    void error;
    copied = false;
  });
  let next = $derived(nextForError(error));
  let space = $derived(
    error.kind === 'noSpace' && error.space
      ? fmt(strings.space.needs, { required: bytes(error.space.required), available: bytes(error.space.available) })
      : null
  );

  async function copyDiagnostics() {
    // Redacted first (the bundle's rules): the message and detail often name home-folder paths.
    copied = await copyRedacted({ info, route, ipcError: error });
  }

  async function act() {
    if (next === 'copyDiagnostics') await copyDiagnostics();
    else onretry?.();
  }
</script>

<div class="error-notice" role="alert" data-testid="error-notice" data-kind={error.kind}>
  <strong>{copy.title}</strong>
  <span>{#if step}<span data-testid="error-step">{step}</span>{:else}{copy.body}{/if}{#if space}{' '}<span data-testid="error-space">{space}</span>{/if}</span>
  {#if next === 'copyDiagnostics' || ((next === 'retry' || next === 'refresh') && onretry)}
    <button onclick={act}>{copy.action}</button>
  {:else if next === 'openStorage' && route !== '/storage'}
    <a class="button" href="/storage" data-testid="error-open-storage">{strings.space.open}</a>
  {:else if next === 'openDownloads' && route !== '/downloads'}
    <a class="button" href="/downloads" data-testid="error-open-downloads">{copy.action}</a>
  {/if}
  {#if withheldWords && next !== 'copyDiagnostics'}
    <button data-testid="error-copy-diagnostics" onclick={copyDiagnostics}>{copied ? strings.errorScreen.copied : strings.errorScreen.copyDiagnostics}</button>
  {/if}
</div>

<style>
  .error-notice {
    display: flex;
    gap: 0.75rem;
    align-items: center;
    flex-wrap: wrap;
    padding: 0.75rem 1rem;
    border-radius: 8px;
    background: var(--warn-bg);
  }
  span {
    color: var(--text-2);
    flex: 1;
  }
  .button {
    padding: 0.25rem 0.75rem;
    border-radius: 6px;
    background: var(--chip-bg);
    color: var(--text);
    text-decoration: none;
  }
</style>
