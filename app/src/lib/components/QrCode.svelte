<!-- The Steam sign-in QR code. The core renders it as SVG (§12.1); it is shown as an image, so the
     markup never runs in the page (the CSP's img-src allows data: URIs). -->
<script lang="ts">
  let { svg, label }: { svg: string; label: string } = $props();

  let src = $derived(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`);
</script>

<img class="qr" {src} alt={label} data-testid="qr" />

<style>
  .qr {
    width: 180px;
    height: 180px;
    padding: 8px;
    border-radius: 10px;
    background: white;
    image-rendering: pixelated;
  }
</style>
