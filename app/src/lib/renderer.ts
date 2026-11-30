// The renderer chip ("Metal: DXMT", ARCHITECTURE §16.2) and the Game Mode chip (§11.6): display
// names for the catalog's renderer ids. No Wine vocabulary (§16.1): wined3d is "Compatibility".
import type { GameModeState, RendererId } from '#lib/bindings.ts';
import { strings } from '#lib/strings/index.ts';

const R = strings.renderer;

/** Id prefixes, most specific first (`dxvk-macos-1.10.3-20230507` → DXVK). */
const NAMES: ReadonlyArray<[string, string]> = [
  ['d3dmetal', R.d3dmetal],
  ['dxmt', R.dxmt],
  ['winemetalgl', R.winemetalgl],
  ['vkd3d-proton', R.vkd3dProton],
  ['vkd3d', R.vkd3d],
  ['dxvk', R.dxvk],
  ['wined3d-vk', R.compatVk],
  ['wined3d-gl', R.compatGl],
  ['wined3d', R.compatVk],
  ['apple-gl', R.appleGl],
  ['moltenvk', R.moltenvk],
  ['winevulkan', R.winevulkan],
  ['cnc-ddraw', R.cncDdraw]
];

/** The chip text for a renderer id; an unknown id is shown as it is. */
export function rendererLabel(id: RendererId | null | undefined): string {
  if (!id) return R.none;
  for (const [prefix, name] of NAMES) if (id === prefix || id.startsWith(`${prefix}-`)) return name;
  return id;
}

/**
 * A chain as the core explains it (`graphics.chain`: renderer ids joined by commas) in display
 * names: `d3dmetal,dxmt-0.80` → `Metal: D3DMetal, Metal: DXMT`.
 */
export function rendererChainLabel(value: string): string {
  return value
    .split(',')
    .map((id) => id.trim())
    .filter((id) => id !== '')
    .map((id) => rendererLabel(id))
    .join(', ');
}

/** The Game Mode chip's text. */
export function gameModeLabel(s: GameModeState): string {
  return strings.gameMode[s];
}
