<!-- The root error boundary's screen (ARCHITECTURE §16.4): "Reload" and "Copy diagnostics". -->
<script lang="ts">
  import type { AppInfo } from '#lib/bindings.ts';
  import { copyDiagnostics } from '#lib/diagnostics.ts';
  import { strings } from '#lib/strings/index.ts';

  let {
    error,
    info,
    route,
    status = 500,
    onreload
  }: { error: unknown; info: AppInfo | null; route: string; status?: number; onreload: () => void } = $props();

  // An unknown route is "Not found", everything else "Something went wrong".
  let title = $derived(status === 404 ? strings.error.notFound.title : strings.errorScreen.title);
  let body = $derived(status === 404 ? strings.error.notFound.body : strings.errorScreen.body);

  let copied = $state(false);

  async function copy() {
    copied = await copyDiagnostics({ info, route, error });
  }
</script>

<section class="error-screen" role="alert" data-testid="error-screen">
  <h1>{title}</h1>
  <p>{body}</p>
  <div class="actions">
    <button class="primary" data-testid="error-reload" onclick={onreload}>{strings.errorScreen.reload}</button>
    <button data-testid="error-copy" onclick={copy}>
      {copied ? strings.errorScreen.copied : strings.errorScreen.copyDiagnostics}
    </button>
  </div>
</section>

<style>
  .error-screen {
    max-width: 30rem;
    margin: 18vh auto 0;
    padding: 0 1.5rem;
    text-align: center;
  }
  h1 {
    font-size: 1.4rem;
    font-weight: 600;
    margin: 0 0 0.5rem;
  }
  p {
    color: var(--text-2);
    line-height: 1.45;
  }
  .actions {
    display: flex;
    gap: 0.5rem;
    justify-content: center;
    margin-top: 1.25rem;
  }
</style>
