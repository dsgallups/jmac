# 01: Wine runtime for wintomac (Apple Silicon, x86_64 Wine under Rosetta 2)

Researched 2026-11-01 on an M4 Max running macOS 26.6.2 (25G83). Tags used below:
**[V]** means I checked it myself, through the GitHub or WineHQ GitLab API, by inspecting the downloaded archives, or in a primary source.
**[S]** means a secondary source (news, blogs or forums) reported it and I did not check it independently.
**[I]** means my own inference.

## TL;DR

- **No single prebuilt Wine covers everything wintomac needs.** Upstream Wine (WineHQ) cannot host D3DMetal or prebuilt DXMT, and it has no msync. Those three need a Wine built from CrossOver's source, which this doc calls the "CX-derived" family. I verified this against the binaries; details are in §4.
- **The recommendation is two pinned runtime lanes, chosen per game by graphics backend.**
  - **Upstream lane (pin now):** Gcenx `wine-devel-11.21`. It is self-contained, has clean LGPL provenance and uses new WoW64.
  - **CX lane (D3DMetal, DXMT, msync):** Sikarugir `WS12WineSikarugir11.0_1`. It is maintained by Gcenx and is built from CrossOver 26-era code on Wine 11.0. A newer but tiny-community alternative is `dappermint/winecx-gptk`.
- **Upstream pinned URLs disappear.** Gcenx prunes old releases (the `10.0` release now returns 404 [V]). wintomac must therefore mirror every pinned binary together with its corresponding source. Mirroring makes us an LGPL distributor (§8).
- **The prototype was only half done.** The download, sha256 check, extraction and static analysis are done. **Running Wine was blocked by this session's permission system** ("Code from External"), so the four runtime commands still need to be run by a human or a session with permission. The exact script is in §9.
- **Strategic risk: Rosetta 2.** Every runtime here is x86_64 and relies on Rosetta 2. After macOS 27, Rosetta remains only as a games subset in macOS 28. The ARM64+FEX successor needs Apple's `com.apple.developer.cross-architecture-support` entitlement, which only paid developer teams can get. That conflicts with the "unsigned / ad-hoc" distribution plan (§7).

## 1. Upstream Wine status (WineHQ)

- **Wine 11.0 (stable)** was tagged 2026-01-13 [V]. Development releases have continued every two weeks; **wine-11.21** was tagged 2026-10-30 [V] (GitLab tags API: https://gitlab.winehq.org/api/v4/projects/wine%2Fwine/repository/tags). The pattern suggests Wine 12.0 around January 2027 [I].
- **New WoW64 in 11.0.** The 11.0 release notes say new WoW64 is "considered fully supported, and essentially has feature parity with the old WoW64 mode" and that 16-bit apps work [V] (https://gitlab.winehq.org/wine/wine/-/blob/wine-11.0/ANNOUNCE.md). The notes also say:
  - `WINEARCH=win32` prefixes are deprecated and unsupported in new WoW64.
  - The `wine64` loader is removed in favour of a single `wine` loader.
  - The 32-bit build of a program is run by explicit path, for example `wine c:\windows\syswow64\notepad.exe`.
- **Sync primitives.** NTSync is Linux-only (kernel 6.14+). The only macOS items are thread priorities and a `%gs` swap in the syscall dispatcher [V] (same ANNOUNCE). **Upstream has no esync or msync for macOS** [V]: the strings `WINEMSYNC` and `WINEESYNC` do not appear in Gcenx 11.21's `ntdll.so`. wine-staging v11.21 has 119 patchsets and none of them is a sync patchset; its only macOS patch is `winemac.drv-no-flicker-patch` [V] (wine-staging tree API).
- **Notable 11.x development changes for games** [V] (per-release ANNOUNCE.md files, fetched through the GitLab API):
  - wine-mono 11.0.0 (11.3), 11.1.0 (11.8), 11.2.0 (11.12) and 11.3.0 (11.16, which adds ARM64).
  - Bundled vkd3d 2.0 (11.10) and 2.1 (11.17).
  - Bundled FFmpeg swresample and swscale (11.12).
  - Display mode emulation (11.17).
  - Faster WoW64 OpenGL through `map_buffer_client_pointer` (11.21).
- **msync** is CodeWeavers-originated Mach-semaphore sync, available as the LGPL-2.1 patchset https://github.com/marzent/wine-msync. That repo was last pushed 2024-08-13, so it is stale against Wine 11.x [V] (GitHub API, checked 2026-11-01); the maintained msync code lives inside the CX-derived trees. I found no evidence of an upstream merge request for it in 2026 [S].

## 2. Candidate runtimes (prebuilt, Apple Silicon via Rosetta)

| Candidate | Wine base | Latest (date) | Archive | msync | D3DMetal hook | DXMT | Self-contained deps | Source / provenance |
|---|---|---|---|---|---|---|---|---|
| **Gcenx `macOS_Wine_builds` wine-devel** | upstream 11.21 | 11.21 (2026-10-31) [V] | 225.6 MB `.tar.xz` → ≈851 MiB allocated on disk (≈1.0 GiB apparent) [V, re-measured with `du`] | no [V] | no [V] | no (no `macdrv_functions` export) [V] | **yes**: GStreamer 1.28.1, MoltenVK, SDL2, gnutls, ICU, mono 11.3.0, gecko 2.47.4 [V] | WineHQ tag plus public Portfile https://github.com/Gcenx/macports-wine |
| Gcenx wine-stable | upstream 11.0 | `11.0_1` (2026-04-16) [V] | 185.3 MB [V] | no | no | no | **no**: needs GStreamer.framework `.pkg` installed system-wide (release notes) [V] | same |
| Gcenx wine-staging | upstream 11.21 plus staging | 11.21 [V] | 228.1 MB [V] | no | no | no | yes | same plus wine-staging |
| **Sikarugir engine `WS12WineSikarugir11.0_1`** | "wine-11.0 (Sikarugir)" [V]; likely CrossOver 26 code [I] | 2026-10-01 [V] | 167.3 MB → ≈498 MiB allocated (≈731 MiB apparent) [V, re-measured] | **yes** [V] | **yes** (`CX_APPLEGPTK_LIBD3DSHARED_PATH` in ntdll) [V] | **yes** (`macdrv_functions`, `winemetal.dll`) [V] | **no**: Wine dlopens freetype, gnutls, MoltenVK, SDL and GStreamer from the wrapper's `Frameworks` [V/I] | Built by Gcenx; I found no public patch tree for the "Sikarugir" build (§8) |
| Sikarugir `WS12WineCX24.0.7_7` | CrossOver 24.0.7 (Wine 9.0) | 2025-11-20 [V] | 172.3 MB | yes | yes | yes | no | CrossOver 24.0.7 source drop |
| **dappermint `winecx-gptk`** | CX 26.3 diff rebased onto Wine 11.19 | runtime-v4.8.1 (2026-10-25) [V] | 458.7 MB `.tar.gz` [V] | yes [S] | yes [S] | yes [S] | yes, relocatable [S] | Public CI recipe (https://github.com/dappermint/winecx-gptk, created 2026-07-31, 8 stars, **no licence file**) and source tree `dappermint/winecx` branch `wine1119` (head `9f3f644`, 2026-10-25, 1 star, licence NOASSERTION) [V] |
| Gcenx Game Porting Toolkit 3.0-3 | CrossOver 22.1.1 (Wine 7.7) plus Apple patches | 2026-03-03 [V] | 239.2 MB [V] | yes | yes, **bundles D3DMetal** | n/a | yes | Apple formula pins `crossover-sources-22.1.1` [V] (https://github.com/apple/homebrew-apple). Old base; D3DMetal licence applies |
| WhiskyWine 2.5.0 | CrossOver 22.1.1 / Wine 7.7 (`Whisky-App/wine` branch `7.7`) [V] | frozen (Whisky archived 2025-05) [V] | 184 MB (Sikarugir mirror) | yes | yes | no | yes | Dead upstream |
| Mythic Engine | CrossOver 24.0.7 (`mythic-crossover-24.0.7-stable`) [V] | last push 2026-02-05 [V] | n/a | yes | yes | ? | yes | https://github.com/MythicApp/wine |
| Heroic "Wine-Crossover" | CrossOver 23.7.1 | mirror 23.7.1-1 (2026-04-17) [V] | 200.5 MB | yes | yes | ? | yes | https://github.com/Heroic-Games-Launcher/wine-crossover |
| Build CrossOver 26.3 ourselves | Wine 11.0 plus CX | source 2026-07-21, 149 MB [V] | n/a | yes | yes | yes | we choose | Out of scope for now (user decision) |

Other facts behind the table:
- **GStreamer bundling is recent.** Gcenx devel 11.16–11.18 still required a system-wide GStreamer 1.28.5 `.pkg`; only 11.20 and 11.21 bundle `GStreamer.framework` (1.28.1, an older point release than 11.18 asked for) [V] (release notes via GitHub API).
- **Gcenx removed its `wine-crossover` cask** on 2026-04-16 (commit "Delete Casks/wine-crossover.rb") [V]. Heroic now serves an old 23.7.1 mirror instead.
- **Sikarugir's engine list keeps only engines compatible with D3DMetal 4.0b3.** Its latest commit (2026-10-14) is titled "Remove anything incompatible with d3dmetal-4.0b3" [V] (https://github.com/Sikarugir-App/Engines). The list is now headed by `WS12WineSikarugir11.0_1`, and WhiskyWine and GPTK 1.1 were dropped [V].
- **Whisky is dead.** The developer announced the end of development in April 2025 ([AppleInsider](https://appleinsider.com/articles/25/04/16/whisky-development-ends-on-macos-to-help-wine-flourish), [MacRumors](https://www.macrumors.com/2025/04/23/whisky-ends-mac-gaming-tool-crossover/)) [S]. The repo is archived and its last push was 2025-05-11 [V]. The GitHub API does not expose the archive date itself. Community forks exist: `frankea/Whisky` (1008 stars, app-v3.7.0 2026-08-30) and `dappermint/Whisky` [V].
- **Kegworks became Sikarugir** ([machow2](https://machow2.com/kegworks-officially-renamed-to-sikarugir/)) [S]. Its README calls itself "successor to Wineskin", requires macOS 14.6+, and credits Gcenx for "maintaining the Wine Engines" [V] (https://github.com/Sikarugir-App/Sikarugir).

## 3. CrossOver status (source of all CX-derived engines)

- **Releases and Wine bases.** From https://www.codeweavers.com/crossover/changelog [V]:
  - **26.0.0** (2026-02-10): Wine 11.0, D3DMetal 3.0, DXMT 0.72, wine-mono 10.4.1.
  - **26.1.0** (2026-04-09).
  - **26.2.0** (2026-06-09): "more warnings for 32-bit bottles".
  - **26.3.0** (2026-07-21): Diablo IV and Epic Games Launcher fixes.
  - Earlier, **25.1.0** (2025-08-12) included a "Steam download fix for bottles with msync enabled".
- **Source drops.** The source page lists only `https://media.codeweavers.com/pub/crossover/source/crossover-sources-26.3.0.tar.gz` (149,054,023 bytes, Last-Modified 2026-07-21) [V] (https://www.codeweavers.com/crossover/source). Older drops still resolve (HTTP 200 for 22.1.1, 24.0.7, 25.1.1, 26.0.0 and 26.2.0) [V].
- **CrossOver 27** was announced 2026-06-11 [V] ([CodeWeavers blog](https://www.codeweavers.com/blog/mjohnson/2026/6/11/whats-in-and-whats-out-for-crossover-27), read through the CodeWeavers blog RSS feed because the page itself returns 403 to scripts; [AppleInsider](https://appleinsider.com/articles/26/06/11/crossover-a-windows-to-mac-gaming-tool-goes-apple-silicon-only)). It will be Apple Silicon only, require macOS Sonoma or later, and drop 32-bit bottles "full stop". It adds ARM64 builds that run without Rosetta. CodeWeavers targets "CrossOver 27 early next year", meaning early 2027 (from the 2026-07-31 post below).
- **Mac ARM64 preview builds** were first shipped 2026-07-31 ([CodeWeavers, "The right to bear ARM64 on Mac"](https://www.codeweavers.com/blog/mjohnson/2026/7/31/crossover-preview-the-right-to-bear-arm64-on-mac)) [V via RSS]. *Correction:* the 2025-11-06 "Twist our ARM64" post the original draft cited covers **Linux** ARM64 only. Per the 2026-07-31 post:
  - The builds are universal (ARM64 + Intel Wine), and the ARM64 pieces need macOS 26.5+. Older systems run Intel Wine on Rosetta.
  - They use a custom FEX ported to macOS.
  - They have no D3DMetal yet but include ARM64 DXMT.
  - They are "not expected to be useful for anything beyond testing".
- **NotProton** (GPL-3.0, created 2026-09-23) runs Linux Steam Play inside macOS Steam on top of **CrossOver Preview** [V] (https://github.com/NotProtonNot/NotProton). *Cross-check correction (00-digest):* the URL originally cited here, `Gcenx/NotProton`, is a 0-star **fork** of `NotProtonNot/NotProton` (GitHub API: `fork: true`, parent `NotProtonNot/NotProton`, 2,377 stars) [V]. It confirms that the Rosetta and FEX builds of CrossOver both exist. It is relevant to topic 03, but it depends on proprietary CrossOver and cannot be our runtime.

## 4. Why upstream alone is not enough (verified by binary inspection)

| Check (static) | Gcenx wine-devel 11.21 | Sikarugir 11.0_1 |
|---|---|---|
| `nm -gU winemac.so \| grep macdrv_` (the hook table DXMT and D3DMetal use) | none | `_macdrv_functions` |
| `ntdll.so` contains `CX_APPLEGPTK_LIBD3DSHARED_PATH` / `libd3dshared.dylib` | no | yes |
| `ntdll.so` contains `WINEMSYNC`, `msync_init` | no | yes |
| `lib/wine/i386-unix` present (old WoW64) | no, so new WoW64 [V] | no, so new WoW64 [V] |
| `bin/wine` Mach-O | x86_64, ad-hoc signed, minos 10.15, sdk 27.2 | x86_64, ad-hoc signed, minos 14.0, sdk 27.0 |
| bundled wine-mono / wine-gecko | 11.3.0 / 2.47.4 | 10.4.1 / 2.47.4 |

Corroborating sources:
- DXMT's install guide says a self-built Wine must "expose the API in DXMT's `winemacdrv.h` from Wine's `winemac.drv`", and that a FOSS CrossOver build 24+ is sufficient [V] (https://github.com/3Shain/dxmt/wiki/DXMT-Installation-Guide-for-Geeks).
- The winecx-gptk README states that the "d3dmetal payload only executes on crossover-derived wine builds, it patches their unixcall internals at load time" [S].

**Consequences [I]:**
- The upstream lane can serve wined3d (OpenGL; `winemac.so` links OpenGL.framework [V]), DXVK→MoltenVK and vkd3d.
- D3DMetal and DXMT games must run on the CX lane.
- The graphics topic's auto-selection should select the runtime lane as well as the backend.

## 5. Archive layouts (verified)

**Gcenx** archives contain `Wine Devel.app/` (or `Wine Stable.app/`, `Wine Staging.app/`):

```
Wine Devel.app/Contents/Resources/wine/
  bin/        wine, wineserver (Mach-O x86_64); wineboot, winecfg, msiexec, regedit, notepad... are symlinks -> wine
  lib/        *.dylib deps (gnutls, freetype, ICU 76, SDL2, libvulkan 1.4.350, libMoltenVK), GStreamer.framework (149 MB)
  lib/wine/   i386-windows (829 PE files), x86_64-windows (751), x86_64-unix (*.so)   [307 MB]
  share/wine/ mono/wine-mono-11.3.0 (86 MiB allocated), gecko/wine-gecko-2.47.4-{x86,x86_64} (207 MB), nls (40 MB), fonts, wine.inf
Wine Devel.app/Contents/Resources/start/bin/{appdb,winehelp}
```

The archive contains no absolute or `..` paths [V]. Files carry only `com.apple.provenance` and no quarantine flag, because `curl` does not set one [V]. Gcenx's casks still run `xattr -drs com.apple.quarantine` followed by `codesign --force --deep -s -` [V] (https://github.com/Gcenx/homebrew-wine).

**Sikarugir engine** layout:

```
wswine.bundle/
  version                    "wine sikarugir 11.0 (revision 1)"
  bin/wine, bin/wineserver
  lib/wine/{i386-windows,x86_64-windows,x86_64-unix}   (no dylib deps!)
  share/wine/{mono,gecko,nls,fonts,winmd,wine.inf}
  dxmt_extescape
```

**WhiskyWine / winecx-gptk** use the `Libraries.tar.gz` layout: `Libraries/Wine/{bin,lib,share}` plus `Libraries/DXVK` and `WhiskyWineVersion.plist`. Whisky installs it to `~/Library/Application Support/com.isaacmarovitz.Whisky/Libraries` and polls `https://data.getwhisky.app/Wine/WhiskyWineVersion.plist` for updates [V] (`WhiskyWineInstaller.swift`).

**Build configuration.** Gcenx's wine-stable Portfile [V] (https://github.com/Gcenx/macports-wine/blob/HEAD/emulators/wine-stable/Portfile) configures:
- `--enable-archs=i386,x86_64` (new WoW64), PE files built with llvm-mingw.
- `--with-vulkan` (MoltenVK) and `--with-coreaudio`.
- `--without-x`, plus `--disable-winemenubuilder` and `--disable-tests`.
- A `+gstreamer` default variant and `macosx_deployment_target 14.0` on Darwin ≥ 24.
- One applied fix, "win32u: Enable host Vulkan portability enumeration" (MR 11538).

## 6. wine-mono / wine-gecko handling

- **Versions Wine expects.** Wine 11.21 pins `MONO_VERSION "11.3.0"` and `GECKO_VERSION "2.47.4"` in `dlls/appwiz.cpl/addons.c`, with sha256 tables [V]. Wine 11.0 pins mono 10.4.1 [V].
- **Where Gcenx puts them.** Gcenx ships the **shared (extracted) installs** under `share/wine/{mono,gecko}`, so `wineboot` registers them in place and does not download or copy MSIs into each prefix. The release notes say this is "to help reduce the install footprint when using multiple prefixes" [V].
- **Download sources:** https://dl.winehq.org/wine/wine-mono/11.3.0/ (`.msi` and `.tar.xz`, now including arm64) and https://dl.winehq.org/wine/wine-gecko/2.47.4/ [V].
- **For wintomac [I]:**
  - Keep a content-addressed `addons/` store (for example `wine-mono-11.3.0/`, `wine-gecko-2.47.4-x86{,_64}/`) and symlink or APFS-clone it into each runtime's `share/wine/`. Gecko alone is 207 MB.
  - Lazy-fetch gecko only when a game needs mshtml. During `wineboot` set `WINEDLLOVERRIDES="mscoree,mshtml="` to skip both, then install them on demand. Many game launchers do need .NET (mono), so mono should stay installed by default.
  - wine-mono is MIT-licensed with mixed-licence components, and wine-gecko is MPL-2.0. Both are redistributable [I].

## 7. Rosetta 2, WoW64 and the ARM64 future

- **Rosetta timeline.** At WWDC 2025 Apple said macOS 27 is the last release with full Rosetta 2, and macOS 28 keeps only a subset for older unmaintained games ([MacRumors 2025-06-10](https://www.macrumors.com/2025/06/10/apple-to-phase-out-rosetta-2/)) [S]. macOS 26.4 began showing deprecation warnings when Rosetta apps launch ([9to5Mac 2026-02-16](https://9to5mac.com/2026/02/16/macos-26-4-will-notify-users-of-rosetta-2-discontinuation/)) [S]. **Wine launched by wintomac will trigger that warning** [I].
- **32-bit games.** Under new WoW64, 32-bit Windows code runs inside the 64-bit x86_64 Wine process (32-bit code segments translated by Rosetta), and no 32-bit host libraries are needed. That is the only option on macOS anyway [V for the build config, I for the mechanism]. Known Rosetta gaps with 32-bit and x87-heavy code are worked around by community shims: `Gcenx/winerosetta` and `Sikarugir-App/rosettax87_jit` [V] (repo descriptions).
- **ARM64 Wine needs the low 4 GB of address space.** An Apple DTS engineer showed that an arm64 process can map below the 4 GB `__PAGEZERO` with the Xcode 27 "Cross-architecture Compatibility Framework" capability, which grants `com.apple.developer.cross-architecture-support`. Quinn: "only available to paid teams". The `-unmanaged` variant cannot be provisioned (FB25187024) [V] (https://developer.apple.com/forums/thread/845976, https://developer.apple.com/forums/thread/852591).
- **Consequence [I]:** after Rosetta, an open-source ARM64+FEX Wine needs a paid Apple Developer team to sign the loader app. **An ad-hoc-signed wintomac cannot ship it.** The winecx-gptk README makes the same claim [S].

## 8. Licensing (LGPL) when we download or redistribute

- **Licences involved.** Wine is LGPL-2.1+ (Portfile `license LGPL-2.1+`) [V]. Bundled dependencies include:
  - gnutls (LGPL-2.1+).
  - gmp, nettle, libunistring and libidn2 (LGPLv3 or GPLv2 dual).
  - freetype (FTL/GPLv2) and GStreamer (LGPL).
  - SDL2 (zlib), MoltenVK (Apache-2.0) and ICU (Unicode licence).
  - wine-mono (MIT plus mixed) and wine-gecko (MPL-2.0) [I, from upstream knowledge].
- **Case A, we only point the app at the upstream URL and the user's machine downloads it.** The third party distributes, not us [I]. We should still show the licence and a source link for each runtime in the UI.
- **Case B, we mirror the binary or embed it in an exported standalone `.app`.** We become a distributor. LGPL-2.1 §6 requires one of: the source alongside the binary, a written offer valid for 3 years, or equivalent access "from the same place" [I]. wintomac must therefore mirror, next to each pinned binary:
  - (1) the exact upstream source tarball, for example `wine-11.21.tar.xz` from dl.winehq.org, or `crossover-sources-26.x.tar.gz`;
  - (2) the build recipe and patches, such as the Portfile and `files/*.diff` at a commit hash;
  - (3) the sources of the LGPL dependencies (MacPorts distfiles).
  
  Exported apps must include `COPYING.LIB` plus a source pointer, and must not stop users from swapping the Wine libraries. Ad-hoc signing is fine because users can re-sign, which also satisfies LGPLv3 "Installation Information" [I].
- **Mirroring is mandatory in practice.** Gcenx currently lists only 14 releases: `11.0_1`, `11.6_1`, and 11.7–11.21, with 11.11, 11.12 and 11.19 absent. It has pruned 10.x, 9.x and 8.x (`releases/tags/10.0` returns 404) [V]. The 14 is what we observed, not a documented retention policy. Sikarugir keeps everything as mutable assets of a single `v1.0` release [V].
- **Sikarugir provenance gap.** `Sikarugir-foss-sources` contains only `Configure.app` [V], and `Sikarugir-App/wine` is a plain upstream mirror [V]. I could not locate the exact patch tree for "WineSikarugir 11.0". It is probably the CrossOver 26 source drop, rebranded, but that is unconfirmed [I]. **We must get the corresponding source from Gcenx before we mirror it**, or prefer dappermint, whose source is public and pinned.
- **D3DMetal** is Apple-licensed and closed source. Sikarugir's README says it "can not be used for commerial [sic] ports" [V]. *Correction/nuance:* the licence itself is more permissive about distribution than "never redistribute" implies. This is the GPTK "Software License Agreement for Game Porting Toolkit" shipped as [D3DMetal/4.0/License.pdf](https://github.com/Sikarugir-App/Sikarugir/blob/main/D3DMetal/4.0/License.pdf) (git blob `e237f52` matches the copy we inspected) [V]:
  - §2A(i) limits *use* to "developing, testing, or evaluating video games".
  - §2A(iii) allows distribution "solely for non-commercial purposes".
  - §2C allows the Framework to be distributed separately only "in its entirety".
  
  Whether a free, open-source launcher that end users play games through falls within §2A(i) is a legal question we cannot settle here [I]. Until the licensing doc decides, the conservative policy stays: keep D3DMetal out of our runtime archives, have the CX lane provide only the hook, and let the user import GPTK.

## 9. Prototype on this Mac (2026-11-01)

**Download, verification and extraction were done** [V]:

```sh
DEV="$HOME/Library/Application Support/wintomac-dev"
mkdir -p "$DEV/downloads/wine-devel-11.21" "$DEV/runtimes/wine-devel-11.21" "$DEV/prefixes"
curl -sSL -o "$DEV/downloads/wine-devel-11.21/wine-devel-11.21-osx64.tar.xz" \
  https://github.com/Gcenx/macOS_Wine_builds/releases/download/11.21/wine-devel-11.21-osx64.tar.xz
#  -> HTTP 200, 225,612,636 bytes, 5.72 s wall (~39.5 MB/s)
shasum -a 256 .../wine-devel-11.21-osx64.tar.xz
#  -> 9909b486657e10ab66c7279371ae1f990345b596b3b1b3a0cf21f28af24fa0ce
#     (matches GitHub's asset "digest" field, via gh api .../releases/tags/11.21)
tar -tJf ... | grep -E '^/|\.\./'   # -> nothing (safe paths)
tar -xJf ... -C "$DEV/runtimes/wine-devel-11.21"   # 11.51 s wall; 866 MB on disk
```

*Fact-check re-run (2026-11-01):* the file is still 225,612,636 bytes and `shasum -a 256` still gives `9909b486…a0ce`, matching the GitHub asset digest [V]. The extracted tree contains `i386-windows` (829 files), `x86_64-windows` (751) and `x86_64-unix`, plus `GStreamer.framework` 1.28.1.1 (from its Info.plist) [V].

For comparison only, I also downloaded the Sikarugir engine into the session scratchpad (not the dev dir). Its sha256 is `67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e`, which matches the GitHub digest [V]. I used it only for the static checks in §4.

*Cross-check note (00-digest):* a later session (topic 02's fact-check) **did** execute this same `wine-devel-11.21` on the dev Mac: `dxdiag` with `WINEDEBUG=trace+d3d_shader,trace+d3d` ran, logged `MoltenVK version 1.4.0`, and reported FL 9_3 for wined3d (02 §8). Its throwaway prefix was deleted, which matches the empty `prefixes/` dir (mtime 18:03). So the binary does run under Rosetta here; the timings below were still never recorded.

**Running Wine was blocked (in this session).** The first command to execute the downloaded `wine` binary was denied by the session's permission classifier with the reason "[Code from External]". As instructed, I did not try to work around that. **Not yet measured:** `wine --version`, `wineboot -u`, `cmd /c echo ok`, `reg query`, the timings, and the Rosetta first-run translation cost. The prefix `prefixes/research-test` was **not** created. To finish the prototype, run this as the user or grant permission:

```sh
DEV="$HOME/Library/Application Support/wintomac-dev"
W="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine"
export PATH="$W/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export WINEPREFIX="$DEV/prefixes/research-test"
export WINEDEBUG=fixme-all            # keep err/warn, drop fixme noise
time wine --version                   # expect: wine-11.21
time wineboot -u                      # first run creates the prefix; includes Rosetta AOT translation
wineserver -w
time wine cmd /c echo ok              # expect: ok
time wine reg query 'HKLM\Software\Microsoft\Windows NT\CurrentVersion'   # expect ProductName / CurrentBuild values
wine 'C:\windows\syswow64\cmd.exe' /c echo ok32                         # proves new-WoW64 32-bit path
wineserver -k; time wine cmd /c echo ok                                # cold wineserver start
```

My predictions, all [I] and unmeasured (unverified):
- `wine --version` prints `wine-11.21`; the binary embeds that string [V].
- The first `wineboot -u` takes tens of seconds, because Rosetta translates about 300 MB of code ahead of time and caches it in `/var/db/oah`. Later runs should be much faster.
- Expect harmless `err:` lines about missing optional host libraries.

## 10. How existing front-ends structure prefixes and launches

| Front-end | Prefix location and metadata | Runtime | Launch |
|---|---|---|---|
| **Whisky** (archived) [V] | `~/Library/Containers/com.isaacmarovitz.Whisky/Bottles/<id>/`, which is the WINEPREFIX, plus `Metadata.plist` (settings) and `BottleVM.plist` (bottle list) | One global WhiskyWine in `~/Library/Application Support/com.isaacmarovitz.Whisky/Libraries/Wine` | `wine64 start /unix <exe>` with env built per bottle (below) |
| **CrossOver** [V via Heroic source, S docs] | `~/Library/Application Support/CrossOver/Bottles/<name>/` with `cxbottle.conf`; relocatable through `CX_BOTTLE_PATH` | Bundled in `CrossOver.app/Contents/SharedSupport/CrossOver` | `bin/wine --bottle <name> --cx-app <exe>`, or the `CX_BOTTLE` env var ([CodeWeavers CLI doc](https://support.codeweavers.com/how-do-i-run-an-application-using-the-command-line)) |
| **Heroic 2.22.x** (mac) [V] | Per-game WINEPREFIX, or a CrossOver bottle via `CX_BOTTLE` | Downloads Gcenx macOS_Wine_builds, Gcenx GPTK, or the Heroic wine-crossover mirror; can also use installed CrossOver (`src/backend/wine/manager/downloader/constants.ts`) | Sets `WINEMSYNC=1` (plus `WINEESYNC=1` for the GPTK "toolkit" type), `ROSETTA_ADVERTISE_AVX=1` for toolkit, `MTL_HUD_ENABLED`, and `WINEDLLOVERRIDES=winemenubuilder.exe=d` (`src/backend/launcher.ts`) |
| **Mythic 0.6.0** (2025-12-27, GitHub pre-release) [V] | Swift app managing per-game containers | Own engine, a CrossOver 24.0.7 fork derived from WhiskyWine | Similar to Whisky |
| **Sikarugir / Porting Kit** [V/S] | **One `.app` wrapper per game**: engine, prefix and Frameworks inside the bundle, Wineskin model. Porting Kit added Sikarugir engines in Nov 2025 ([Paul the Tall](https://www.paulthetall.com/new-porting-kit-has-landed-including-arm-version-for-apple-silicon/)) | Engines from `Sikarugir-App/Engines` plus Template frameworks (~96 MB, `Template-1.0.24`) | `wineskinlauncher` compatibility mode [V, Engines release note] |
| **Bridgeplay / NotProton** [V/S] | Prefixes recorded per build; refuse a prefix created by another build (`refuse_other_build`) | Pins builds by sha256 (dappermint runtimes) | Steam compat-tool style |

Whisky's per-bottle environment comes from `BottleSettings.swift` [V]:
- DXVK: `WINEDLLOVERRIDES=dxgi,d3d9,d3d10core,d3d11=n,b`, plus `DXVK_ASYNC` and `DXVK_HUD`.
- Sync: `WINEMSYNC=1` by default, which also sets `WINEESYNC=1` because, in the source's words, "D3DM detects ESYNC and changes behaviour accordingly".
- Metal and Rosetta: `MTL_HUD_ENABLED`, `METAL_CAPTURE_ENABLED`, `ROSETTA_ADVERTISE_AVX` and `D3DM_SUPPORT_DXR`.

## Recommendations for wintomac

1. **Pin two runtime lanes in a signed-by-hash manifest** (`runtimes.toml`: id, lane, URL, mirror URL, sha256, size, source URLs, licence):
   - **`upstream-11.21`**: https://github.com/Gcenx/macOS_Wine_builds/releases/download/11.21/wine-devel-11.21-osx64.tar.xz, sha256 `9909b486657e10ab66c7279371ae1f990345b596b3b1b3a0cf21f28af24fa0ce`, 225,612,636 bytes (2026-10-31). Default for wined3d, DXVK and vkd3d, for the Steam client prefix bootstrap, and as the dylib provider. *Cross-check (00-digest): superseded in part.* Doc 03 §(d) shows a Steamworks game must run in the **same prefix and Wine build** as the Windows Steam client, and doc 02 makes DXMT (CX lane only) the D3D11 default; CEF also renders on CrossOver 26.x but black on stock Wine 11.0 (03 §a). So the **CX lane is the primary lane and hosts the Steam prefix**; the upstream lane is secondary (non-Steam fallbacks, regression bisection, dylib provider). Re-pin to Gcenx wine-stable 12.0 when it ships (≈2027-01), provided it bundles GStreamer like the 11.20+ devel builds.
   - **`cx-11.0-sikarugir-r1`**: https://github.com/Sikarugir-App/Engines/releases/download/v1.0/WS12WineSikarugir11.0_1.tar.xz, sha256 `67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e`, 167,322,744 bytes (2026-10-01). Lane for D3DMetal, DXMT and msync. Run it with `DYLD_FALLBACK_LIBRARY_PATH` pointing at the upstream runtime's `lib/`, which has to be validated (unverified). **Gate shipping on obtaining its corresponding source.** If the source cannot be obtained, switch to `dappermint/winecx-gptk` runtime-v4.8.1 (`Libraries.tar.gz`, 458,712,088 bytes, sha256 `e8b23bafa4e41be6c8ad468581bc92b86758bfd13c6fb4091585a33a4ec257d7`, 2026-10-25) [V]. Its source (`dappermint/winecx@wine1119`) and CI are public, but neither repo declares a licence file, so confirm LGPL terms with the author before mirroring.
2. **Mirror every pinned binary together with its exact source tarball, recipe and patches** in a wintomac GitHub release (`runtime-<id>`). Use the mirror as the primary URL and upstream as the fallback. Verify sha256 before extracting and reject archives with absolute or `..` paths.
3. **Prefix model:**
   - `~/Library/Application Support/wintomac/{runtimes/<id>/ (read-only), addons/, prefixes/<prefix-id>/, logs/}`.
   - Each prefix carries `wintomac-prefix.toml` recording runtime id, lane, Wine version and creation date. Refuse to run a prefix under a different lane or a **lower** Wine version without an explicit "migrate" (`wineboot -u` plus backup).
   - Always use 64-bit (new WoW64) prefixes and never `WINEARCH=win32`.
   - Default to one prefix per game. Use a shared "store client" prefix for Steam.
4. **Launch contract in Rust:**
   - Spawn `<runtime>/bin/wine <exe>` directly rather than `start /unix`, so we keep the PID and can wait for exit.
   - Manage one `wineserver` per prefix (`-w` to wait, `-k` to stop).
   - Base environment: `WINEPREFIX`, `WINEDEBUG=-all` (switch to `fixme-all` when logging), and `WINEDLLOVERRIDES` that always contains `winemenubuilder.exe=d`.
   - CX lane only: `WINEMSYNC=1`, plus `WINEESYNC=1` when D3DMetal is selected.
   - Per-recipe flags: `ROSETTA_ADVERTISE_AVX=1` and `MTL_HUD_ENABLED`.
   - Capture stdout and stderr per launch.
5. **Addons:** keep shared wine-mono and wine-gecko keyed by version in `addons/` and link them into runtimes. Lazy-install gecko. Disable both during the first `wineboot` for fast prefix creation.
6. **Plan for Rosetta's end now.**
   - Track CrossOver 27 ARM64 and the `cross-architecture-support` entitlement.
   - Budget for a paid Apple Developer team in 2027 if an ARM64+FEX runtime is to ship.
   - Re-test both lanes on macOS 27 and 28 betas.
7. **Finish the prototype** with the §9 script, then add CI smoke tests per pinned runtime:
   - The runtime creates a window, not just `wine --version`; the winecx-gptk README notes that `--version` passes on broken builds.
   - Media Foundation decoders work.
   - `syswow64` 32-bit `cmd` works.

## Open questions

1. Can Gcenx publish (or point to) the exact source and patches behind `WineSikarugir 11.0_1`? Is it the unmodified `crossover-sources-26.x` drop?
2. Will the user accept a **paid Apple Developer team** (about $99/yr) to sign a future ARM64+FEX loader, since ad-hoc signing cannot carry `cross-architecture-support`?
3. Should the default upstream runtime track **devel** builds (newest fixes, self-contained) or **stable** builds (11.0 now needs a system GStreamer `.pkg`; 12.0 expected around January 2027)?
4. Does the Sikarugir engine work standalone when given the Gcenx 11.21 `lib/` dylibs, or do we need the Sikarugir Template frameworks (with their own licence check)?
5. Does the Windows Steam client (CEF `steamwebhelper`) render correctly on upstream 11.21? The winecx-gptk README describes a black-layer bug that needed a winemac CALayerHost patch. This decides which lane hosts Steam (topic 03).
6. Should wintomac accept a tiny-community runtime (dappermint, 8 stars) for its clean provenance, or wait until we can build CrossOver sources in our own CI (a reversal of the "no building from source" decision)?
7. How much does msync actually gain versus upstream on real titles under Rosetta? This needs benchmarks once execution is permitted.
8. The GPTK licence permits non-commercial redistribution (§2A(iii), §2C) but limits use to "developing, testing, or evaluating video games" (§2A(i)). Does that allow an open-source launcher to auto-download D3DMetal for end users? This needs a licensing decision, not more research.

## Fact-check log

Independent check on 2026-11-01 by a second agent, using the GitHub API (`gh`), the WineHQ GitLab API, `curl -I` on CodeWeavers' media server, the CodeWeavers blog RSS feed, WebFetch and WebSearch. I also ran local `shasum`, `nm`, `otool`, `codesign` and `du` on the downloaded archives. **I did not execute any Wine binary.** The earlier attempt was blocked by the permission system, and running third-party binaries is out of scope for a fact-check, so all runtime measurements in §9 are still **(unverified)**.

| # | Claim | Verdict |
|---|---|---|
| 1 | wine-11.0 tagged 2026-01-13; wine-11.21 tagged 2026-10-30 | **Confirmed** (GitLab tags API). There are no 11.0.x maintenance tags or tarballs yet (dl.winehq.org/wine/source/11.0/). |
| 2 | 11.0 ANNOUNCE: new WoW64 fully supported, `win32` prefixes deprecated, `wine64` removed, syswow64 path | **Confirmed.** I corrected the quote to "essentially has feature parity". |
| 3 | Gcenx `wine-devel-11.21` asset: URL, 225,612,636 bytes, sha256 `9909b486…a0ce`, 2026-10-31 | **Confirmed**, both by the API digest and a local `shasum` re-run. |
| 4 | Gcenx keeps 14 releases; `10.0` returns 404; wine-stable `11.0_1` needs a system GStreamer `.pkg` | **Confirmed.** I added that the release list has gaps (11.11, 11.12 and 11.19 missing) and that only 11.20+ bundle GStreamer (11.16–11.18 still required the 1.28.5 pkg). |
| 5 | Sikarugir `WS12WineSikarugir11.0_1`: 167,322,744 bytes, sha256 `67e29fb3…200a0e`, 2026-10-01; latest commit 2026-10-14 "Remove anything incompatible with d3dmetal-4.0b3" | **Confirmed** (API digest, local `shasum`, commits API). EngineList head is `WS12WineSikarugir11.0_1`. |
| 6 | Static binary checks in §4 (`_macdrv_functions`, `CX_APPLEGPTK_LIBD3DSHARED_PATH`, `WINEMSYNC`/`msync_init`, `winemetal.dll`, no `i386-unix`, x86_64 ad-hoc, minos/sdk, mono/gecko versions) | **Confirmed** by re-running `nm`, `grep -a`, `otool` and `codesign` on both trees. Extracted sizes were **corrected**: 866 MB became ≈851 MiB, 515 MB became ≈498 MiB, and mono 101 MB became 86 MiB (allocated). |
| 7 | dappermint `winecx-gptk` runtime-v4.8.1, sha256 `e8b23baf…57d7`, 8 stars, CX 26.3 on Wine 11.19 | **Confirmed.** Added: no licence file in either repo; source branch `wine1119` @ `9f3f644`. |
| 8 | CrossOver 26.0.0 (2026-02-10: Wine 11.0, D3DMetal 3.0, DXMT 0.72, mono 10.4.1) … 26.3.0 (2026-07-21); source 26.3.0 = 149,054,023 bytes; older drops resolve | **Confirmed** (changelog, `curl -I`). 26.3.0 is still the latest; 26.3.1, 26.4.0 and 27.0.0 source URLs return 404. |
| 9 | CrossOver 27 (Apple Silicon only, Sonoma+, no 32-bit, ARM64, early 2027); ARM64 preview needs macOS 26.5+ | **Confirmed, with a citation fixed.** The Mac ARM64 preview is from the 2026-07-31 post, not the 2025-11-06 post (which covers Linux). Added: no D3DMetal and ARM64 DXMT in the preview. |
| 10 | Rosetta: full support through macOS 27, games subset in 28 (MacRumors 2025-06-10); macOS 26.4 warns at launch (9to5Mac 2026-02-16) | **Confirmed** against both articles and CodeWeavers ("largely discontinued with macOS 28"). |
| 11 | `com.apple.developer.cross-architecture-support` is paid-teams-only; `-unmanaged` variant cannot be provisioned; FB25187024 | **Confirmed** (Apple forums threads 845976 and 852591, Quinn's replies, Sep–Oct 2026). |
| 12 | Whisky dead and archived 2025-05-11; frankea fork has 1008 stars, app-v3.7.0 2026-08-30 | **Confirmed.** Archive date reworded to "last push", since the API does not expose the archive date. |
| 13 | D3DMetal licence: "can not be used for commercial ports" | **Upgraded from [S] to [V], with nuance added.** Licence §2A(iii) and §2C allow non-commercial redistribution of the whole Framework, and §2A(i) limits use. See §8 and Open question 8. |
| 14 | Supporting claims: Wine 11.21 addons.c pins mono 11.3.0 / gecko 2.47.4; wine-staging v11.21 has no sync patchset; Heroic 2.22.x env vars; DXMT guide wording; wine-msync | **Confirmed.** Heroic is at v2.22.4 (2026-10-15). Added that wine-msync was last pushed 2024-08-13. |

**Not checked, left as originally tagged:** the Porting Kit November 2025 Sikarugir integration, the Kegworks→Sikarugir rename article, Bridgeplay's `refuse_other_build`, and the Whisky `BottleSettings.swift` details. **Still (unverified):** all §9 runtime predictions (`wine --version`, `wineboot` timings, Rosetta AOT cost) and whether the Sikarugir engine runs with Gcenx 11.21's `lib/` via `DYLD_FALLBACK_LIBRARY_PATH`.
