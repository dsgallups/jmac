<!-- Test fixture: throws while rendering when `armed`. -->
<script lang="ts">
  let { armed }: { armed: boolean } = $props();
  function maybeThrow() {
    if (armed) throw new Error('fixture render error');
  }
  maybeThrow();
</script>

<p data-testid="thrower-ok">fine</p>
