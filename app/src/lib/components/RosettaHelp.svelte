<!-- How to install Rosetta (research 09 §5, U8): wintomac has no command for it yet (contract-changes
     CCR-1.9-2), so this shows macOS's own way: one Terminal command, after which macOS asks for
     Apple's licence itself. Copy Command, Check Again, and the FAQ. The command never runs from
     jmac, and nothing here accepts a licence. Shown only with `showRosettaHelp` as the
     onboarding's Rosetta action, which waits on Core's ruling (contract-changes "M4: WP-4.8" R1);
     the default answer stays "Coming soon". -->
<script lang="ts">
  import { copyText } from '#lib/diagnostics.ts';
  import { strings } from '#lib/strings/index.ts';
  import RosettaFaq from './RosettaFaq.svelte';

  let { busy = false, oncheck }: { busy?: boolean; oncheck: () => void } = $props();

  const t = strings.welcome.rosetta;
  let note = $state<string | null>(null);

  async function copy() {
    note = (await copyText(t.command)) ? t.copied : t.copyFailed;
  }
</script>

<div class="rosetta card" data-testid="rosetta-help">
  <strong>{t.title}</strong>
  <p class="hint">{t.body}</p>
  <code class="command" data-testid="rosetta-command">{t.command}</code>
  <div class="row">
    <button data-testid="rosetta-copy" onclick={copy}>{t.copy}</button>
    <button class="primary" data-testid="rosetta-check" disabled={busy} onclick={oncheck}>{t.checkAgain}</button>
    {#if note}<span class="hint" role="status" data-testid="rosetta-note">{note}</span>{/if}
  </div>
  <RosettaFaq />
</div>

<style>
  .rosetta {
    display: grid;
    gap: 0.5rem;
  }
  .rosetta p {
    margin: 0;
  }
  .command {
    display: block;
    padding: 0.4rem 0.6rem;
    border-radius: 6px;
    background: var(--chip-bg);
    font-family: ui-monospace, Menlo, monospace;
    -webkit-user-select: all;
    user-select: all;
  }
</style>
