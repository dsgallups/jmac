// A game's own settings (ARCHITECTURE §16.2 `/game/[id]` ▸ Advanced; M4 contracts D1): the stored
// user layer as the core returns it (`game_overrides_get`), changed one value at a time and sent
// back whole (`game_overrides_set` replaces the layer, so nothing the user set elsewhere is lost),
// with each value's effective setting and the layer that set it from `game_explain`. Pure
// functions; the tabs component holds the state.
import type {
  EffectiveConfigView,
  ExplainedValue,
  GameDetail,
  RendererId,
  UserOverridesDto,
  UserOverridesView
} from '#lib/bindings.ts';
import { rendererChainLabel } from '#lib/renderer.ts';

export type Tab = 'display' | 'input' | 'graphics' | 'launch' | 'compat';

/** The tabs in the order they show. */
export const TABS: Tab[] = ['display', 'input', 'graphics', 'launch', 'compat'];

/** The boolean settings, the tab each is on, and the `game explain` key that reports it (E9). */
export type BoolField =
  | 'retina'
  | 'hud'
  | 'metalfx'
  | 'optionIsAlt'
  | 'commandIsCtrl'
  | 'cursorClipping'
  | 'experimental'
  | 'dxr'
  | 'd3dmetalMtl4';

export type BoolSetting = {
  field: BoolField;
  tab: Tab;
  key: string;
  /** Shown only when D3DMetal is in the game's graphics chain. */
  d3dmetal?: boolean;
};

export const BOOL_SETTINGS: readonly BoolSetting[] = [
  { field: 'retina', tab: 'display', key: 'runtime.retina' },
  { field: 'hud', tab: 'display', key: 'graphics.hud' },
  { field: 'metalfx', tab: 'display', key: 'graphics.metalfx_spatial' },
  { field: 'optionIsAlt', tab: 'input', key: 'input.option_is_alt' },
  { field: 'commandIsCtrl', tab: 'input', key: 'input.command_is_ctrl' },
  { field: 'cursorClipping', tab: 'input', key: 'input.cursor_clipping' },
  { field: 'experimental', tab: 'graphics', key: 'graphics.experimental_ok' },
  { field: 'dxr', tab: 'graphics', key: 'env.D3DM_SUPPORT_DXR', d3dmetal: true },
  { field: 'd3dmetalMtl4', tab: 'graphics', key: 'env.D3DM_MTL4', d3dmetal: true }
];

/** The explain keys of the other settings. */
export const KEYS = {
  maxFps: 'graphics.max_fps',
  chain: 'graphics.chain',
  sync: 'runtime.sync',
  steamLaunch: 'steam.launch',
  args: 'launch.args'
} as const;

/** The frame-rate limits offered (none, or one of these). */
export const FPS_CHOICES: readonly number[] = [30, 60, 120];

/** Nothing stored: what `game_overrides_get` answers for a game without its own settings. */
export function emptyOverrides(): UserOverridesView {
  return {
    chain: null,
    sync: null,
    steamLaunch: null,
    args: null,
    env: null,
    retina: null,
    experimental: null,
    maxFps: null,
    metalfx: null,
    hud: null,
    optionIsAlt: null,
    commandIsCtrl: null,
    cursorClipping: null,
    dxr: null,
    d3dmetalMtl4: null,
    launchVariant: null,
    source: null
  };
}

/** The whole stored layer as `game_overrides_set` takes it (every field; `null` = not set). */
export function toDto(v: UserOverridesView): UserOverridesDto {
  return {
    chain: v.chain ? [...v.chain] : null,
    sync: v.sync,
    steamLaunch: v.steamLaunch,
    args: v.args ? [...v.args] : null,
    env: v.env ? v.env.map((e) => ({ key: e.key, value: e.value })) : null,
    retina: v.retina,
    experimental: v.experimental,
    maxFps: v.maxFps,
    metalfx: v.metalfx,
    hud: v.hud,
    optionIsAlt: v.optionIsAlt,
    commandIsCtrl: v.commandIsCtrl,
    cursorClipping: v.cursorClipping,
    dxr: v.dxr,
    d3dmetalMtl4: v.d3dmetalMtl4,
    launchVariant: v.launchVariant,
    source: v.source
  };
}

/** The stored layer with one value changed, as the view the core answers after a set. */
export function withValue<K extends keyof UserOverridesView>(
  v: UserOverridesView,
  key: K,
  value: UserOverridesView[K]
): UserOverridesView {
  return { ...v, [key]: value };
}

/** A boolean setting as the three choices the tabs offer. */
export type Tri = 'default' | 'on' | 'off';

export function tri(v: boolean | null | undefined): Tri {
  return v === true ? 'on' : v === false ? 'off' : 'default';
}

export function fromTri(t: Tri): boolean | null {
  return t === 'on' ? true : t === 'off' ? false : null;
}

/** The value the core reports for `key`, if any. */
export function explained(view: EffectiveConfigView | null, key: string): ExplainedValue | null {
  return view?.values.find((v) => v.key === key) ?? null;
}

/**
 * An explained value as a "Now:" line shows it: the chain's renderer ids (`graphics.chain`, joined
 * by commas) in display names, any other value as the core reports it.
 */
export function nowValue(key: string, value: string): string {
  return key === KEYS.chain ? rendererChainLabel(value) : value;
}

/**
 * The chain with the step at `from` moved to `to` (drag and drop, Move Up/Down). Out-of-range
 * indices leave it as it is. Always a new array.
 */
export function moveStep(chain: readonly RendererId[], from: number, to: number): RendererId[] {
  const out = [...chain];
  if (from < 0 || from >= out.length || to < 0 || to >= out.length || from === to) return out;
  const [step] = out.splice(from, 1);
  out.splice(to, 0, step as RendererId);
  return out;
}

/** Whether two chains list the same steps in the same order. */
export function sameChain(a: readonly RendererId[] | null, b: readonly RendererId[] | null): boolean {
  if (!a || !b) return a === b;
  return a.length === b.length && a.every((r, i) => r === b[i]);
}

/**
 * Splits typed launch arguments into words: spaces separate them, and double or single quotes keep
 * spaces inside one (`-name "My Save"` → `-name`, `My Save`). An unclosed quote runs to the end.
 */
export function parseArgs(text: string): string[] {
  const out: string[] = [];
  let cur = '';
  let quote: '"' | "'" | null = null;
  let has = false;
  for (const ch of text) {
    if (quote) {
      if (ch === quote) quote = null;
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
      has = true;
    } else if (/\s/.test(ch)) {
      if (has || cur !== '') out.push(cur);
      cur = '';
      has = false;
    } else {
      cur += ch;
      has = true;
    }
  }
  if (has || cur !== '') out.push(cur);
  return out;
}

/**
 * One argument as `parseArgs` reads it back: bare when it holds no space or quote; otherwise in
 * double quotes, or single quotes when it holds a double quote; an argument holding both kinds is
 * written in double-quoted parts with each `"` in single quotes (`a"b'c` → `"a"'"'"b'c"`).
 */
function quoteArg(a: string): string {
  if (a !== '' && !/[\s"']/.test(a)) return a;
  if (!a.includes('"')) return `"${a}"`;
  if (!a.includes("'")) return `'${a}'`;
  return a
    .split('"')
    .map((part) => `"${part}"`)
    .join(`'"'`);
}

/** The arguments as one line: the inverse of `parseArgs` (`parseArgs(formatArgs(a))` equals `a`). */
export function formatArgs(args: readonly string[]): string {
  return args.map(quoteArg).join(' ');
}

/**
 * The text of "Copy Steam Launch Option" (U8; kickoff rule 9: wintomac never writes it into Steam
 * itself): only a line the core provides (research 09's launch relay, `GameDetail.steam_launch_option`,
 * contract-changes "M4: WP-4.8" R3), never one the UI composes. A line made here from the extra
 * arguments would not be what wintomac passes (the renderer's switch, the recipe's arguments and
 * their display placeholders are the core's), and under `-applaunch` Steam would add the arguments
 * a second time. `null` until the core sends one, so the button stays off.
 */
export function steamLaunchOption(detail: GameDetail): string | null {
  const line = (detail as GameDetail & { steamLaunchOption?: string | null }).steamLaunchOption;
  return typeof line === 'string' && line.trim() !== '' ? line : null;
}
