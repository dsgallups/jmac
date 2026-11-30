// Finding 17 (M4 hands-on, 2026-11-20): raw renderer ids reached the screen ("Learned on this Mac:
// winevulkan works best here.", the Graphics tab's "Now: d3dmetal,dxmt-0.80,…"). Every renderer
// the catalog can name has a display name, and the places that print one use it.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { GameDetail } from './bindings.ts';
import { learnedLine } from './gamefacts.ts';
import { KEYS, nowValue } from './overrides.ts';
import { rendererChainLabel, rendererLabel } from './renderer.ts';
import en from './strings/en.json';

/** Every renderer id `catalog/renderers.toml` declares, and every Vulkan driver it names. */
function catalogRenderers(): string[] {
  const toml = readFileSync(resolve(process.cwd(), '../catalog/renderers.toml'), 'utf8').replace(/#.*$/gm, '');
  const ids = new Set<string>();
  for (const block of toml.split(/^\[\[/m).filter((b) => b.startsWith('renderer]]'))) {
    const id = /^id\s*=\s*"([^"]+)"/m.exec(block)?.[1];
    if (id) ids.add(id);
    const drivers = /vulkan_driver\s*=\s*\{\s*candidates\s*=\s*\[([^\]]*)\]/.exec(block)?.[1] ?? '';
    for (const m of drivers.matchAll(/"([^"]+)"/g)) if (m[1]) ids.add(m[1]);
  }
  return [...ids].sort();
}

describe('renderer display names (finding 17)', () => {
  it('reads the catalog (guards the parser, so the next test is not vacuous)', () => {
    const ids = catalogRenderers();
    expect(ids.length).toBeGreaterThanOrEqual(12);
    for (const id of ['dxmt-0.80', 'winevulkan', 'cnc-ddraw-7.1.0.0', 'd3dmetal', 'moltenvk-1.4.2']) expect(ids).toContain(id);
  });

  it('names every renderer of the catalog, with no Wine vocabulary', () => {
    const unnamed = catalogRenderers().filter((id) => rendererLabel(id) === id);
    expect(unnamed).toEqual([]);
    for (const id of catalogRenderers()) expect(rendererLabel(id).toLowerCase()).not.toContain('wine');
  });

  it('the learned line names the winner', () => {
    const d = { learned: { renderer: 'winevulkan', wins: 2 } } as unknown as GameDetail;
    expect(learnedLine(d)).toBe(`Learned on this Mac: ${en.renderer.winevulkan} works best here.`);
  });

  it("the Graphics tab's Now: line shows the chain in display names", () => {
    expect(rendererChainLabel('d3dmetal,dxmt-0.80,dxvk-macos-1.10.3')).toBe('Metal: D3DMetal, Metal: DXMT, Vulkan: DXVK');
    expect(rendererChainLabel('')).toBe('');
    expect(nowValue(KEYS.chain, 'winevulkan, cnc-ddraw-7.1.0.0')).toBe(`${en.renderer.winevulkan}, ${en.renderer.cncDdraw}`);
    // Other keys stay as the core reports them.
    expect(nowValue(KEYS.args, '-novid,-windowed')).toBe('-novid,-windowed');
  });
});
