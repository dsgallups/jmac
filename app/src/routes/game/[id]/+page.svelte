<!-- /game/[id] (ARCHITECTURE §16.2): one game's page; the id is the URL's (`steam:588430`). -->
<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { core } from '#lib/core.svelte.ts';
  import GameView from '#lib/components/GameView.svelte';

  let id = $derived(page.params.id ?? '');
</script>

{#key id}
  <GameView {id} route={page.url.pathname} info={core.info} onremoved={() => void goto('/library')} />
{/key}
