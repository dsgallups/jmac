# Interface: `wtm-it` (harness)

- **Owner:** Team Quality (WP-0.4 owns `Cargo.toml` and `src/**`; each domain WP owns its `tests/<domain>_*.rs`). WP-1.7 implements `cargo xtask it` on top of it.
- **Status:** frozen by WP-0.4 at M0.
- **Features** (pre-declared by M0): `wine-it` (T3), `fullscreen` (T3f, implies `wine-it`), `network` (T3n, implies `wine-it`), `failpoints` (T2).

## Writing a Wine case

```rust
use wtm_it::{CaseError, CaseOptions, WineCase};

#[tokio::test]
#[cfg(feature = "wine-it")]
async fn runtime_hello64_runs() {
    let mut case = match WineCase::start("runtime_hello64", CaseOptions::default()) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why), // fails unless WTM_IT_ALLOW_SKIP=1
        Err(e) => panic!("{e}"),
    };
    // … rt: InstalledRuntime and prefix: InstalledPrefix (e.g. a DevArtifacts clone under case.dir()) …
    let session = wtm_testkit::fixtures::current_session().unwrap();
    // Shares the case's Wine lock (a plain `DirectWineExec::new(..)` with the default
    // `LockPolicy::FromEnv` shares it too under `WineCase::start`).
    // Linked to the case: finish() also ends and sweeps the prefixes it registers and the pids
    // it spawns, even if drain() is never reached.
    let exec = case.direct_exec(rt.clone(), session.clone());
    let handle = exec.register(prefix.clone()).unwrap();
    // … run_tool / spawn …
    exec.drain().await.expect("no leak");
    // A product CLI child re-enters the case's lock instead of waiting for it:
    // Command::new(wintomac).envs(case.lock_env())…
    case.wine_prefix(&prefix, &rt, &session); // finish() runs `wineserver -k` in it, then sweeps it
    case.sweep_runtime(rt.root.as_path());
    case.finish().expect("no leaked Wine process");
}
```

## Guarantees

| Rule (ARCHITECTURE §19) | How | Test |
|---|---|---|
| Free memory ≥ 20 % before each case | `WineCase::start` returns `CaseError::Skip` below `CaseOptions::min_free_percent` | `low_memory_and_locked_screens_skip` |
| A skip never passes silently | `wtm_it::skipped(why)` panics (the test fails) unless `WTM_IT_ALLOW_SKIP=1`; a gate such as `cargo xtask it -- -E 'test(prefix_)'` therefore never goes green having run nothing (low memory, test app not built) | `a_skip_fails_unless_allowed` |
| A free lock is not a quiet machine (R27) | after taking `wine.lock` fresh, the case waits up to `CaseOptions::quiet_wait` (30 s) for no Wine process under the lock's directory; otherwise it gives both locks back and fails `CaseError::Lock` (a nextest timeout kills a case but not its Wine tree, which lives in its own process groups, and the next case reclaims the dead owner's lock) | `a_reclaimed_lock_beside_live_wine_processes_is_refused` |
| One Wine process tree per machine | every case takes `$DEV/wine.lock` (or `$WINTOMAC_DEV_WINE_LOCK`), re-entrant under `with-lock`; the nextest `wine` profile's test group has `max-threads = 1`; two cases on two threads of one binary run one after the other | `case_takes_the_wine_lock_and_releases_it_after_a_clean_sweep` |
| What the case runs shares the case's lock (no deadlock on itself) | the case is the lock's *shareable* holder (`locks::acquire_shareable`); `DirectWineExec` takes its lock with `locks::acquire_or_join`, so with `FromEnv`, `lock_policy()` or `direct_exec()` it re-enters the case's lock in-process; child processes re-enter through `lock_env()` (`WINTOMAC_DEV_WINE_LOCK` + `…_HELD`) | `a_case_and_its_direct_exec_share_the_wine_lock`; `default_policy_exec_and_cli_child_share_the_case_lock_under_the_env_lock` (the default `FromEnv` path and a CLI child, in a child process with the preamble's variable set and a 90 s deadline) |
| Fullscreen only in an attended-lite window, under `$DEV/gui.lock` | `fullscreen: true` needs `host::attended_lite_ready()` (else `Skip`), then takes `gui.lock` | `low_memory_and_locked_screens_skip` |
| `focus=` recorded | `WineCase::focus()` (probed at start; `probe_focus(target)` after a hand-off) | `case_takes_…` |
| After each case: `wineserver -k` + sweep; any leak fails the case | `finish()` runs `wineserver -k` (15 s deadline, env from `PrefixEnv`) in every prefix registered with `wine_prefix()` or by a `direct_exec()` (its `register`/`attach`; its spawned pids join the sweep too), then `LeakSweep::assert_clean`; leaks are killed and returned as `CaseError::Leak`; a `-k` that hangs fails the case (`CaseError::Sweep`) | `finish_ends_the_wineservers_of_registered_prefixes`, `a_leaking_case_fails_and_its_leak_is_killed` |
| Locks released only after the sweep passes | released when the sweep is clean or every leaked process is confirmed gone after SIGKILL; otherwise kept (`LockGuard::keep`) and reported as `CaseError::Unkillable`; also kept (`CaseError::Sweep`) when a `DirectWineExec` that joined the case's lock kept it because its own processes outlived SIGKILL; they turn stale when the test process exits, and the next case's quiet check refuses to run beside the survivors | `a_leaking_case_…`; `a_joined_keep_makes_the_case_keep_its_locks`; `finish_covers_what_a_direct_exec_registered_and_spawned`; `locks::tests::lock_kept_guard_stays_held_until_its_process_is_gone` |
| A panicking case leaves nothing | `Drop` runs the same `wineserver -k`, kills what the sweep finds, and keeps the locks if anything survived | — |
| Per-case data under `$DEV/it/<run>/<case>` | `$WTM_IT_RUN` names the run (else `<secs>-<pid>`); removed after a clean finish unless `WTM_IT_KEEP` | `case_takes_…` |

Inside one process a case shares its Wine lock with every `DirectWineExec` of that process (the join is per process, as `…_HELD` is per process tree), so cases run one per process (nextest, as `cargo xtask it` does) or one at a time.

`wtm_it::expectations()` loads `tests/wine/expectations.toml` (the canary matrix; `runnable(fullscreen)` gives the cases to run), and `wtm_it::testapp(name)` resolves `testapps/bin/<name>` (a `Skip`, which fails the test through `skipped()`, when it is not built: run `cargo xtask testapps` first).
