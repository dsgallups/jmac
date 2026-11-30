# tools/m0r/r1: R1, DirectShim on Sikarugir's loader (WP-0R.1)

These are M0-R risk-week tools. Like `spikes/`, they are frozen once M0-R ends. The answer they produce is in [docs/design/m0r/r1-directshim.md](../../../docs/design/m0r/r1-directshim.md), and the outputs go under `$DEV/m0r/r1/`.

| File | Role |
|---|---|
| `env.sh` | Paths, the M0-R `wtm_lock`/`wtm_unlock` (with the boot-time fix, CC-0R1-1), the plan env (ARCHITECTURE §11.3), leak detection and the sweep |
| `mkshim.sh` | Task 1: builds `shims/d3d11tri-67e29fb3.app`, whose executable is a clonefile of Sikarugir's `lib/wine/x86_64-unix/wine`, with an `ntdll.so` symlink and the §11.2 Info.plist keys. Signs ad hoc inside-out, runs `lsregister -f`, clones the prefix and pre-warms |
| `run.sh` | Runs: `windowed [N] [frames]`, `fullscreen`, `alite`, `summary`, `accept`, `status` |
| `src/` (`r1`) | std-only Rust helper. It spawns the shim with exactly the plan env under a hard deadline and watches stdout, `lsappinfo`, the frontmost app and the wineserver. It also parses gamepolicyd logs and aggregates the verdict |
| `check.sh` | Asserting tests with no Wine and no GUI: `cargo test`, clippy, the env keys, the lock protocol, and the shim's shape and signature |
| `swift/mkicon.swift` | A copy of the spike's icon generator |

## Run order

```sh
bash tools/m0r/r1/check.sh                 # no Wine
bash tools/m0r/r1/run.sh shim              # task 1 (pre-warm holds the wine lock)
bash tools/m0r/r1/run.sh windowed 20       # tasks 2, 3 and 5: identity + linger over 20 windowed runs
R1_APPROVED_WINDOW=1 bash tools/m0r/r1/run.sh fullscreen   # only in a window the user approved
R1_APPROVED_WINDOW=1 bash tools/m0r/r1/run.sh alite        # A-lite: unlocked screen, Game Mode on + time
bash tools/m0r/r1/run.sh summary && bash tools/m0r/r1/run.sh accept
```

## Safety

Every run follows the same sequence:

1. Check that at least 20 % of memory is free.
2. Take `$DEV/wine.lock`. A fullscreen run takes `$DEV/gui.lock` first. While another team's Wine tree is still alive, the lock is released again and the run waits.
3. Spawn under a 60 s hard deadline. On timeout, the whole process group is killed, then `wineserver -k`.
4. Run the sweep, which only touches R1's prefix and bundle.
5. Run a leak check.

Fullscreen and A-lite refuse to start without `R1_APPROVED_WINDOW=1`, and refuse while the screen is locked. Nothing here logs in anywhere or opens a DMG.
