<!-- /steam (ARCHITECTURE §16.2): sign-in, the Windows Steam app, the downloader, library folders. -->
<script lang="ts">
  import { page } from '$app/state';
  import { core } from '#lib/core.svelte.ts';
  import SteamView from '#lib/components/SteamView.svelte';
</script>

<SteamView route={page.url.pathname} info={core.info} />
