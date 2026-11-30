#!/usr/bin/env node
// Fills `src-tauri/resources` with `cargo xtask release --bundle-resources`: the complete canary
// set of `testapps/Makefile` in `resources/testapps/{bin,media}` (the bundle's
// `Contents/Resources/testapps`, `wtm_runtime::canary::BUNDLED_TESTAPPS`) and the generated
// `resources/THIRD-PARTY-NOTICES.txt` (G29). That runs first: on a fresh clone without canaries it
// stops at once, naming `cargo xtask testapps` (G25), before minutes of release builds. Then
// builds the app's sidecars (ARCHITECTURE §16.4: `wintomac-stub` and `wtm-dyld-exec`; the CLI is
// the app's own binary, multi-call) in release and copies them to
// `src-tauri/binaries/<name>-<target triple>`, where Tauri's `externalBin` expects them, and
// last the x86_64 Rosetta helper (`build-rosetta-helper.mjs`, WP-4.5.2: `binaries/jmac-rosetta.app`,
// the bundle's `Contents/Helpers/jmac-rosetta.app` through `bundle.macOS.files`).
// `tauri build` runs this first (`beforeBuildCommand`); debug builds use the placeholders that
// `src-tauri/build.rs` writes instead.
//
// The sidecars are built with release-env.mjs's path remaps (G28), as tauri.conf.json's
// `build.runner` (tauri-cargo.sh) builds the app binary: one set of flags for one target/release.
//
// `SIDECARS` here, `SIDECARS` in `src-tauri/build.rs` and `externalBin` in `tauri.conf.json` name
// the same binaries and change together; `cargo xtask check` (step `sidecars`) compares them.
// `wtm-keyhelper` is not a sidecar: only debug builds use it, from `$DEV/bin` (G38).
//
// Usage: npm run build:sidecars   (from app/; `cargo` must be on PATH)
import { spawnSync } from 'node:child_process';
import { constants, copyFileSync, chmodSync, mkdirSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { releaseEnv } from './release-env.mjs';
// WP-4.5.2: the x86_64 Rosetta helper, `Contents/Helpers/jmac-rosetta.app` (bundle.macOS.files).
import { buildRosettaHelper } from './build-rosetta-helper.mjs';

const appDir = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const repo = resolve(appDir, '..');
const triple = process.env.TAURI_ENV_TARGET_TRIPLE || 'aarch64-apple-darwin';
const targetDir = process.env.CARGO_TARGET_DIR ? resolve(repo, process.env.CARGO_TARGET_DIR) : join(repo, 'target');
const outDir = join(appDir, 'src-tauri', 'binaries');

/** [cargo package, built binary name, sidecar name] */
const SIDECARS = [
  ['wintomac-stub', 'wintomac-stub', 'wintomac-stub'],
  ['wtm-dyld-exec', 'wtm-dyld-exec', 'wtm-dyld-exec']
];

/** A release build of the sidecar crates takes minutes, never an hour. */
const DEADLINE_MS = 30 * 60 * 1000;
/** Copying the canaries and reading the crates' licence files takes seconds (plus a first build of xtask). */
const RESOURCES_DEADLINE_MS = 15 * 60 * 1000;

/** Runs `cargo args` in the repository, or exits 1 naming `what`. */
function cargo(what, args, env, timeout) {
  console.error(`build-sidecars: cargo ${args.join(' ')}`);
  const r = spawnSync('cargo', args, { cwd: repo, stdio: 'inherit', timeout, env });
  if (r.error) {
    console.error(`build-sidecars: ${what}: cargo could not run: ${r.error.message}`);
    process.exit(1);
  }
  if (r.status !== 0) {
    console.error(`build-sidecars: ${what} failed (${r.signal ?? r.status})`);
    process.exit(1);
  }
}

// The canaries a shipped app builds its template with (`cargo xtask testapps`), and the notices,
// before anything is built. xtask is a dev build: it gets the plain environment, not the release
// remaps.
cargo('the bundle resources', ['xtask', 'release', '--bundle-resources'], process.env, RESOURCES_DEADLINE_MS);

// The host triple builds into target/release (shared with the app's own release build); only a
// cross build passes --target (target/<triple>/release).
const host = /^host: (\S+)$/m.exec(spawnSync('rustc', ['-vV'], { cwd: repo, encoding: 'utf8' }).stdout ?? '')?.[1];
const cross = triple !== host;
const args = ['build', '--release', '--locked'];
if (cross) args.push('--target', triple);
for (const [pkg] of SIDECARS) args.push('-p', pkg);
cargo('the sidecar build', args, releaseEnv(process.env, repo), DEADLINE_MS);

mkdirSync(outDir, { recursive: true });
for (const [, bin, sidecar] of SIDECARS) {
  const from = cross ? join(targetDir, triple, 'release', bin) : join(targetDir, 'release', bin);
  const to = join(outDir, `${sidecar}-${triple}`);
  statSync(from);
  // An APFS clone where possible (no extra disk), a copy otherwise.
  copyFileSync(from, to, constants.COPYFILE_FICLONE);
  chmodSync(to, 0o755);
  console.error(`build-sidecars: ${to} (${statSync(to).size} bytes)`);
}

// The Rosetta helper (WP-4.5.2, G5): built and signed ad hoc beside the sidecars.
try {
  buildRosettaHelper(appDir);
} catch (e) {
  console.error(e instanceof Error ? e.message : String(e));
  process.exit(1);
}
