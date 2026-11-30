<!-- A virtualised grid (ARCHITECTURE §16.2 `/library`: "grid/list with art (TanStack Virtual)").
     Rows of `columns` tiles are virtualised with @tanstack/virtual-core: only the rows in view (plus
     `overscan`) are in the DOM, so a library of thousands of games scrolls like one of ten. Sizes and
     offsets go through the CSSOM (`cssVars`), never a `style=` attribute (CSP). Without layout (a
     zero-height scroller, as in jsdom) every row is rendered, so nothing is ever hidden by mistake. -->
<script lang="ts" generics="T">
  import { untrack, type Snippet } from 'svelte';
  import {
    Virtualizer,
    elementScroll,
    observeElementOffset,
    observeElementRect,
    type Rect,
    type VirtualItem
  } from '@tanstack/virtual-core';
  import { cssVars } from '#lib/actions.ts';

  let {
    items,
    key,
    tile,
    minWidth = 150,
    gap = 16,
    aspect = 1.5,
    extra = 64,
    overscan = 3,
    testid = 'virtual-grid'
  }: {
    items: T[];
    key: (item: T) => string;
    tile: Snippet<[T, number]>;
    /** The narrowest a tile may be (px); columns follow the width. */
    minWidth?: number;
    gap?: number;
    /** Art height / width of a tile. */
    aspect?: number;
    /** A tile's height below its art (title and chips), px. */
    extra?: number;
    overscan?: number;
    testid?: string;
  } = $props();

  let scroller = $state<HTMLElement | null>(null);
  let rect = $state<Rect>({ width: 0, height: 0 });
  let rows = $state<VirtualItem[]>([]);
  let total = $state(0);

  let columns = $derived(Math.max(1, Math.floor((rect.width + gap) / (minWidth + gap))));
  let rowCount = $derived(Math.ceil(items.length / columns));
  let tileWidth = $derived(rect.width > 0 ? (rect.width - gap * (columns - 1)) / columns : minWidth);
  let rowHeight = $derived(Math.ceil(tileWidth * aspect + extra));
  /** No layout: render every row. */
  let unmeasured = $derived(rect.height <= 0);
  let shown = $derived(
    unmeasured
      ? Array.from({ length: rowCount }, (_, index) => ({ index, start: index * (rowHeight + gap), key: index }))
      : rows.map((r) => ({ index: r.index, start: r.start, key: r.key }))
  );

  let v: Virtualizer<HTMLElement, HTMLElement> | null = null;

  function options() {
    return {
      count: rowCount,
      getScrollElement: () => scroller,
      estimateSize: () => rowHeight,
      gap,
      overscan,
      scrollToFn: elementScroll,
      observeElementOffset,
      observeElementRect: (inst: Virtualizer<HTMLElement, HTMLElement>, cb: (r: Rect) => void) =>
        observeElementRect(inst, (r) => {
          if (r.width !== rect.width || r.height !== rect.height) rect = r;
          cb(r);
        }),
      onChange: (inst: Virtualizer<HTMLElement, HTMLElement>) => {
        rows = inst.getVirtualItems();
        total = inst.getTotalSize();
      }
    };
  }

  // Create the virtualizer once the scroller exists; tear it down with the component.
  $effect(() => {
    if (!scroller) return;
    const inst = untrack(() => new Virtualizer<HTMLElement, HTMLElement>(options()));
    v = inst;
    const unmount = inst._didMount();
    inst._willUpdate();
    return () => {
      unmount();
      v = null;
    };
  });

  // Rows or their height changed (items, width): new options, re-measure.
  $effect(() => {
    void rowCount;
    void rowHeight;
    const inst = v;
    if (!inst) return;
    untrack(() => {
      inst.setOptions(options());
      inst._willUpdate();
      inst.measure();
      rows = inst.getVirtualItems();
      total = inst.getTotalSize();
    });
  });

  /** The tiles of one row. */
  const rowItems = (index: number) => items.slice(index * columns, index * columns + columns);
  let height = $derived(unmeasured ? rowCount * (rowHeight + gap) : total);
</script>

<div class="scroller" bind:this={scroller} data-testid={testid} data-columns={columns} data-rows={rowCount} data-shown={shown.length}>
  <div class="space" use:cssVars={{ '--height': `${height}px` }}>
    {#each shown as r (r.key)}
      <div class="row" data-index={r.index} use:cssVars={{ '--y': `${r.start}px`, '--cols': String(columns), '--gap': `${gap}px`, '--row-h': `${rowHeight}px` }}>
        {#each rowItems(r.index) as item, i (key(item))}
          {@render tile(item, r.index * columns + i)}
        {/each}
      </div>
    {/each}
  </div>
</div>

<style>
  .scroller {
    overflow-y: auto;
    overflow-x: hidden;
    height: 100%;
    min-height: 0;
    contain: content;
  }
  .space {
    position: relative;
    width: 100%;
    height: var(--height, auto);
  }
  .row {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    height: var(--row-h);
    transform: translateY(var(--y, 0));
    display: grid;
    grid-template-columns: repeat(var(--cols, 1), minmax(0, 1fr));
    gap: var(--gap, 16px);
  }
</style>
