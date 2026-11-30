<!-- The Svelte root error boundary (ARCHITECTURE §16.4). A render or effect error anywhere below it
     shows ErrorScreen instead of a blank window, and is reported to the app log. -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { AppInfo } from '#lib/bindings.ts';
  import { boundary } from '#lib/boundary.svelte.ts';
  import ErrorScreen from './ErrorScreen.svelte';

  let {
    children,
    info,
    route,
    onreload = () => location.reload()
  }: { children: Snippet; info: AppInfo | null; route: () => string; onreload?: () => void } = $props();
</script>

<svelte:boundary onerror={(error, reset) => boundary.capture(error, reset, route())}>
  {@render children()}
  {#snippet failed(error)}
    <ErrorScreen {error} {info} route={route()} {onreload} />
  {/snippet}
</svelte:boundary>
