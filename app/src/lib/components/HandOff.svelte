<!-- "Open in steamac" / "Play in Steam" (MILESTONES M4 exit 6; M4 contracts D2, D7): a Linux-only
     title goes to steamac, a Mac-native one to Valve's Steam for Mac. When the app is missing, the
     button opens its download page instead (the core decides; `game_open_external`). -->
<script lang="ts">
  import { commands, type AppInfo, type GameId, type HandlerView, type IpcError } from '#lib/bindings.ts';
  import { handOffDone, handOffHint, handOffLabel } from '#lib/gamefacts.ts';
  import { call, normalizeError } from '#lib/ipc.ts';
  import ErrorNotice from './ErrorNotice.svelte';

  let {
    game,
    handler,
    primary = false,
    info = null,
    route = ''
  }: { game: GameId; handler: HandlerView; primary?: boolean; info?: AppInfo | null; route?: string } = $props();

  let busy = $state(false);
  let note = $state<string | null>(null);
  let error = $state<IpcError | null>(null);

  async function open() {
    busy = true;
    note = null;
    error = null;
    try {
      note = handOffDone(await call(commands.gameOpenExternal(game)));
    } catch (e) {
      error = normalizeError(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="handoff" data-testid="handoff" data-kind={handler.kind} data-available={handler.available}>
  <div class="row">
    <button class:primary data-testid="handoff-button" disabled={busy} onclick={open}>{handOffLabel(handler)}</button>
    <span class="hint grow">{handOffHint(handler)}</span>
  </div>
  {#if note}<p class="hint" role="status" data-testid="handoff-note">{note}</p>{/if}
  {#if error}<ErrorNotice {error} {info} {route} />{/if}
</div>

<style>
  .handoff {
    display: grid;
    gap: 0.35rem;
  }
  .handoff p {
    margin: 0;
  }
</style>
