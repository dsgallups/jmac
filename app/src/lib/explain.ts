// "Why?" (ARCHITECTURE §16.2, §14): the layer that set each value and why a renderer was not
// used, in words. The keys and files stay as the core reports them (they are what a recipe
// author edits); the layers and reasons get copy.
import type { Layer, RejectReason } from '#lib/bindings.ts';
import { fmt, strings } from '#lib/strings/index.ts';

const T = strings.game;

/** "Recipe for this game (revision 3)", "Profile for unity games", "Your setting". */
export function layerLabel(l: Layer): string {
  switch (l.kind) {
    case 'global':
      return T.layer.global;
    case 'lane':
      return T.layer.lane;
    case 'engine':
      return fmt(T.layer.engine, { name: l.value });
    case 'recipe':
      return fmt(T.layer.recipe, { rev: l.value.rev });
    case 'variant':
      return fmt(T.layer.variant, { n: l.value });
    case 'learned':
      return T.layer.learned;
    case 'user':
      return T.layer.user;
  }
}

const API_NAMES: Record<string, string> = {
  d3d12: 'Direct3D 12',
  d3d11: 'Direct3D 11',
  d3d10: 'Direct3D 10',
  d3d9: 'Direct3D 9',
  d3d8: 'Direct3D 8',
  d3d7: 'Direct3D 7',
  ddraw: 'DirectDraw',
  opengl: 'OpenGL',
  vulkan: 'Vulkan'
};

/** Why the planner dropped a renderer ("needs Apple's D3DMetal (import it in Engines)"). */
export function rejectionText(r: RejectReason): string {
  const t = T.reject;
  switch (r.kind) {
    case 'not-installed':
      return t['not-installed'];
    case 'not-imported':
      return t['not-imported'];
    case 'never':
      return t.never;
    case 'api-unsupported':
      return fmt(t['api-unsupported'], { api: API_NAMES[r.api] ?? r.api });
    case 'bitness':
      return fmt(t.bitness, { bitness: r.needed === 'x86' ? '32-bit' : '64-bit' });
    case 'unix-arch':
      return t['unix-arch'];
    case 'lane-caps':
      return fmt(t['lane-caps'], { missing: r.missing });
    case 'no-strategy':
      return t['no-strategy'];
    case 'macos-too-old':
      return fmt(t['macos-too-old'], { needed: r.needed, host: r.host });
    case 'known-broken':
      return t['known-broken'];
    case 'experimental':
      return t.experimental;
    case 'licence':
      return fmt(t.licence, { reason: r.reason });
    case 'validation-failed':
      return t['validation-failed'];
    case 'no-vulkan-driver':
      return t['no-vulkan-driver'];
  }
}

/**
 * The redistributables a title needs that wintomac cannot install by itself: `needs-redist:<name>`
 * issue flags (contract-changes CCR-3.5-4; the dependencies stage, ARCHITECTURE §12.2 step 6,
 * turns unknown `_CommonRedist` / `installscript.vdf` entries into them).
 */
export function neededRedists(flags: readonly string[]): string[] {
  return flags.filter((f) => f.startsWith('needs-redist:')).map((f) => f.slice('needs-redist:'.length)).filter((n) => n !== '');
}

/** The launcher a title needs (`needs-launcher:<id>`), if any. */
export function neededLauncher(flags: readonly string[]): string | null {
  const f = flags.find((x) => x.startsWith('needs-launcher:'));
  return f ? f.slice('needs-launcher:'.length) || null : null;
}

/** Flags shown as "Known issue: …" (the needs-* flags have their own lines). */
export function otherFlags(flags: readonly string[]): string[] {
  return flags.filter((f) => !f.startsWith('needs-redist:') && !f.startsWith('needs-launcher:'));
}

/** Display names of the catalog's redistributable ids (`vcredist-2015-x64` → "VC++ 2015 (64-bit)"). */
export function redistName(id: string): string {
  const vc = /^vcredist-(\d{4})-(x86|x64)$/.exec(id);
  if (vc) return `Visual C++ ${vc[1]} (${vc[2] === 'x64' ? '64-bit' : '32-bit'})`;
  const named: Record<string, string> = {
    'directx-jun2010': 'DirectX (June 2010)',
    physx: 'PhysX',
    'xna-4.0': 'XNA 4.0',
    'ue4-prereqs': 'Unreal Engine prerequisites'
  };
  if (named[id]) return named[id];
  const net = /^dotnet-?(\d[\d.]*)$/.exec(id);
  if (net) return `.NET Framework ${net[1]}`;
  return id;
}
