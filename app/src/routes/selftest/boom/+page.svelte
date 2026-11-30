<!-- Throws while rendering only when the `ui` self-test arms it, to prove that a route's render
     error lands on the root +error.svelte (ErrorScreen) inside the real WKWebView. -->
<script lang="ts">
  import { boom, explode } from '#lib/selftest/boom.svelte.ts';
</script>

{#if boom.route}{explode('route')}{/if}
