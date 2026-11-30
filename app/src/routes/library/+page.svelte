<!-- /library (ARCHITECTURE §16.2): the game grid with art, filters and chips; a tile opens its page. -->
<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import type { GameSummary } from '#lib/bindings.ts';
  import { gameHref } from '#lib/routes.ts';
  import LibraryView from '#lib/components/LibraryView.svelte';

  const details = (g: GameSummary) => void goto(gameHref(g.id));
</script>

<LibraryView route={page.url.pathname} ondetails={details} goto={(url) => goto(url)} />
