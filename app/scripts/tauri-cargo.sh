#!/bin/sh
# tauri.conf.json's `build.runner`: Tauri runs `<runner> build … --release` (or `run …` for
# `tauri dev`) in app/src-tauri instead of `cargo`. A release-profile build gets the path remaps
# of release-env.mjs (G28: no build-machine path, and so no account name, in the shipped binaries);
# every other build is plain cargo. Either way this script `exec`s cargo, so Tauri's signals and
# its kill of `cargo run` in `tauri dev` reach cargo itself.
release=0
expect_profile=0
for a in "$@"; do
  if [ "$expect_profile" = 1 ]; then
    case "$a" in release*) release=1 ;; esac
    expect_profile=0
    continue
  fi
  case "$a" in
    --release | -r) release=1 ;;
    --profile) expect_profile=1 ;;
    --profile=release*) release=1 ;;
    --) break ;;
  esac
done
if [ "$release" = 1 ]; then
  here=$(dirname "$0")
  flags=$(node "$here/release-env.mjs" --encoded-rustflags) || {
    echo "tauri-cargo.sh: could not compute the release path remaps" >&2
    exit 1
  }
  # A release build without the remaps would ship the builder's home folder in every binary:
  # stop rather than build one (empty output means release-env.mjs did not run as a program).
  case "$flags" in
    *--remap-path-prefix=*) ;;
    *)
      echo "tauri-cargo.sh: $here/release-env.mjs --encoded-rustflags printed no --remap-path-prefix flags; refusing a release build without the path remaps (G28)" >&2
      exit 1
      ;;
  esac
  CARGO_ENCODED_RUSTFLAGS=$flags
  export CARGO_ENCODED_RUSTFLAGS
  unset RUSTFLAGS
fi
exec cargo "$@"
