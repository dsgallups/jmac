# Release runbook (WP-4.5.3)

How a jmac release is cut and published: the version, the stub archive, `cargo xtask release`, the checks, the tag, the push, `gh release create` with the zip and `SHA256SUMS`, the release notes and the anonymous download check.

- **Who runs it.** Core runs these steps **only on the user's word**, one word per release (MILESTONES M4.5, WP-4.5.7 and WP-4.5.9; DECISIONS "Decided (2026-11-26)").
  - Agents never run `cargo xtask release` on their own. They never tag, push, upload or publish.
  - **Pushing is its own step (section 6), on its own explicit word from the user.** The word that cuts a release (sections 1 to 5, all local) does not cover a push.
  - The first release also waits for the privacy audit (WP-4.5.4), the user's choice on it, and the repository being made public.
  - Every release needs mingw-w64's runtime notices (`COPYING.MinGW-w64-runtime.txt`) on the build machine (section 0); `cargo xtask release` refuses to build without them. This Mac has the pinned single file, downloaded on the user's word of 2026-11-27.
- **One repository.** `dsgallups/jmac` on GitHub is public and is the development repository (DECISIONS "Decided (2026-11-29)"); in the maintainer's checkout it is the remote `origin`. The app checks it for updates (`SHIPPED_LOCATION`, `REPO` in section 1), so a release anywhere else is never announced.
  - Everything pushed is public: the files, every commit message, and the author, committer and tagger of every commit and tag. Commit and tag with a GitHub no-reply address.
  - The maintainer's checkout also holds the private history from before 0.4.0 (the branch `archive-pre-0.4.0`, the remote `wintomac` and the older work branches). None of it is ever pushed to `origin`, and no branch from it is merged into `main`: its changes are carried over as new commits. The `pre-push` hook in that checkout refuses such a push; never pass `--no-verify`.
- **What a release is.** Two assets on GitHub Releases of the repository the app checks for updates (`dsgallups/jmac`, `SHIPPED_LOCATION` in `crates/wintomac-core/src/services/update.rs`), under the tag `v<version>`:
  - `jmac-<version>-arm64.zip`: the ad hoc signed `jmac.app`, not notarized (the Apple Developer Program stays a 2027 decision);
  - `SHA256SUMS`.
  - There is no DMG, no updater feed and no Homebrew tap.
- **Where the code is.** `xtask/src/release.rs` builds and packages. `app/scripts/build-sidecars.mjs` builds the sidecars and the bundle's resources. `app/scripts/release-env.mjs` and `app/scripts/tauri-cargo.sh` remap build paths. `app/src-tauri/bundle_contents.rs` lists what a bundle must hold.

## 0. Before you start

- **The machine.** An Apple Silicon Mac with:
  - the Xcode Command Line Tools;
  - `brew install mingw-w64 vulkan-headers mono`;
  - `cargo install --locked cargo-nextest`;
  - Node.js 22 or later.
  - mingw-w64's runtime notices, `COPYING.MinGW-w64-runtime.txt` (below).
  - `cargo xtask release` checks all of these before it builds anything. It names each missing tool with its install hint and exits non-zero. To check a machine without releasing: `cargo nextest run -p xtask --run-ignored only -E 'test(release_preflight_on_this_mac)'`.
- **mingw-w64's runtime notices.** Every canary links parts of mingw-w64's runtime whose licences ask for their notices in the documentation that ships, gdtoa's among them: the canaries use mingw's `printf` (`-D__USE_MINGW_ANSI_STDIO=1` in `testapps/Makefile`), which brings in libmingwex's gdtoa. Those notices are in `COPYING.MinGW-w64-runtime.txt`. Homebrew's mingw-w64 does not install that file; it installs only the project's `COPYING`.
  - `cargo xtask release` refuses to build without the file. It looks, in this order:
    1. beside mingw-w64's `COPYING` (flat, or as `COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt`), for a toolchain that installs it;
    2. **the pinned single file, `$DEV/downloads/mingw-w64-<version>/COPYING.MinGW-w64-runtime.txt`. This is what this Mac uses.** Its bytes are read to memory and used only if their sha256 matches the pin. If it does not match, the release refuses and names the path, the URL and the expected sha256: delete the file and ask the user before fetching it again;
    3. mingw-w64's source tarball for the installed version, at `$DEV/downloads/mingw-w64-<version>/mingw-w64-v<version>.tar.bz2`, pinned as Homebrew's formula pins it (`.brew/mingw-w64.rb` in the keg). It is a second accepted source, looked at only when the single file is not there. It is read only after its sha256 matches, and only that one file is extracted, to memory.
    - A file without gdtoa's notice is refused.
    - `MINGW_SOURCES` in `xtask/src/release.rs` holds one row per mingw-w64 version, with the upstream URL and sha256 of the single file and, optionally, of the tarball.
  - For mingw-w64 14.0.0:
    - the single file is `https://raw.githubusercontent.com/mingw-w64/mingw-w64/v14.0.0/COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt`, from the project's official GitHub mirror at the tag `v14.0.0`. It is 12155 bytes, with sha256 `1db8da07b436c68833c0673ffee3d9fcb2526047f3820b81661865dfedc79a1f` and git blob sha1 `776d5f1034240f6dae0ce59d592f9c6f4ad29e7d` (the blob in the tag's tree). It holds gdtoa's notice;
    - the tarball is `https://downloads.sourceforge.net/project/mingw-w64/mingw-w64/mingw-w64-release/mingw-w64-v14.0.0.tar.bz2`, sha256 `6eaf921d9eb987d3820b364ea9775bc19b965ec81490b6fdd716526c28e1995c`.
  - **No agent downloads either file without the user's word.** The user chose the single file and approved its one download on 2026-11-27. It was fetched then, checked against the pins above, and kept at `$DEV/downloads/mingw-w64-14.0.0/COPYING.MinGW-w64-runtime.txt`. That word covered that one download; a new download, on this Mac or another, needs the user's word again.
  - A newer mingw-w64 needs its row in `MINGW_SOURCES` first: the single file's URL at the new tag, and the sha256 of a copy fetched on the user's word. Check that copy's git blob sha1 (`git hash-object <file>`) against the tag's tree before pinning it. Until the row exists, the refusal names the missing pin.
  - Dev bundles do not need the file. `--bundle-resources` writes the notices without it, warns, and says so in the runtime's entry.
- **Disk.** About 30 GB free for a cold release build (`df -h /`).
- **The tree.** A clean checkout of the commit to release (`git status --short` prints nothing), normally `main` after the milestone's merge. The final suite has passed on that commit:
  - `cargo xtask check` (12 ok) and `cargo nextest run`;
  - `npm --prefix app test` and `npm --prefix app run check`;
  - `cargo xtask audit` (it needs the network).
- **Never:**
  - a DMG (`bundle.targets` stays `["app"]`; release.rs refuses anything else);
  - notarization;
  - adding or stripping quarantine on the bundle or the zip;
  - a plain `cargo build --release` as the source of a bundle. Only builds through `npm --prefix app run tauri build` (Tauri's `build.runner`) and `build-sidecars.mjs` get the path remaps. `cargo xtask release` refuses a bundle whose Mach-O files hold the builder's `$HOME`.

## 1. Bump the version

The update check compares the running build's `CARGO_PKG_VERSION` with semantic-version tags `v<version>`. A release that keeps the old version, or a tag without the `v`, is never announced.

1. In `Cargo.toml`, set `[workspace.package] version` to the new version. Every crate, the app's `Info.plist` (`CFBundleShortVersionString`) and the zip name follow it.
2. Run `npm --prefix app version <version> --no-git-tag-version`. It sets `app/package.json` and both root entries of `app/package-lock.json`, and keeps them in step with the Rust version.
3. Run `cargo build` once. It rewrites the workspace's versions in `Cargo.lock`. The bundle build uses `--locked`, so a stale lock stops it.
4. Check:

```sh
V=0.4.0   # the new version
# dsgallups/jmac: the release repository, as the app's update check knows it
# (`SHIPPED_LOCATION`). See DECISIONS for the public repository: it must be the one REPO names.
REPO="$(sed -n 's/^ *repo: "\(.*\)",$/\1/p' crates/wintomac-core/src/services/update.rs)"
test "$(printf '%s\n' "$REPO" | wc -l)" -eq 1 && test -n "$REPO"
test "$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)" = "$V"
test "$(node -p 'require("./app/package.json").version')" = "$V"
```

## 2. Archive the export stub, when its reader changed

Exported apps run `wintomac-stub`. An export made with an older jmac must keep working with a newer one (ARCHITECTURE §15.5), so every reader that ships is archived under `crates/wtm-launchspec/tests/fixtures/stubs/<version>/`.

- **When.** `crates/wtm-launchspec/src/reader.rs` differs from every archived `reader.rs`. `cargo xtask release` checks this first and stops with the command to run.
- **How.**
  1. Run `cargo xtask release --archive-stub`. It prints `archived=<dir>` and `reader_sha256=`.
  2. Register the new directory in `crates/wtm-launchspec/tests/launchspec_compat.rs`: one `#[path]` module and one `ARCHIVED` row.
  3. Run `cargo nextest run -p wtm-launchspec -E 'test(launchspec_compat_)'`.
- **Never** use `--force` on a version that has shipped: a shipped archive never changes. `--force` is only right before that version's first release.
- Commit the version bump, the lock and any archive as one commit: `Release <version>: …`.

## 3. Build and package: `cargo xtask release`

```sh
set -o pipefail
DEV="$HOME/Library/Application Support/wintomac-dev"
mkdir -p "$DEV/release"
perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 5400 \
  cargo xtask release | tee "$DEV/release/build-$V.txt"
```

What it does, in order:

1. **Preflight.**
   - `bundle.targets` is `["app"]`.
   - The stub reader is archived.
   - Every build tool is installed (section 0).
   - mingw-w64's runtime notices are on this machine (section 0). If they are missing, the refusal names the file, where it looked, and the pinned single file's path, URL and sha256 (and the tarball's, the second accepted source). A kept copy whose sha256 differs from its pin is refused the same way.
   - `$HOME` is known.
2. **Build.**
   - `cargo xtask testapps`: a fresh clone gets its canaries.
   - The stub/CLI compatibility harness.
   - `npm --prefix app ci`.
   - `npm --prefix app run tauri build -- --bundles app`, with `CARGO_TARGET_DIR` set to cargo's own target directory, so a custom one is honoured.
   - The Tauri build runs `build-sidecars.mjs`. That script:
     - first runs `cargo xtask release --bundle-resources`, which copies the complete canary set of `testapps/Makefile` into `resources/testapps/bin` and `resources/testapps/media` (it stops at once, naming `cargo xtask testapps`, when one is missing) and writes `THIRD-PARTY-NOTICES.txt`;
     - then builds the sidecars with the path remaps.
   - Tauri then builds the app binary through `tauri-cargo.sh`, with the same remaps. It refuses a release build when `release-env.mjs` gives it no `--remap-path-prefix` flags.
3. **Checks on the built bundle.**
   - `Contents/Resources/LICENSE` is the repository's GPL-3.0 text.
   - `THIRD-PARTY-NOTICES.txt` is generated (not the debug placeholder), and it holds the runtime notices the preflight found.
   - The canary set is complete.
   - No `wtm-keyhelper`, no `testapps/README.txt` and no `media/mkclip.sh` ships.
4. **Package.**
   1. Copy the bundle to `<target dir>/release-dist/<version>/` (or `--out <dir>`).
   2. Refuse it when any Mach-O file holds `$HOME`.
   3. Sign it ad hoc, inside-out, then run `codesign --verify --deep --strict`.
   4. Zip it with `ditto -c -k --norsrc --noextattr --noacl --keepParent`. The zip has no AppleDouble `._*` entries, so `/usr/bin/unzip` keeps the seal.
   5. List the zip and refuse any `._*` or `__MACOSX` entry. Extract it with `/usr/bin/unzip` into a scratch folder and verify that copy strictly.
   6. Write `SHA256SUMS` and check it with `shasum -a 256 -c`.

It prints `app=`, `release=`, `sha256=`, `sums=`, `version=` and `size_bytes=`.

## 4. Check the release

In bash, from the repository root, with `V` and `DEV` from the steps above:

```sh
OUT="$DEV/release/build-$V.txt"
Z="$(sed -n 's/^release=//p' "$OUT")"; test -f "$Z"
test "$(sed -n 's/^version=//p' "$OUT")" = "$V"
test "$(basename "$Z")" = "jmac-$V-arm64.zip"
# No AppleDouble entry and no __MACOSX folder.
test "$(zipinfo -1 "$Z" | grep -cE '(^|/)\._|(^|/)__MACOSX(/|$)')" -eq 0
# The checksum file matches.
(cd "$(dirname "$Z")" && shasum -a 256 -c SHA256SUMS)
# Extracted as Terminal users do, in a new empty folder: the seal holds.
T="$(mktemp -d "$DEV/release/check.XXXXXX")"
/usr/bin/unzip -q "$Z" -d "$T"
codesign --verify --deep --strict "$T/jmac.app"
# No Mach-O file holds the builder's home folder (counts only; never print the matches).
for f in "$T"/jmac.app/Contents/MacOS/*; do
  test "$(strings -a "$f" | grep -c "$HOME")" -eq 0
done
# The licence and the notices ship; the dev Keychain helper does not.
test -f "$T/jmac.app/Contents/Resources/LICENSE"
test -f "$T/jmac.app/Contents/Resources/THIRD-PARTY-NOTICES.txt"
test ! -e "$T/jmac.app/Contents/MacOS/wtm-keyhelper"
test "$(plutil -extract CFBundleShortVersionString raw "$T/jmac.app/Contents/Info.plist")" = "$V"
rm -rf "$T"
```

- **Before the first release only:** the downloaded-copy run (WP-4.5.7, attended, in the user's account, as in `docs/design/supervised/m3-release.md`, ATTENDED_QUEUE row 21):
  - serve the zip on loopback and download it in a browser, so the zip gets a real quarantine;
  - Gatekeeper, Open Anyway, the note "Drag jmac to Applications" and the user's drag in Finder, onboarding and one game.
- **To check a bundle without cutting a release** (after `npm --prefix app run tauri build -- --bundles app`): `cargo nextest run -p xtask --run-ignored only -E 'test(release_package_the_built_bundle)'`. It runs the checks and the packaging of steps 3.3 and 3.4 into a temporary folder.

## 5. Tag (local)

On the release commit, on the user's word for this release:

```sh
git tag -a "v$V" -m "jmac $V"
```

- The tag must be `v<version>`. The update check skips any tag that is not a semantic version.
- A tag is never moved after it is published. A broken release gets a new patch version.
- Nothing has left this Mac yet.

## 6. Push: its own step, on the user's explicit word

The user's word for the release (sections 1 to 5) does not cover this step. Ask for the push separately, naming what is pushed (the branch and the tag) and where (`origin`, the public `dsgallups/jmac`), and wait for an explicit yes.

- **Explicit refspecs only.** Push each ref by name, as `git push origin <ref>:<ref>`. Never `--all`, `--mirror`, `--tags` or a bare `git push`: the maintainer's checkout holds private branches that must never be published.
- Check what will go before pushing, then push the release commit's branch and the tag:

```sh
REMOTE=origin   # the public dsgallups/jmac
git remote get-url "$REMOTE"
git log --oneline -1 "v$V^{commit}"
git push "$REMOTE" main:main
git push "$REMOTE" "refs/tags/v$V:refs/tags/v$V"
```

- Nothing else is pushed in this step: no other branch and no other tag.
- The `pre-push` hook checks both pushes (no history from before 0.4.0, no-reply identities only). If it refuses, fix the commit or the tag; do not bypass it.

## 7. Publish: `gh release create`

On the user's word for publishing, after the push. Write the notes to a file first (section 8), then upload both assets to `dsgallups/jmac` (`REPO`, from `SHIPPED_LOCATION`):

```sh
REL_DIR="$(dirname "$Z")"
gh release create "v$V" "$Z" "$REL_DIR/SHA256SUMS" \
  --repo "$REPO" --verify-tag \
  --title "jmac $V" --notes-file "$DEV/release/notes-$V.md"
```

- Do not pass `--prerelease`. The update check treats a pre-release as the candidate channel, so stable builds would never see it (G32).
- Do not pass `--draft` for the real release either: drafts are skipped too.
- A trial upload, if one is wanted, goes to a draft that is deleted afterwards, never to the published tag.

## 8. Release notes

The notes repeat what a first-time user needs. The README has the full text. The dialog wording below is a placeholder: replace it with the exact wording that the downloaded-copy run (WP-4.5.7) records. The macOS floor is written as DECISIONS states it. Template:

```markdown
jmac <version> for Apple Silicon Macs.

Requires macOS 15 or later (macOS 15 is untested; tested on macOS 26).

## Install
1. Download `jmac-<version>-arm64.zip` below. Only download jmac from
   https://github.com/dsgallups/jmac/releases (write out the repository `REPO` names).
2. Optional: check the download. In Terminal, in the folder with both files:
   `shasum -a 256 -c SHA256SUMS` must print `jmac-<version>-arm64.zip: OK`.
3. Double-click the zip, then move `jmac.app` to your Applications folder.

## First start (Open Anyway)
jmac is not notarized by Apple yet, so macOS stops the first start:
1. Open jmac. macOS says Apple could not verify that jmac is free of malware. Click **Done**.
2. Open **System Settings ▸ Privacy & Security** and scroll down to **Security**.
   Next to "jmac" was blocked, click **Open Anyway**, then confirm with your password or Touch ID.
3. Open jmac again and click **Open**. macOS remembers this for this copy.

Each new version is a new download and asks once more.

## What's new
- …

## Known issues
- …
```

## 9. The anonymous download check

From a shell with no GitHub credentials. This is what a tester gets:

```sh
D="$(mktemp -d "$DEV/release/download.XXXXXX")"; cd "$D"
B="https://github.com/$REPO/releases/download/v$V"
env -u GH_TOKEN -u GITHUB_TOKEN curl -q -fsSL -o "jmac-$V-arm64.zip" "$B/jmac-$V-arm64.zip"
env -u GH_TOKEN -u GITHUB_TOKEN curl -q -fsSL -o SHA256SUMS "$B/SHA256SUMS"
shasum -a 256 -c SHA256SUMS
cmp "jmac-$V-arm64.zip" "$Z"
# The update check's view: the newest stable release is this one.
test "$(env -u GH_TOKEN -u GITHUB_TOKEN curl -q -fsSL -H 'Accept: application/vnd.github+json' \
  "https://api.github.com/repos/$REPO/releases/latest" \
  | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).tag_name))')" = "v$V"
cd - >/dev/null && rm -rf "$D"
```

- The `curl` here runs on the user's word, as part of the publish step.
- After the check, record the release in the milestone notes: the version, the tag, the zip's sha256 and the date.
- For 0.4.0 only: row 43, the update notice seen from the older 0.1.0 build.

## Notes for the next maintainer

- **Path remapping.** It applies only to release-profile builds. Tauri's runner (`tauri-cargo.sh`) adds it for `--release`, `-r` and `--profile release*`, and `build-sidecars.mjs` adds it for the sidecars. Debug builds and tests keep their real paths.
  - Cargo's `trim-paths` would replace both once it is stable on the pinned toolchain (it is not on 1.99).
  - `cargo build --release` outside those two scripts rebuilds `target/release` without the remaps. The next bundle build rebuilds it with them.
- **Third-party notices.** `cargo xtask release --bundle-resources` writes them for every bundle build.
  - Rust: the normal-dependency closure of `wintomac-app` and every `externalBin` package, from `cargo metadata` for `aarch64-apple-darwin`.
  - npm: the production dependencies of `app/package.json`, plus `svelte` and `@sveltejs/kit`, whose client runtime is compiled into the frontend.
  - Each entry gives the licence expression, the repository and the licence and notice files the package ships. Each text is printed once.
  - A package that ships no licence file gets the standard text of the licence it declares, marked "licence text supplied from the SPDX identifier; the package ships none", the way cargo-about fills them in. An `OR` choice takes Apache-2.0 when it is offered. MIT, BSD and ISC templates name the package's declared authors. The sources are `STANDARD_TEXTS` in `release.rs`: the Rust toolchain's `share/doc/rust/licenses` and crates of the same closure (`log`, `cssparser`, `zstd`). A licence without a source stops the bundle build, naming the package.
  - Then the compilers' runtime libraries: the Rust standard library (MIT, Apache-2.0 and Unicode-3.0, from the toolchain), and mingw-w64's runtime (`COPYING` and `COPYING.MinGW-w64-runtime.txt`), winpthreads (the licence at the top of its `pthread.h`) and libgcc (for information: the GCC Runtime Library Exception) in the canaries.
  - The runtime's entry also lists `COPYING.MinGW-w64-runtime.txt`, the per-component notices, which include gdtoa's (section 0). A release refuses to build without it. A dev bundle built without it says so in that entry, so its notices are incomplete; those bundles are never released.
  - The standard library's own dependencies (hashbrown, libc and the rest, listed in the toolchain's `share/doc/rust/COPYRIGHT-library.html`) are not listed one by one.
- **The canary set.** It is the Makefile's full `X64` and `X86` lists, with every `$(if …)` counted as present, plus the clips of `MEDIA` and their `COPYING`.
  - Only `resources/testapps/bin` and `resources/testapps/media` are bundled (`bundle.resources`). A debug build only creates those two folders, empty, so a debug build that runs during a bundle build (rust-analyzer, `cargo test`, `cargo xtask check`) cannot add a file to the bundle.
  - A machine without the Vulkan headers or Mono cannot cut a bundle that would ship without `vktri*.exe` or `nethello.exe`.
- **The Rosetta helper** (WP-4.5.2) owns its own build hook and signing lines in `build-sidecars.mjs` and `release.rs`.
