# Interface: `wtm-launchspec` (the stub ↔ exporter/CLI exec spec)

- **Owner:** Team Export, WP-3.8 (M3). The stub that reads it is WP-5.2's, the exporter that writes `launch.toml` WP-5.1's, and `export-prepare` (which emits the spec) WP-5.5's.
- **Status:** v1 defined by WP-3.8. Version 1 freezes at the **first release**: from then on any change to what a version contains is a new version (`LAUNCHSPEC_VERSION`), and `OLDEST_EMITTED` only moves up when no shipped stub reads the version it drops (ARCHITECTURE §15.5, §24 "Versioned seams").
- **Rule:** std only at run time (ARCHITECTURE §3.2; `cargo xtask check` enforces it). `src/reader.rs` is self-contained (std only, nothing else from the crate) because it is archived per shipped stub.
- **Tests:** `cargo nextest run -p wtm-launchspec` (T0). The compatibility harness is `tests/launchspec_compat.rs` (`-E 'test(launchspec_compat_)'`), which `cargo xtask release` runs first.

## Surface

| Item | What it is |
|---|---|
| `reader::{LaunchToml, Target::{Linked, Frozen}, Linked{game_id, cli, data_root}, ExecSpec{exe, args, cwd, env, launch, wineserver, log_dir}, LaunchMode::{Exec, Spawn}}` | The data. `env` is the complete environment in order (§7.3). `args` are after `argv[0]` (= `exe`). |
| `read_launch_toml(&str)`, `read_emitted(&str, reads) -> StubAction::{Exec, ReExport, UpdateWintomac, Repair}` | What a stub reads. Strict: unknown keys or tables, duplicates, wrong types and missing keys are a `ReadError { line, message }`. |
| `ExecSpec::expanded(bundle, home)`, `validate()`, `expand()` | Replaces `${BUNDLE}` and `${HOME}` (nothing else is expanded), then checks: absolute `exe`/`cwd`/`wineserver`/`log_dir`, no NUL, env keys non-empty without `=`, unique, and no `DYLD_*` for an `exe` under `/bin`, `/sbin`, `/usr` (not `/usr/local`) or `/System` (SIP strips them, §7.3). |
| `STUB_READS` (`[1]`), `READS_ENV` (`WINTOMAC_STUB_READS`), `reads_env_value` | The current stub's readable versions and how it tells `export-prepare`. |
| `probe(text, reads, bundle, home)` | What a stub would do, as flat `key=value` pairs (`action`, `exe`, `arg[i]`, `cwd`, `env.<K>`, `launch`, `wineserver`, `log_dir` / `message`): the harness compares archived stubs with it. |
| `writer::{render_launch_toml, render_exec(spec, version), render_no_spec(skew, reads), emit(spec, reads) -> Emitted{version, skew, text}, quote}` | What the exporter and `export-prepare` write. |
| `LAUNCHSPEC_VERSION`, `OLDEST_EMITTED`, `cli_emits()`, `LAUNCH_TOML_VERSION`, `DEFAULT_STUB_READS` | The version constants (all `1` today). |
| `negotiate(reads, emits) -> Result<u32, Skew::{StubTooOld, CliTooOld}>`, `Skew::{key, message}`, `parse_reads`, `stub_reads_from(Option<&str>)` | §15.5: the highest common version; without one, `CliTooOld` when the stub reads something newer than the CLI emits, else `StubTooOld` ("Re-export this game in wintomac"). An unset or empty `WINTOMAC_STUB_READS` means `[1]`. |

## The files

`Resources/launch.toml` (written by the exporter next to the stub it copies in):

```toml
launchspec_version = 1          # this file's schema
stub_reads = [1]                # what the bundled stub reads
kind = "linked"                 # or "frozen"

[linked]                        # kind = "linked"
game_id = "steam:588430"
cli = "/Users/u/Library/Application Support/wintomac/bin/wintomac-cli"
# data_root = "…"               # only for a non-production root (passed as WINTOMAC_HOME)

# kind = "frozen": an [exec] and [exec.env] table, as below
```

The emitted spec (`export-prepare --emit <path>`, for a stub that sent `WINTOMAC_STUB_READS`):

```toml
launchspec_version = 1

[exec]
exe = "${BUNDLE}/Contents/MacOS/wine"
args = ["S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"]
cwd = "/…/steamapps/common/Fallout Shelter"
launch = "exec"                 # or "spawn" (recipe export.launch, §15.6 step 4)
wineserver = "/…/bin/wineserver"   # optional: a stale server for WINEPREFIX is killed first
log_dir = "${HOME}/Library/Application Support/wintomac-exports/<bundle-id>/logs"   # optional

[exec.env]
"WINEPREFIX" = "/…/pfx"
```

**The envelope (frozen for every version).** When the two sides share no version, `export-prepare` writes version 0 instead, and every stub of every version understands it (and ignores any other key in it):

```toml
launchspec_version = 0
skew = "stub_too_old"           # "Re-export this game in wintomac"; "cli_too_old": "Update wintomac"
message = "…"
stub_reads = [1]
cli_emits = [2, 3]
```

Grammar: a strict subset of TOML 1.0 (comments; `[table]`/`[a.b]` headers; bare or basic-string keys; basic strings with the TOML escapes, non-negative integers, booleans, arrays which may span lines). Every rendered file is valid TOML (checked with the `toml` crate, property-tested).

## Invariants

| Invariant | Test |
|---|---|
| Every archived stub reads what the current CLI emits, for any well-formed spec, at the negotiated version | `launchspec_compat_archived_stubs_read_what_the_cli_emits_now`, `launchspec_compat_any_spec_reaches_every_stub_intact` (property) |
| Every archived stub shows "Re-export" once the CLI stops emitting what it reads | `launchspec_compat_a_stub_below_the_oldest_version_says_reexport` |
| The current reader reads every archived `launch.toml` | `launchspec_compat_the_current_reader_reads_every_archived_launch_toml` |
| Every archive directory is registered in the harness | `launchspec_compat_every_archived_stub_is_registered` |
| The writer's `launch.toml` equals the golden files that archiving copies (`WTM_BLESS=1` rewrites them) | `launchspec_compat_the_current_writer_matches_its_golden_launch_files` |
| Negotiation picks the highest common version and names the side that is too old | `launchspec_compat_negotiation_*` (unit and property) |
| The shipping reader is archived | `cargo xtask release` preflight (`release_refuses_a_stub_reader_that_is_not_archived`) |

## Archive

`tests/fixtures/stubs/<ver>/{reader.rs, launch-linked.toml, launch-frozen.toml}`, one per shipped stub (see that directory's README). `0.1.0` is the seed archived by WP-3.8 before any stub shipped; it may be re-archived (`cargo xtask release --archive-stub --force`) until 0.1.0 first ships.

## Deviations and open points

- **How the stub's versions reach `export-prepare`:** the environment variable `WINTOMAC_STUB_READS`, because the clap tree is frozen (contract-changes "WP-3.8" item 4 offers Core a `--stub-reads` flag instead; the library takes either).
- `launch.toml` gains `cli` and `data_root` in `[linked]`, which ARCHITECTURE §15.2 sketches as `Linked{game_id}` only: the stub needs to know which CLI to run (contract-changes "WP-3.8" item 5).
