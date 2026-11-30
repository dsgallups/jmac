<!-- /confirm: every deep link lands here first (ARCHITECTURE §16.4). Nothing runs until the user
     clicks. -->
<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { commands, type IpcError } from '#lib/bindings.ts';
  import { core } from '#lib/core.svelte.ts';
  import { appEvents } from '#lib/appevents.svelte.ts';
  import ErrorNotice from '#lib/components/ErrorNotice.svelte';
  import { call, normalizeError } from '#lib/ipc.ts';
  import { strings } from '#lib/strings/index.ts';

  let link = $derived(appEvents.current);
  let title = $state<string | null>(null);
  let error = $state<IpcError | null>(null);

  $effect(() => {
    title = null;
    error = null;
    const l = link;
    if (l?.action === 'launch') {
      call(commands.gameGet(l.target)).then(
        (g) => (title = g.summary.title),
        (e) => (error = normalizeError(e))
      );
    }
  });

  async function confirm() {
    const l = link;
    if (!l) return;
    try {
      if (l.action === 'launch') await call(commands.gamePlay(l.target, {}));
      else await call(commands.exportRepair(l.target));
      appEvents.done();
      if (!appEvents.current) await goto(l.action === 'launch' ? '/library' : '/downloads');
    } catch (e) {
      error = normalizeError(e);
    }
  }

  async function cancel() {
    appEvents.done();
    if (!appEvents.current) await goto('/library');
  }
</script>

<section class="confirm" data-testid="confirm">
  {#if !link}
    <p>{strings.confirm.nothing}</p>
  {:else}
    <h1>{link.action === 'launch' ? strings.confirm.launchTitle : strings.confirm.repairTitle}</h1>
    <p class="target">{title ?? link.target}</p>
    <p>{link.action === 'launch' ? strings.confirm.launchBody : strings.confirm.repairBody}</p>
    {#if error}<ErrorNotice {error} info={core.info} route={page.url.pathname} />{/if}
    <div class="actions">
      <button onclick={cancel}>{strings.confirm.cancel}</button>
      <button class="primary" onclick={confirm}>
        {link.action === 'launch' ? strings.confirm.launchAction : strings.confirm.repairAction}
      </button>
    </div>
  {/if}
</section>

<style>
  .confirm {
    max-width: 30rem;
    margin: 16vh auto 0;
    padding: 0 1.5rem;
    text-align: center;
  }
  h1 {
    font-size: 1.4rem;
  }
  .target {
    font-weight: 600;
  }
  .actions {
    display: flex;
    gap: 0.5rem;
    justify-content: center;
    margin-top: 1rem;
  }
</style>
