# Interface: `wtm-shim` (per-game shim writer)

- **Owner:** Team Platform, WP-1.4 (M1). WP-5.4 replaces the icon composite (§15.3); WP-9.1 adds the Developer ID signature (§20).
- **Status:** frozen with WP-1.4 at M1. Changing what this file promises is a contract change (`../contract-changes.md`).
- **Consumers:** the core `sessions` service (the single composer, §3.2) and, for the "Steam (Windows)" shim, whatever starts the Steam client through it. The supervisor never calls it.
- **Tests:** `cargo nextest run -p wtm-shim` (fake runtime: a re-signed `/usr/bin/true` as the loader, read-only like a store tree; a recording `Registrar` fake for the order of `remove`; `launchservices_names_the_shim_by_its_title` on the real LaunchServices, which registers three shims and reads the name Finder, the Dock and Cmd+Tab show; `launchservices_renames_a_schema_1_shim_rebuilt_in_place`, the upgrade on the real LaunchServices (a registered schema 1 bundle shows its file name, and after `ensure` the same path shows the title); `a_schema_1_shim_is_rebuilt_in_place_with_the_localized_name` for the upgrade; `removal_unregisters_a_deleted_shim_under_dev` on the real LaunchServices, which registers a shim under `$DEV/it`, deletes its case directory, finds it with `stale_registrations` and has `remove` unregister it, no Wine or GPU; an attempt where LaunchServices dropped the deleted bundle by itself is redone with a fresh shim, up to 5 times, then reported inconclusive); `cargo nextest run -p wtm-it --features wine-it -E 'test(shim_)'` on the real Sikarugir tree (and the 32-bit identity case on Gcenx 11.21 and winecx-gptk 4.8.1).

## Bundle (ARCHITECTURE §11.2)

```text
<root>/<slug>-<rt8>.app/Contents/
  Info.plist          CFBundleIdentifier <namespace>.<slug> (namespace io.github.dsgallups.wintomac.lib)
                      CFBundleName <title>, CFBundleDisplayName <slug>-<rt8> (the file name),
                      LSHasLocalizedDisplayName, CFBundleDevelopmentRegion en,
                      CFBundleExecutable <slug>, CFBundleIconFile AppIcon,
                      CFBundlePackageType APPL, LSMinimumSystemVersion 15.0, NSHighResolutionCapable,
                      NSMicrophoneUsageDescription, NSLocalNetworkUsageDescription;
                      games also: LSApplicationCategoryType public.app-category.games, LSSupportsGameMode,
                      GCSupportsGameMode, GCSupportsControllerUserInteraction;
                      WintomacShim { Schema, Kind, Runtime, RuntimeSha256, LoaderSha256, IconSha256, Title }
  PkgInfo             APPL????
  MacOS/<slug>        APFS clone of runtime.loader, given u+w, signed ad hoc with identifier <bundle id>
  MacOS/ntdll.so      absolute symlink → runtime.ntdll
  Resources/AppIcon.icns
  Resources/en.lproj/InfoPlist.strings   CFBundleDisplayName/CFBundleName <title> (an XML property list)
<root>/.metadata_never_index
<root>/.locks/<slug>-<rt8>.lock        flock serialising writers of one shim
<root>/.<slug>-<rt8>.app.prewarmed     the cdhash the pre-warm ran against
```

`<root>` is `$DATA/shims`, passed by the caller (`wtm-shim` does not depend on `wtm-store`). `<rt8>` is the first 8 hex digits of the runtime's archive sha256.

**The name macOS shows** (schema 2, `fix/m3-shim-identity`). Finder, the Dock and the Cmd+Tab switcher show a bundle's localized display name, else its file name; `CFBundleName` is what the process checks in with (`lsappinfo`'s `LSDisplayName`). Schema 1 bundles had the title only in `Info.plist`, so the switcher showed `fallout-shelter-67e29fb3` (M3 sitting, row 37). The localized title is used only while the unlocalized `CFBundleDisplayName` equals the file name without `.app` (a user's rename wins otherwise), so that is what `Info.plist` holds. Measured on macOS 26 (LaunchServices, `NSFileManager.displayNameAtPath:`, `NSRunningApplication.localizedName`, `lsappinfo`): the localized name shows for preferred languages `de` and `ja, fr` too (the `en` fallback), and a title with quotes, `&` and `;` round-trips.

## Surface

| Item | Guarantees |
|---|---|
| `ensure(root, &ShimTarget, &InstalledRuntime, Option<&IconImage>) -> Result<Ensured, ShimError>` | `ShimWriter::new(root).ensure(…)`: the entry point of MILESTONES WP-1.4 task 5. |
| `ShimTarget::{game(slug, title), for_game(&GameView), steam_client()}` | `slug` must already be a slug (`wtm_model::slug(slug) == slug`); `steam-client` is reserved for the Steam shim; the title is trimmed, non-empty, without control characters, ≤ 255 characters. |
| `ShimWriter::{new, with_namespace, with_signing, without_registration, with_registrar, bundle_id, bundle_path, ensure, ensure_with, verify, remove, remove_game, prune, mark_prewarmed, is_prewarmed, stale_registrations}` | See "Behaviour". `with_namespace` is for tests (`io.github.dsgallups.wintomac.it`, `…test`), so no product `…lib.<slug>` id is registered by a test. |
| `is_shim_of(bundle, slug)` | Whether the bundle's name is `<slug>-<8 hex>.app`, on any runtime: the walk behind `remove_game` and `prune`, for a caller that holds a bundle path. |
| `Registrar` (`register`, `unregister`, `is_registered`), `LaunchServices` | The writer's LaunchServices seam. `LaunchServices` (the default) calls `wtm_sys::lsregister`; `with_registrar` takes another (unit tests use a recording fake to check that `remove` unregisters before it deletes); `without_registration` uses none. Added by `fix/attended-1` (additive). |
| `Registration{path, exists}`, `shim_registrations(dumped, roots)`, `registrations(roots)`, `stale_registrations(roots)` | The shim bundles LaunchServices lists under `roots`: `<root>/<name>.app`, or `<dir>/shims/<name>.app` anywhere below a root (so `$DATA`, `$DATA/shims` and `$DEV` all work as roots); roots are matched as given and resolved, through the nearest existing ancestor when a root is gone. `registrations` runs one bounded `lsregister -dump` (about 1.6 s, `wtm_sys::lsregister::dump_bundle_paths`); `stale_registrations` keeps those whose bundle directory is gone. `shim_registrations` is the pure selection. For `doctor` (contract-changes "Attended run 2 fixes" item 2) and the WP-1.5 cases' end check. Added by `fix/attended-1` (additive). |
| `Ensured{shim: ShimRef, change: Change, drift: Vec<Drift>, prewarm: Option<Prewarm>, cdhash, registered}` | `ShimRef` is the model type `PlanInputs.shim` takes. |
| `Change::{Unchanged, Created, Rebuilt(reason)}`, `Drift::{Title{bundle, wanted}, Icon}` | |
| `Prewarm{shim, launch_model: DirectShim{bundle}, program: C:\windows\system32\cmd.exe /c exit, deadline: 120 s}`, `Prewarm::{process_spec(prefix, log), argv()}` | The pre-warm hook: the core runs it through `PrefixProcesses::spawn(prewarm.process_spec(…))` (class `Tool`, ready `None`) and waits for the exit (`wtm_sys::kqueue::wait_exit`), then calls `mark_prewarmed`. A failure is a warning, never a reason to refuse a launch. |
| `ShimError` + `kind() -> ErrorKind`, `From<ShimError> for CoreError` | `InvalidTarget` → `InvalidInput`; `Runtime` (loader or ntdll missing) → `NotFound`; `Unsupported` (an entitlement or a Developer ID, §20) → `Unsupported`; `Busy` (lock wait 120 s) → `Busy`; ENOSPC → `NoSpace`; tool timeouts → `Timeout`; the rest `Internal`. |
| `icns::{encode, parse, placeholder}`, `info::{render, read, render_strings, read_strings, ShimMarker, LOCALIZED_STRINGS}` | Deterministic `.icns` (PNG entries 16–1024 px, 1x and 2x; `iconutil` reads it back), the `Info.plist` writer/reader and the localized `InfoPlist.strings` writer/reader (`render_strings`, `read_strings`, `InfoFacts::{display_name, localized}`: additive, `fix/m3-shim-identity`). |
| `ShimWriter::wants_icon(target, runtime)` | Whether `ensure` would build the bundle without an icon of its own unless the caller passes one: no bundle, a bundle `ensure` would rebuild for any reason (an older `SHIM_SCHEMA`, damage, a stale display name or strings table, a bad signature), or a kept bundle with the placeholder. It runs `ensure`'s own keep check (about 2 ms for an intact shim), so a rebuild keeps the game's icon instead of costing a second rebuild for it (since `fix/m3-shim-identity`). |

## Behaviour

`ensure` is blocking (file I/O, `codesign` and `lsregister` children with deadlines): the core calls it from `spawn_blocking`. A kept shim costs about 2 ms; a new one about 0.3 s.

1. **Keep what is intact.** An existing bundle is kept (`Change::Unchanged`, same inode, same cdhash) when its marker has the current `Schema` (2), the runtime's full sha256 and kind, its bundle id and executable match, `LSHasLocalizedDisplayName` is set and the unlocalized `CFBundleDisplayName` is the file name, `InfoPlist.strings` names the marker's title, the executable is a file, `ntdll.so` links to `runtime.ntdll`, `AppIcon.icns` exists, and the signature verifies (in-process, non-strict). A bundle that fails any of these is rebuilt at the same path (same bundle id, a new cdhash, so TCC grants are asked again once, the pre-warm runs again, LaunchServices is told again, and the Metal shader cache may start cold). §11.2 "Stability" lists when that happens: a bundle of an older schema (once per shim after a layout change), damage, and the placeholder icon (through `refresh_identity`, behaviour 2). A new runtime digest is not a rebuild: it is a new `<rt8>`, hence a new bundle.
2. **Drift is reported, not applied.** A changed title or icon is `Drift`; `EnsureOptions{refresh_identity: true}` rebuilds (a new cdhash, so TCC grants are asked again).
3. **Build aside, swap in.** A missing or damaged bundle is built in `.<name>.build-<pid>-<µs>`, signed inside-out (the executable with `--identifier <bundle id>`, then the bundle), verified, and placed with `renamex_np` (`RENAME_EXCL` for a new one, `RENAME_SWAP` over an old one). Nothing ever writes into a live bundle. Build leftovers of a crashed writer are removed under the lock.
4. **Store trees are read-only.** The loader clone of a `0555` file is given `u+w` before `codesign` writes into it (§5 rule 10); the store copy is never touched. A loader the runtime layout reaches through a symlink is resolved first, so the executable is always a regular file in the bundle.
5. **Registration.** A created or rebuilt bundle is registered with `lsregister -f`; a kept one only when LaunchServices does not list it.
6. **Pre-warm.** `prewarm` is `Some` until `mark_prewarmed` recorded the bundle's current cdhash; a rebuild clears the record.
7. **Removal.** `remove` runs `lsregister -u` first and then deletes the bundle (restoring `u+w` first) and its pre-warm record. It unregisters a bundle whose directory is already gone too, because LaunchServices keeps a deleted bundle registered (attended run 2, row 5: the case directory went first and the shim stayed registered at a deleted path). `lsregister -u` failing to scan the path (exit 1, `-10814`: not registered) is success, and so is any exit status for a bundle that is gone; a timeout is an error. When unregistering an existing bundle fails otherwise, the bundle is kept, so an error never leaves a stale registration behind. `prune(target, keep)` removes the target's shims for other runtimes (`<slug>-<8 hex>.app` only, never another game's).
8. **A game that leaves the library.** `remove_game(slug)` does `remove` on the game's `<slug>-<rt8>.app` for every runtime, under each shim's lock, and returns what it removed; `game remove` calls it with the slug the launch gives the shim (`services::sessions::shim_slug`, the core's one rule). `steam-client` is refused (`InvalidTarget`): those shims are the Steam client's, never a game's. As with `prune`, the caller makes sure no session runs on them: the core refuses while a live session's bundle `is_shim_of(bundle, slug)`. Games with one title share a slug, so the core also keeps a shim that another game in the library, local or Steam, still uses.
9. **Stale registrations.** `stale_registrations(roots)` (and `ShimWriter::stale_registrations` for the writer's root) names the shims LaunchServices lists whose bundle is gone; `wtm_sys::lsregister::unregister(path)` forgets each.

## Measured [M WP-1.4]

On Sikarugir 11.0_1 (`$DEV/runtimes/sikarugir-11.0_1`): `ensure` creates the bundle in ~0.3 s and keeps an intact one in ~2 ms (the Play path, T2; the case asserts < 250 ms); `codesign --verify` passes and `--strict` fails with "invalid destination for symbolic link in bundle" (R1's finding through the product writer); the pre-warm `cmd /c exit` through a new loader path takes 1.3–1.9 s and exits 0; a windowed test app run as the shim is a LaunchServices app under the shim's bundle id after ~2.4 s, and its window is listed by CGWindowList as owned by the shim pid (with the screen locked).

## Deviations from ARCHITECTURE §11.2

- The bundle also carries `PkgInfo` and the `WintomacShim` marker dictionary in `Info.plist`, and `.metadata_never_index` sits on the shims root (not inside each bundle, where it would be sealed into the signature).
- The non-game "Steam (Windows)" shim has no `LSApplicationCategoryType` and no Game Mode keys.
- Without a game icon a deterministic placeholder (a rounded square coloured from the slug) is used; §15.3's composite and the capsule fallback are WP-5.4's.
