<!-- The root error page. SvelteKit wraps every route in a boundary that renders this for load and
     render errors (and unknown routes); it shows the same ErrorScreen as the layout's RootBoundary
     ("Reload", "Copy diagnostics"; ARCHITECTURE §16.4). -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import { page } from '$app/state';
  import ErrorScreen from '#lib/components/ErrorScreen.svelte';
  import { boundary } from '#lib/boundary.svelte.ts';
  import { core } from '#lib/core.svelte.ts';

  let { error }: { error?: unknown } = $props();

  const shown = () => error ?? page.error;
  const route = page.url.pathname;

  function capture() {
    boundary.captureRoute(shown(), page.status, route);
  }
  capture();
  onDestroy(() => boundary.clearRoute());
</script>

<ErrorScreen error={shown()} info={core.info} {route} status={page.status} onreload={() => location.reload()} />
