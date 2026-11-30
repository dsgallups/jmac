<!-- DepotDownloader's QR (M4 contracts D6; WP-4.6): a Steam download that only DepotDownloader can
     make asks the user to approve it with the Steam app on their phone. Shown over any page while
     the core asks (`ui.downloadQr`), with a countdown; gone when the download job ends, or on Hide.
     The code is rendered in Rust; the challenge URL never reaches the UI. -->
<script lang="ts">
  import { core } from '#lib/core.svelte.ts';
  import { fmt, strings } from '#lib/strings/index.ts';
  import QrCode from './QrCode.svelte';

  const t = strings.steam.downloadQr;
  let hidden = $state<string | null>(null);
  let since = $state(Date.now());
  let now = $state(Date.now());

  let qr = $derived(core.ui.downloadQr);
  let left = $derived(qr ? Math.max(0, Math.ceil(qr.expiresInS - Math.max(0, now - since) / 1000)) : 0);

  // A new code starts its own countdown and shows again after Hide.
  $effect(() => {
    if (qr) {
      since = Date.now();
      now = since;
    }
  });
  $effect(() => {
    if (!qr) return;
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });
</script>

{#if qr && hidden !== qr.svg}
  <div class="download-qr card" role="dialog" aria-label={t.title} data-testid="download-qr" data-left={left}>
    <QrCode svg={qr.svg} label={t.title} />
    <div class="text">
      <strong>{t.title}</strong>
      <p class="hint">{t.body}</p>
      {#if left > 0}
        <p class="hint" data-testid="download-qr-countdown">{fmt(strings.steam.expires, { s: left })}</p>
      {:else}
        <p class="hint">{strings.steam.expired}</p>
      {/if}
      <button data-testid="download-qr-hide" onclick={() => (hidden = qr?.svg ?? null)}>{t.hide}</button>
    </div>
  </div>
{/if}

<style>
  .download-qr {
    position: fixed;
    left: calc(210px + 1rem);
    bottom: 1rem;
    z-index: 40;
    display: flex;
    gap: 0.9rem;
    align-items: center;
    max-width: 26rem;
    background: var(--content-bg);
    box-shadow: 0 4px 16px rgb(0 0 0 / 0.18);
  }
  .text {
    display: grid;
    gap: 0.3rem;
  }
  .text p {
    margin: 0;
  }
</style>
