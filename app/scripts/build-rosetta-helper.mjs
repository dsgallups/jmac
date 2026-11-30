#!/usr/bin/env node
// Builds jmac's Rosetta helper (WP-4.5.2, G5; CCR-1.9-2): `jmac-rosetta.app`, an
// x86_64-only agent app whose program exits 0 at once (`src-tauri/helpers/rosetta/main.c`).
// jmac opens it through LaunchServices (`wtm_sys::lsregister::open_app`), so that on a Mac
// without Rosetta macOS shows its own install dialog and Apple's licence; the doctor's Rosetta
// probe runs its program too (`wtm_diag::rosetta`). It never installs Rosetta itself.
//
// Output: `src-tauri/binaries/jmac-rosetta.app` (git-ignored with the sidecars), compiled with
// `cc -arch x86_64`, checked to be x86_64 only (`lipo -archs`) and signed ad hoc, so the app's
// own signature can seal it. Tauri copies it to `Contents/Helpers/` (`bundle.macOS.files` in
// `tauri.conf.json`), and `cargo xtask release` checks it and signs it inside-out again.
//
// `scripts/build-sidecars.mjs` runs it for every bundle build; alone: `node scripts/build-rosetta-helper.mjs`.
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, rmSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

/** The helper bundle's name (`wtm_diag::rosetta::HELPER_APP`) and program (`HELPER_EXE`). */
export const HELPER_APP = 'jmac-rosetta.app';
export const HELPER_EXE = 'jmac-rosetta';
/** Its code identifier (`CFBundleIdentifier` in its Info.plist). */
const HELPER_ID = 'io.github.dsgallups.jmac.rosetta-helper';

/** Each tool runs in well under a minute. */
const DEADLINE_MS = 2 * 60 * 1000;

function run(tool, args) {
  const r = spawnSync(tool, args, { encoding: 'utf8', timeout: DEADLINE_MS });
  if (r.error) throw new Error(`build-rosetta-helper: ${tool} could not run: ${r.error.message}`);
  if (r.status !== 0) {
    throw new Error(`build-rosetta-helper: ${tool} ${args.join(' ')} failed (${r.signal ?? r.status}): ${r.stderr.trim()}`);
  }
  return r.stdout;
}

/** Builds, checks and signs the helper; returns the bundle's path. */
export function buildRosettaHelper(appDir = resolve(dirname(fileURLToPath(import.meta.url)), '..')) {
  const src = join(appDir, 'src-tauri', 'helpers', 'rosetta');
  const app = join(appDir, 'src-tauri', 'binaries', HELPER_APP);
  const exe = join(app, 'Contents', 'MacOS', HELPER_EXE);
  rmSync(app, { recursive: true, force: true });
  mkdirSync(dirname(exe), { recursive: true });
  copyFileSync(join(src, 'Info.plist'), join(app, 'Contents', 'Info.plist'));
  run('/usr/bin/cc', ['-arch', 'x86_64', '-mmacosx-version-min=15.0', '-Os', '-Wall', '-Werror', '-o', exe, join(src, 'main.c')]);
  const archs = run('/usr/bin/lipo', ['-archs', exe]).trim();
  if (archs !== 'x86_64') throw new Error(`build-rosetta-helper: ${exe} is ${archs}, not x86_64 only`);
  run('/usr/bin/codesign', ['--force', '--sign', '-', '--timestamp=none', '--identifier', HELPER_ID, app]);
  run('/usr/bin/codesign', ['--verify', '--strict', app]);
  console.error(`build-rosetta-helper: ${app} (${archs}, ${statSync(exe).size} bytes, signed ad hoc)`);
  return app;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    buildRosettaHelper();
  } catch (e) {
    console.error(e instanceof Error ? e.message : String(e));
    process.exit(1);
  }
}
