# wtm-fetch

- **Owner:** Team Store, WP-1.1 (M1).
- **Status:** written by WP-1.1; frozen at the M1 merge. WP-4.10 (M4) added "A full disk". Changing a promise below is a contract change (`../contract-changes.md`).
- **Crate rules:** `wtm-fetch -> wtm-model, wtm-store` (ARCHITECTURE §3.2); it never reads catalog files, it takes the model's `Catalog`. Async (tokio) for downloads; extraction and hashing run in `spawn_blocking`.

## The surface

| Item | What it guarantees |
|---|---|
| `spec::InstallSpec` | One downloadable catalog artifact: its `ArtifactRef`, `ArchiveSpec`, `Provenance`, `unix_arch`, `entry`, `onboarding`, `user_fetched`, `min_macos`, `catalog_rev`, and the step-6 checks: `required` (runtime layout paths, requirement subpaths in a provider, renderer strategy/PE-flavour/ICD/`{root}` env paths, link targets, component entries) and `macho` (the loader, `ntdll.so` and `wineserver` of a runtime; a component's Mach-O `entry`). `InstallSpec::all(&Catalog)` / `from_catalog(&Catalog, id)`. `estimate()` = archive + 1.2 × unpacked; `limits()` = 1.5 × unpacked. `installed_by_import()`: the onboarding set and the components. |
| `spec::requires(&Catalog)`, `spec::pins(&Catalog)` | The runtime → provider map and the `(id, sha256)` pins, for `Store::referents`/`gc`. |
| `download::Fetcher::fetch(&ArchiveSpec, &Paths, cancel, progress)` → `Fetched` | §8.1 steps 2–3 (below). `FetchOptions`: attempts per URL (4), backoff (1 s doubling, 30 s cap), connect (30 s) and read (60 s) timeouts. |
| `archive::scan(Source, cancel)` → `ScanReport` | Step 4, the pre-scan (below). Nothing is written. |
| `archive::extract(Source, dest, cancel, progress)` → `TreeManifest` | Step 5 (below); the manifest reuses the hashes taken while writing. |
| `install::Installer::install(InstallRequest, &JobCx)` → `InstallOutcome` | The install transaction, steps 1–8 (below). `InstallRequest { spec, refetch, adopt: Option<&Path>, journal: Option<&JournalJob> }`; `InstallOutcome { installed, fetched, already_installed, repaired }`. |
| `install::PrepareHook` | Step 8: `name()`, `applies(&InstalledArtifact)`, `async prepare(&InstalledArtifact, &JobCx)`. Registered with `Installer::with_hook`. Runs after a fresh commit **and** when the build was already installed (by `install` or `import-local`), so it must be idempotent (WP-1.2's `ensure_template`). It runs while the install holds the artifact's lock, so the tree cannot be uninstalled under it; a hook must not take that lock itself. A failure is `FetchError::Prepare` (the artifact stays installed; a rerun retries the hook only). |
| `import::import_local(&Installer, &[InstallSpec], dir, &JobCx)` → `ImportReport` | `artifacts import-local` (below). |
| `macho::arches`, `macho::file_arches` | Thin and fat Mach-O headers → `CpuArch`es; `None` for anything else. |
| `FAILPOINTS`, `failpoints` (feature `failpoints`) | The failpoint names (one after each install step, two inside a download, three inside a commit) and `fail`'s `cfg`/`cfg_callback`/`remove`/`FailScenario` for the T2 tests. |
| `DROP_AFTER_BYTES` (`fetch::drop_after_bytes`, feature `failpoints`; WP-3.6, contract-changes "Core: int/m3 before wave B" item 4) | The dropped-connection point (MILESTONES' `fetch_drop_after_bytes`). Configured with a byte count (`cfg(DROP_AFTER_BYTES, "1*return(1048576)")`), it ends one attempt's response body after exactly that many bytes of the attempt, as a dropped connection does: the bytes stay in the `.part`, the attempt takes the retry path (`Network`, "connection dropped after N bytes (fetch::drop_after_bytes)"), and the next attempt resumes with `Range`/`If-Range`. Read once per attempt, so `N*return(B)` drops the first N attempts. Unconfigured or a plain `return`: nothing. It never raises `Injected`, so it is not in `FAILPOINTS` (whose `store_install` loop expects that error). `failpoints::drops_fired()` counts the attempts it ended in this process, so a case can assert it fired (a resumed download looks like one that never dropped). Tests: `download::tests::drop_after_bytes::*` (`--features failpoints`); against a real upstream, `wtm-it`'s `onboard_resumes_after_a_failpoint_at_each_step_and_a_dropped_connection`. |
| `testserver` (tests, and feature `failpoints`) | A loopback HTTP/1.1 server with ranges, `If-Range`, forced statuses and mid-body drops, and `tar_gz(…)` fixtures. |
| `FetchError` | `Store`, `Io`, `Network`, `Status`, `Size`, `Digest`, `AllUrlsFailed`, `Hostile`, `Archive`, `Layout`, `Arch`, `UnknownArtifact`, `Prepare`, `Cancelled`, `Injected`. `From<FetchError> for CoreError`: ENOSPC/`NoSpace` → `NoSpace`; network and status failures → `Network`; size/digest, hostile or undecodable archives, layout and arch → `Integrity`; `Prepare` → the hook's own error; `Cancelled` → `CoreError::cancelled()`. |

## Download (§8.1 steps 2–3)

- `downloads/<sha256>.part` plus `<sha256>.part.json` (URL, ETag, Last-Modified). A resumed request carries `Range: bytes=<len>-` and `If-Range: <ETag>` (a weak ETag is not used; Last-Modified is the fallback). A part without a validator is never resumed blindly.
- `206` with a matching `Content-Range` appends; `200` restarts from zero (the resource changed); `416` with the full size on disk is complete.
- The sha256 is computed while streaming (a resumed part's prefix is hashed once). A body longer than the pinned size is cut off at once.
- URLs in catalog order (upstream, then mirrors). Connection errors, timeouts, dropped bodies, `408`, `429` and `5xx` retry the same URL with backoff; other statuses move to the next URL at once. On a size or sha256 mismatch the part is deleted and the next URL is tried. Every URL failing is `AllUrlsFailed` naming each failure.
- Verified, the part is renamed to `downloads/<sha256>.archive` (kept: the reinstall cache).

## Pre-scan and extraction (§8.1 steps 4–5)

- **Refused:** absolute paths; `..`; names that are not UTF-8 or hold a tab, newline, CR, NUL or backslash; the reserved top-level names; symlinks with an absolute target or one that resolves outside the root, checked lexically from the link's directory as each entry arrives and again, once every entry is known, the way the kernel resolves it on disk (through the archive's other links, so `l1 -> .` plus `l2 -> l1/..` is refused), and link loops (more than 32 hops); names compared as the extraction volume compares them (APFS is case- and normalization-insensitive, so `d1 -> .` plus `L -> D1/..` is refused too): every name is keyed by its ASCII case fold, so two entries whose names differ only in letter case are duplicates, and a symlink whose name or target is not ASCII is refused (the fold is exact only for ASCII; every pinned archive's names are ASCII, checked 2026-11-03); hard links to anything but an earlier regular file; an entry under a symlink or a file (a write through a link); a file or link over a directory that an earlier entry implied; device files, FIFOs, sparse and unknown tar types, encrypted zip entries; setuid/setgid bits (zip: read from the raw attributes, which `zip` would otherwise clear); duplicate paths (repeated directories are fine); a sum of regular-file sizes above 1.5 × `unpacked_size`; more than 1,000,000 entries.
- **Extraction** applies the same checks again while writing (the whole-archive link check before it returns the manifest), creates files with `O_EXCL`, never follows a symlink, creates missing parents as real directories, masks modes to `0755` (directories and anything with an execute bit) / `0644`, enforces each entry's declared size, never runs anything, and returns the manifest. A `file` artifact is copied under its `entry` name (else its URL's last segment), executable when it has a `unix_arch`.
- Formats: `tar.xz` (multi-stream), `tar.gz` (multi-member), `tar.zst`, `tar`, `zip` (stored/deflate), `file`.

## The install transaction (§8.1)

| Step | Action | Failpoint | A crash leaves |
|---|---|---|---|
| 1 reserve | the artifact's `flock` (30 min wait), held until step 8 ends; an installed intact build skips to step 8; a broken one is repaired (modes) or removed; space preflight | `install::reserve` | nothing |
| 2 fetch | download (or clone the `adopt` file into `downloads/`), unless the archive is kept; `--refetch` discards the kept archive first | `install::fetch`, `fetch::chunk_written`, `fetch::before_rename` | a resumable `.part` |
| 3 verify | size and sha256 of `downloads/<sha256>.archive`; a mismatch deletes it (the next install fetches again) | `install::verify` | `.archive` |
| 4 pre-scan | `archive::scan` | `install::prescan` | `.archive` |
| 5 extract | into `staging/<ulid>/tree` | `install::extract` | staging (wiped at start) |
| 6 post-verify | `required` paths exist, `macho` arches match, `tree.sha256` written | `install::post_verify` | staging |
| 7 commit | `Store::commit` | `store::commit::before_rename`, `store::commit::renamed`, `store::commit::read_only`, `install::commit` | a complete artifact (or staging, or an unmarked tree, wiped at start) |
| 8 prepare | the registered `PrepareHook`s | `install::prepare` | an artifact without its prepared state; the next install reruns step 8 |

With a journal row, steps 1–7 are recorded as they complete. A refetch of an intact build verifies the new archive and keeps the tree (`already_installed = true`, `fetched > 0`). Store, file and journal work runs in `spawn_blocking`; a download buffers 1 MiB of chunks per write.

## A full disk (§5 "ENOSPC mid-job", WP-4.10)

- **Before writing.** Step 1's preflight (`Store::preflight`, the data root's volume) refuses with `NoSpace { required: estimate + 5 GB reserve, available }` before anything is written. Before refusing it evicts kept archives that no current pin needs (`Store::evict_archives`, wtm-store), so a full `downloads/` of old builds never blocks an install. Eviction runs only once the root's pins are registered (the core's `storage::register_pins`; until Core calls it when it opens a store, contract-changes "M4: WP-4.10" R1, only after a `storage purge archives`), never touches a pinned archive (so never one a pinned install's or onboarding's estimate counted on), and stops when deleting an archive frees nothing (an `import-local` clone).
- **Mid-step.** ENOSPC while a `.part` is written (step 2) or a file is extracted (step 5) is `FetchError::Io` with ENOSPC, `is_disk_full()`, so `CoreError::NoSpace` ("The disk is full. Free some space, then resume.") and the job manager makes the job `Interrupted`, resumable. It is never retried as a network failure.
  - **Step 2:** the bytes that fit stay in the `.part` with its validator, and the Resume continues after them with `Range`/`If-Range`; nothing is fetched twice.
  - **Step 5:** the staging directory goes with the failed step (a crash leaves it to the startup cleanup), nothing is committed, and the verified archive is kept, so the Resume extracts again without a download.
- **Tests** inject the full disk with a test-only byte budget on the crate's file writes (`full_disk`, compiled only in this crate's unit tests): `enospc_part_write_interrupts_and_resumes`, `enospc_extraction_interrupts_and_resumes`, `enospc_errors_are_a_full_disk_wherever_they_come_from`. On a real 2 GB APFS image: `wtm-it` `store_nospace_on_small_volume` (the orchestrator's Wine queue, Q1).

## import-local

- Walks the directory (links not followed, depth ≤ 16). Only files whose size equals some catalog archive's size are hashed (on up to 6 threads); everything else counts as `unknown` unread.
- Each matching archive is cloned into `downloads/` (an APFS clone, no extra space) and installed through steps 3–8, three at a time. **Installed:** the onboarding set (§8.3) and the components. **Kept only** (counted as skipped): runtimes and renderers the catalog installs on demand (dappermint, the native DXVK repack) and experimental user-fetched archives, so a later `artifacts install <id>` needs no network. An archive whose build is already installed (any kind) goes through `Installer::install`, which skips to step 8, so the hooks run again (a crash between steps 7 and 8 is repaired by the next import); it counts as skipped.
- One failing artifact does not stop the others; the import then fails naming every failure. Measured on 2026-11-02 against `$DEV/downloads` with a debug build: 10 installed, 8 kept, 730 unknown, 55 s.

## Invariants other teams may rely on

| Invariant | Test |
|---|---|
| Hostile tar and zip entries are refused before anything is written | `hostile_tar_entries_are_refused`, `hostile_zip_entries_are_refused`, `an_expansion_bomb_is_refused_before_anything_is_written`, `a_hostile_archive_is_refused_even_with_a_matching_pin` |
| Every real catalog archive in `$DEV/downloads` passes the pre-scan (opt-in) | `tests/dev_archives.rs` (`--run-ignored only`): all 18 catalog archives, 2026-11-02 |
| Modes are masked, links kept, the manifest matches the tree | `every_tar_format_extracts_with_masked_modes_and_a_matching_manifest`, `zip_and_single_file_artifacts_extract` |
| Downloads resume with `Range`/`If-Range`, restart on a changed resource, fail over in order | `a_dropped_connection_resumes_with_range_and_if_range`, `a_part_left_by_a_crash_resumes_and_a_changed_resource_restarts`, `mirrors_are_tried_in_order`, `every_url_failing_is_an_error_naming_each` |
| Steps 1–8 run once, a rerun only step 8; repair is offline from the kept archive | `a_fresh_install_runs_all_eight_steps_and_a_rerun_only_step_8`, `a_broken_tree_is_repaired_from_the_kept_archive` |
| `import-local` reruns step 8 for installed builds; step 8 runs under the artifact lock | `import_local_adopts_by_sha256`, `an_import_repairs_a_missing_step_8_of_an_installed_build`, `step_8_runs_under_the_artifact_lock` |
| Links that escape through other links (also through a different-case alias of a link, or a non-ASCII name), loops, and entries over implied directories are refused | `chained_links_that_escape_on_disk_are_refused`, `an_entry_over_an_implied_directory_is_refused`, `physical_resolution_follows_links_through_the_tree` |
| ENOSPC writing a `.part` or extracting is `NoSpace` (the job is `Interrupted`), and the Resume continues from what was kept (WP-4.10) | `enospc_part_write_interrupts_and_resumes`, `enospc_extraction_interrupts_and_resumes`, `enospc_errors_are_a_full_disk_wherever_they_come_from`; on a real volume `wtm-it` `store_nospace_on_small_volume` |
| Every injected failure and every crash point recovers (T2) | `wtm-it` `store_every_injected_failure_cleans_up_and_the_rerun_succeeds`, `store_every_crash_point_is_recovered_on_restart` |
