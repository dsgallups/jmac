<!-- Rosetta and Intel apps (research 09 §5): what macOS's "Support Ending for Intel-based Apps"
     notice means for jmac, Apple's cut-off after macOS 27, and why Rosetta can be missing (a
     new Mac, or an upgrade to macOS 27.0 or 27.1; 27.2 keeps it). Linked from /welcome's Rosetta
     step and shown on /diagnostics. Promises nothing about Apple's games subset or about a version
     without Rosetta (that waits on the 2027 decision, MILESTONES M9), and never suggests turning
     off notifications or system protections. -->
<script lang="ts">
  import { strings } from '#lib/strings/index.ts';

  let { open = false }: { open?: boolean } = $props();
  const t = strings.faq.rosetta;
</script>

<details class="faq" id="rosetta-faq" data-testid="rosetta-faq" {open}>
  <summary>{t.title}</summary>
  <dl>
    {#each t.items as item, i (i)}
      <dt data-testid="faq-q">{item.q}</dt>
      <dd>{item.a}</dd>
    {/each}
  </dl>
</details>

<style>
  .faq summary {
    font-weight: 600;
  }
  dl {
    margin: 0.5rem 0 0;
    display: grid;
    gap: 0.25rem;
  }
  dt {
    font-weight: 600;
    margin-top: 0.4rem;
  }
  dd {
    margin: 0;
    color: var(--text-2);
  }
</style>
