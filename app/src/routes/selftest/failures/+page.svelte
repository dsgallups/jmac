<!-- Self-test page: every /welcome failure path rendered with sample data, so the `ui` suite can
     check each one's copy and single action inside the real WKWebView. Not linked from the app. -->
<script lang="ts">
  import FailurePanel from '#lib/components/FailurePanel.svelte';
  import type { Failure, FailureKind } from '#lib/welcome.ts';

  const KINDS: FailureKind[] = ['macos', 'apfs', 'rosetta', 'lowSpace', 'network', 'pruned', 'interrupted'];
  const sample = (kind: FailureKind): Failure => ({
    kind,
    detail: `sample ${kind}`,
    required: kind === 'lowSpace' ? 5_490_000_000 : null,
    available: kind === 'lowSpace' ? 1_200_000_000 : null,
    job: null
  });
  let clicked = $state<FailureKind[]>([]);
</script>

<section class="page" data-testid="page-selftest-failures">
  {#each KINDS as kind (kind)}
    <FailurePanel failure={sample(kind)} onaction={() => (clicked = [...clicked, kind])} />
  {/each}
  <p data-testid="failures-clicked">{clicked.join(',')}</p>
</section>
