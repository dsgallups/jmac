<!-- Test fixture: RootBoundary around a child that may throw. -->
<script lang="ts">
  import RootBoundary from '../components/RootBoundary.svelte';
  import Thrower from './Thrower.svelte';

  let { armed, onreload }: { armed: boolean; onreload: () => void } = $props();
</script>

<RootBoundary info={null} route={() => '/library'} {onreload}>
  <Thrower {armed} />
</RootBoundary>
