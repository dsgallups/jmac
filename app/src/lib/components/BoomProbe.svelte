<!-- Renders nothing; throws while rendering when the `ui` self-test arms `boom.layout`. -->
<script lang="ts">
  import { boom, explode } from '#lib/selftest/boom.svelte.ts';
</script>

{#if boom.layout}{explode('layout')}{/if}
