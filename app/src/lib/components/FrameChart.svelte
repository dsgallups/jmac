<!-- A session's frame times (frames.ts): a polyline over 60 Hz reference lines, and the frame the
     steady part starts at (Game Mode on + 1 s) in the caption. SVG attributes only (the CSP allows
     no inline styles). -->
<script lang="ts">
  import type { FrameSeries } from '#lib/bindings.ts';
  import { frameChart } from '#lib/frames.ts';
  import { fmt, strings } from '#lib/strings/index.ts';

  let { series, label }: { series: FrameSeries; label: string } = $props();

  const t = strings.diagnostics;
  let chart = $derived(frameChart(series));
  const ms = (milli: number) => (milli / 1000).toFixed(1);
</script>

<figure class="frames" data-testid="frame-chart" data-points={series.points.length} data-steady={chart.steadyFrom !== null}>
  {#if series.points.length === 0}
    <p class="hint" data-testid="frames-none">{t.framesNone}</p>
  {:else}
    <svg
      viewBox="0 0 {chart.width} {chart.height}"
      width="100%"
      height={chart.height}
      preserveAspectRatio="none"
      role="img"
      aria-label={label}
    >
      {#each chart.refs as r (r.milli)}
        <line class="ref" x1="0" x2={chart.width} y1={r.y} y2={r.y} stroke-dasharray="4 4" />
      {/each}
      <polyline class="line" data-testid="frames-line" points={chart.points} fill="none" stroke-width="1.5" />
    </svg>
    <figcaption class="hint">
      {fmt(t.framesSummary, { frames: series.frames, max: ms(chart.maxMilli) })}
      {#each chart.refs as r (r.milli)}<span class="ref-label">· {fmt(t.framesTarget, { ms: ms(r.milli) })}</span>{/each}
      {#if chart.steadyFrom !== null}<span data-testid="frames-steady">· {fmt(t.framesSteady, { frame: chart.steadyFrom + 1, frames: series.frames })}</span>{/if}
    </figcaption>
  {/if}
</figure>

<style>
  .frames {
    margin: 0.4rem 0 0;
  }
  svg {
    display: block;
    border-radius: 6px;
    background: var(--chip-bg);
  }
  .line {
    stroke: var(--accent);
  }
  .ref {
    stroke: var(--line);
  }
  figcaption {
    margin-top: 0.25rem;
    font-size: 0.85em;
  }
  .ref-label {
    margin-left: 0.25rem;
  }
</style>
