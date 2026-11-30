#!/usr/bin/env node
// The environment of a release-profile cargo build (G28): rustc's `--remap-path-prefix` for every
// build-machine path that panic locations and `include!`d files would otherwise bake into the
// shipped binaries (about 785 copies of the builder's home folder, and with it the account name:
// `~/.cargo/registry/src/…`, the toolchain's `lib/rustlib/src/rust/…`, the checkout and its
// `target/…/out`). The profile's `trim-paths` would do this, but it is not stable on the pinned
// toolchain (rust-toolchain.toml, 1.99), so the flags go through `CARGO_ENCODED_RUSTFLAGS`, and
// only release builds get them: debug builds and tests keep their real paths.
//
// Two release builds use it, with the same flags (so they share one `target/release`):
// - `build-sidecars.mjs`, for the sidecars;
// - `tauri-cargo.sh`, tauri.conf.json's `build.runner`, for the app binary itself, so a plain
//   `npm --prefix app run tauri build` is remapped as well as `cargo xtask release`.
// `cargo xtask release` then refuses a staged bundle whose Mach-O files still hold `$HOME`.
//
// Usage as a program: `node release-env.mjs --encoded-rustflags` prints the value of
// `CARGO_ENCODED_RUSTFLAGS` for a release build (the flags already set, then the remaps).
import { spawnSync } from 'node:child_process';
import { realpathSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

/** `CARGO_ENCODED_RUSTFLAGS`' separator. */
const SEP = '\x1f';

/** `p` and, when it differs, its real path (cargo passes paths as it found them). */
function variants(p) {
  const out = [p];
  try {
    const real = realpathSync(p);
    if (real !== p) out.push(real);
  } catch {
    // A path that does not exist needs no remap of its real path.
  }
  return out;
}

/** `rustc` (the pinned toolchain: rustup reads rust-toolchain.toml from `cwd`) `args`, trimmed. */
function rustc(args, cwd) {
  const r = spawnSync(process.env.RUSTC || 'rustc', args, { cwd, encoding: 'utf8', timeout: 60_000 });
  if (r.error || r.status !== 0) {
    throw new Error(`release-env: rustc ${args.join(' ')} failed: ${r.error?.message ?? r.stderr}`);
  }
  return r.stdout.trim();
}

/**
 * The `--remap-path-prefix` flags, most general first: rustc applies the last one that matches.
 * `home` → `~` catches whatever the others miss; the cargo registry and git checkouts become
 * `<registry>/<crate>-<version>/…`, the toolchain's sources `/rustc/<commit>/…` (what a toolchain
 * without rust-src shows), the checkout `.` and the target directory `target`, as Cargo's
 * `trim-paths` would map them.
 */
export function remapFlags({ home, cargoHome, sysroot, commit, root, targetDir }) {
  const pairs = [];
  const add = (from, to) => {
    if (!from || from === '/') return;
    for (const v of variants(from)) pairs.push([v, to]);
  };
  add(home, '~');
  add(join(cargoHome, 'registry', 'src'), '');
  add(join(cargoHome, 'git', 'checkouts'), '');
  if (sysroot && commit) add(join(sysroot, 'lib', 'rustlib', 'src', 'rust'), `/rustc/${commit}`);
  add(root, '.');
  add(targetDir, 'target');
  return pairs.map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
}

/** The flags `env` already sets, as cargo reads them (`CARGO_ENCODED_RUSTFLAGS` over `RUSTFLAGS`). */
function existingFlags(env) {
  if (env.CARGO_ENCODED_RUSTFLAGS !== undefined) {
    return env.CARGO_ENCODED_RUSTFLAGS.split(SEP).filter((f) => f !== '');
  }
  return (env.RUSTFLAGS ?? '').split(/\s+/).filter((f) => f !== '');
}

/**
 * The value of `CARGO_ENCODED_RUSTFLAGS` for a release build that cargo runs in `cwd`: the flags
 * `env` sets, then the remaps that are not among them yet.
 */
export function encodedRustflags(env = process.env, cwd = process.cwd()) {
  const home = env.HOME ?? '';
  const cargoHome = env.CARGO_HOME ? resolve(cwd, env.CARGO_HOME) : join(home, '.cargo');
  const targetDir = env.CARGO_TARGET_DIR ? resolve(cwd, env.CARGO_TARGET_DIR) : join(repo, 'target');
  const sysroot = rustc(['--print', 'sysroot'], cwd);
  const commit = /^commit-hash: ([0-9a-f]{7,})$/m.exec(rustc(['-vV'], cwd))?.[1];
  const flags = existingFlags(env);
  for (const f of remapFlags({ home, cargoHome, sysroot, commit, root: repo, targetDir })) {
    if (!flags.includes(f)) flags.push(f);
  }
  return flags.join(SEP);
}

/** `env` for a release cargo build run in `cwd`. */
export function releaseEnv(env = process.env, cwd = process.cwd()) {
  const out = { ...env, CARGO_ENCODED_RUSTFLAGS: encodedRustflags(env, cwd) };
  delete out.RUSTFLAGS;
  return out;
}

/**
 * Whether this file is the program node runs, not a module another script imports. Node runs a
 * symlinked script from its real path (`import.meta.url`) while `argv[1]` keeps the path it was
 * given, so both sides are compared as real paths: a plain comparison would treat a symlinked
 * call as an import and print nothing, and tauri-cargo.sh would build a release without remaps.
 */
function isMain() {
  if (!process.argv[1]) return false;
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isMain()) {
  if (process.argv.length !== 3 || process.argv[2] !== '--encoded-rustflags') {
    console.error('usage: node release-env.mjs --encoded-rustflags');
    process.exit(2);
  }
  try {
    process.stdout.write(encodedRustflags());
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
}
