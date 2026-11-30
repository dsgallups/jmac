# 04: Linux-only x86_64 games on Apple Silicon macOS

- **Status:** Research. Nothing here has been prototyped (this topic did not ask for a prototype).
- **Date:** 2026-11-01. Dev host: M4 Max, 48 GB, macOS 26.6.
- **Scope:** Games that ship only as x86_64 (or i386) Linux ELF binaries, with no Windows build. Wine can't run them. Games that also have a Windows build go through the main Wine pipeline (docs 01 to 03). Games with a native macOS build run natively.
- **Labels:** **[V]** means verified against the cited source (fetched 2026-11-01). **[I]** means my inference or estimate.
- **Fact-checked 2026-11-01** by an independent reviewer. Corrections are applied in place and marked "(fact-check)". The log is at the end.

## TL;DR

1. **The problem is tiny.** On 2026-11-01 I sampled 7,637 of Steam's ~27,050 Linux-tagged games, including all of the 2,900 most relevant ones. **Only 3 are Linux-only**: a VR video player and two titles with 0 reviews. That works out to about 15 Linux-only Steam titles in total (≈0.06% of Linux titles; 95% CI about 0.01 to 0.16%), and about 0% by playtime (§1). **[V for the sample, I for the extrapolation]** (fact-check: totals reproduced exactly. An independent re-sample of 1,100 rows found one more Linux-only title, a Steam Frame-native VR app released 2026-09-28. Revised estimate ≈15 to 20.)
2. **The tech exists and is moving fast.** In October 2026 an open-source project, **steamac** (Apache-2.0), shipped Valve's ARM64 SteamOS in a libkrun microVM on Hypervisor.framework. Its stack is Venus, then virglrenderer, then KosmicKrisp or MoltenVK on Metal. FEX handles x86, with *hardware* TSO. Sound goes to CoreAudio, and controllers are forwarded from GameController.framework. It reports a native-Linux x86_64 OpenGL game (American Truck Simulator) running under FEX and zink. **[V]** ([repo](https://github.com/fxgl/steamac), [wiki](https://github.com/fxgl/steamac/wiki))
3. **Rosetta-for-Linux can't be the CPU translator for a GPU-accelerated VM.** Rosetta only runs inside Virtualization.framework (VZ). VZ gives Linux guests no 3D GPU. Rosetta refuses to run under libkrun, and getting around that is a DMCA risk. **[V]** ([study, Mar 2026](https://tnk4on.github.io/libkrun-rosetta/)) (fact-check: the study is one individual's analysis with a not-legal-advice disclaimer. One 2026 project, **elfuse**, does run Rosetta outside VZ by trapping Rosetta's VZ ioctls. That is the same circumvention the study flags, and elfuse has no GPU either (§2).)
4. **Recommendation:** not in v1. Make it an **experimental later milestone** that *integrates or reuses steamac's stack*, not a home-grown VM. Ship it only if wintomac decides to also offer the "SteamOS VM" path for Windows games (Proton ARM64 + FEX) (§Recommendations).

---

## 1. How many Linux-native Steam games lack a Windows build?

**Method [V]:** I queried the public Steam store search on 2026-11-01:
`store.steampowered.com/search/results/?os=linux&category1=998&infinite=1&ignore_preferences=1`.
Each result row carries the store's platform icons (`win`/`mac`/`linux`).

- Linux-tagged "Games": **27,050**. All "Games": 197,944. Mac-tagged: 34,472. These counts include unreleased and "coming soon" pages, so treat the denominators as rough.
- **Top 2,900 by relevance** (complete pages): 2,332 are `win+mac+linux`, 567 are `win+linux`, and **0 are Linux-only**. One row showed only `win`, which looks like an icon glitch.
- **Tail sample** (100 rows every 500 positions, from position 3,000 to the end; 4,850 rows, 4,849 unique):
  - 3,112 are `win+mac+linux`, 1,714 are `win+linux`, and 20 show `win` only, which are icon glitches.
  - **3 unique apps are Linux-only:** "CINEVEO - VR Cinema" (app 364380, 72 reviews, a VR video player rather than a game), "Mo" (1488400, 0 reviews) and "Mini Chess" (5311410, 0 reviews).
- **Fact-check re-run [V]:**
  - The three totals (27,050 / 197,944 / 34,472) reproduced exactly on 2026-11-01.
  - `api/appdetails` confirms all three apps above as `linux: true`, `windows: false`, `mac: false`.
  - A fresh sample of 11 pages (starts 0, 100, 200, 1000, 2000, then 5250 to 26950, offset from the author's rows) gave 1,100 rows. The top 500 had 0 Linux-only titles. The 600 tail rows had 2: "Mo" again and a new one, **"Arcturus Vision Gaussian XR"** (app 3977540, released 2026-09-28). Its store text says it runs "natively on Steam Frame".
  - [I] Steam Frame-native titles are a new, growing source of "Linux-only" apps. They are mostly VR and probably ARM64 builds (unverified), and both points make them irrelevant on a Mac.
- **Extrapolation [I]:**
  - 3 / 4,849 ≈ 0.06% of the 24,050 tail titles is **≈ 15 Linux-only "games" on all of Steam**. The Poisson 95% interval on 3 hits gives about 3 to 44, which is ≈ 0.01 to 0.16% of Linux titles.
  - Pooling the fact-check sample (4 unique hits in about 5,450 tail rows) gives ≈ 18, with a 95% interval of about 5 to 45. So the estimate is **≈ 15 to 20**, and the conclusion is unchanged.
  - Those titles have almost no reviews, so their share of players or playtime is effectively 0.
  - Caveat: relevance ordering shifts slightly between requests (one duplicate row), so this is a stratified sample, not a census.
- Data: a scratch TSV, not committed. To reproduce, re-run the query above at about 1 request per 6 s, because Steam returns HTTP 429 after about 30 fast requests.

**Interpretation [I]:**
- On Steam, a Linux build is almost always an *extra* platform added to a Windows release. Studios target Windows first, and many add Linux for the Deck or SteamOS.
- So the set of "Linux-only" games is effectively:
  - (a) a handful of obscure Steam titles;
  - (b) itch.io, GOG or Humble Linux-only builds, and old Loki or LGP ports;
  - (c) open-source games and source ports.
  - Category (c) is better served by building natively for macOS than by emulating Linux.
- Even when a native Linux build exists, **the Windows build is usually the better target on a Mac**. It gets D3DMetal/DXMT, our recipe database and ProtonDB data, while a Linux build would take a VM, FEX and Vulkan-over-Venus.
- Rule for wintomac: **macOS-native build, then Windows build via Wine, then Linux build via VM**, in that order.

## 2. Why this is hard (constraints)

- **A Linux ELF needs a Linux kernel ABI.** ~~No maintained project translates Linux syscalls on Darwin.~~ (fact-check: **wrong as of 2026.** Several new projects translate Linux syscalls per process on Hypervisor.framework, but none of them offers GPU, DRM or display support.)
  - `noah` ("Bash on Ubuntu on macOS", Hypervisor.framework syscall translation) is archived. Its last push was 2020-06-09. **[V]** ([GitHub API](https://github.com/linux-noah/noah))
  - **New in 2026 (fact-check) [V]:**
    - [**elfuse**](https://github.com/sysprog21/elfuse) (Apache-2.0, created 2026-05-04, last push 2026-10-25, about 280 stars) runs aarch64 Linux ELFs on HVF and x86_64 Linux ELFs through Apple's Rosetta hosted in its VM. It does this by trapping Rosetta's VZ ioctls `CHECK`, `CAPS` and `ACTIVATE` (`docs/internals.md`). Its stated limits: no namespaces or cgroups, at most 64 threads, synthetic `/dev` and `/proc`, and no GPU.
    - [Carrick](https://carrick-website.pages.dev/blog/introducing-carrick) started in May 2026; its self-reported LTP pass rates are 34% for memory management and 38% for IPC.
    - [hyper-linux](https://github.com/zw3rk/hyper-linux) (2026-02) does the same for aarch64 binaries.
    - **[I]** All of these are CPU-only and still early. They are no path for 3D games, and the Rosetta ioctl spoofing carries the legal risk noted in §3.3.
  - box64 needs a Linux host with native libraries ("64-bit little-endian host system required"), and there is no Darwin port. **[V]** ([box64](https://github.com/ptitSeb/box64), v0.4.4, 2026-08-02)
  - FEX runs Linux ELF binaries only on Linux hosts. Its ARM64EC/WOW64 builds are Wine-on-ARM modules for Windows code, not a Darwin port. **[V]** ([FEX README](https://github.com/FEX-Emu/FEX))
  - So a **Linux VM** is required for GPU-accelerated games. **[V/I]**
- **x86 to ARM64 CPU translation is needed inside the guest:** FEX, box64, or Rosetta-for-Linux.
- **Memory ordering.**
  - x86 code expects TSO. Without hardware TSO, FEX emulates it with atomics or LRCPC "at steep performance cost". FEX uses hardware TSO when the kernel exposes it. **[V]** ([FEX 2306](https://fex-emu.com/FEX-2306/))
  - Apple Silicon exposes TSO through the IMPDEF bit `ACTLR_EL1`. An Apple engineer noted in 2024 that this bit "is not exposed for writing on Virtual Machines on all versions of MacOS". **[V]** ([LKML](https://lore.kernel.org/lkml/20240502001035.41083-1-zayd_qumsieh@apple.com/))
  - Current HVF lets the guest write it. Both steamac and libkrunfw ship the Asahi TSO patches, and these turn on only when a read-back test shows the bit sticks (§3.1). **[V for shipped code, I for "works on macOS 26.6"]**
- **Page size.** x86 games assume 4K pages, while macOS uses 16K. Under HVF the guest kernel can use 4K pages; steamac's kernel uses "4K pages, 16K blob-node alignment". **[V]** (steamac README, `guest/kernel/`)
- **GPU.** The guest needs a paravirtual GPU that ends up on Metal. The only mature route is Mesa **Venus** (Vulkan serialised over virtio-gpu), then host virglrenderer, then a Vulkan-on-Metal driver. OpenGL in the guest = **zink** on top of Venus. **[V]**

## 3. Options evaluated

### 3.1 libkrun / krunkit (Hypervisor.framework) + Venus to MoltenVK/KosmicKrisp. **Viable, best option**

**Versions:**
- libkrun **v1.19.7** (2026-10-22). `main` is now an incompatible 2.0 API; production users should take `stable-1.19.x`.
- libkrunfw **v5.6.2** (2026-09-25). Its kernel is 6.12.x.
- krunkit **v1.3.2** (2026-07-03) needs macOS 14+.
- Lima ≥ 2.0 has an *experimental* `vmType: krunkit` with Venus.

**[V]** Sources: [libkrun](https://github.com/libkrun/libkrun), [libkrunfw](https://github.com/libkrun/libkrunfw), [krunkit](https://github.com/libkrun/krunkit), [Lima krunkit](https://lima-vm.io/docs/config/vmtype/krunkit/). Release dates are from the GitHub API. (fact-check: libkrunfw and krunkit moved from `containers/` to the `libkrun` org, and the old URLs redirect. libkrunfw v5.6.2 pins `linux-6.12.109`. libkrun `main` is `2.0.0-dev`, and its README says it "will not be backwards compatible with the 1.x API/ABI".)

**What upstream libkrun 1.19.7 gives you [V]** (from `include/libkrun.h` and the source tree):
- virtio-gpu with Venus (`VIRGLRENDERER_VENUS`), and a pluggable display backend:
  - `krun_add_display` (up to 16 scanouts), EDID, DPI and refresh rate;
  - `krun_set_display_backend` (callback struct; the only example is GTK).
- virtio-input with host-supplied config and event providers (`krun_add_input_device`).
- virtio-snd (`krun_set_snd_device`), but the **only audio backend upstream is PipeWire** (`src/devices/src/virtio/snd/audio_backends/pipewire.rs`), so there is **no CoreAudio** upstream.
- virtio-fs, virtio-net (gvproxy or passt), vsock, and balloon free-page reporting. VMs over 64 GB are supported on macOS (1.19.5).
- libkrunfw patches 0014 to 0017 add Asahi's `PR_SET_MEM_MODEL` / Apple-TSO control "for libkrun on macOS" (`ARM64_MEMORY_MODEL_CONTROL=y`).

**What a gaming product still has to add.** steamac's carried patch set is the evidence **[V]** (repo `host/libkrun/patches`, commit 8b2eb6a, 2026-11-01T21:55Z; fact-check: the doc had said 2026-11-02). It carries 19 libkrun patches **on top of libkrun v1.19.6, not 1.19.7** (README `host/libkrun/` row; one patch masks SME on M4), including:
- a CoreAudio virtio-snd backend and runtime audio API, with up to 12 PCM channels;
- `SET_SCANOUT_BLOB` and runtime display resize;
- signalling Venus fences and mapping Venus blobs through virglrenderer on macOS;
- running vCPUs and the GPU worker at user-interactive QoS;
- VM pause and resume.

It also maintains:
- a **forked MoltenVK** (UTM's geometry-shader branch plus about 25 fixes for zink, DXVK and vkd3d-proton over Venus);
- **KosmicKrisp from Mesa main plus 6 open MRs** and its own patches;
- a guest Mesa with a zink backport. Without that backport, GL games draw with stale vertex formats, because Venus on Metal lacks `VK_EXT_vertex_input_dynamic_state`.

This is a big, fast-moving integration surface. **[I]**

**Host Vulkan driver:**
- KosmicKrisp is Mesa's Vulkan-on-Metal-4 driver from LunarG. It is Vulkan 1.4 conformant (Phoronix, 2026-10-03), needs macOS 26+, runs on Apple Silicon only, and is shipped in the LunarG SDK. **[V]** ([Mesa docs](https://docs.mesa3d.org/drivers/kosmickrisp.html), [Phoronix](https://www.phoronix.com/news/KosmicKrisp-Vulkan-1.4-2026), [LunarG SDK 1.4.357.0, 2026-07-28](https://lunarg.com/lunarg-releases-vulkan-sdk-1-4-357-0/)) (fact-check: the Phoronix piece does not state the macOS or SDK details. Mesa's docs give "macOS 26 and up", and the LunarG SDK notes cover SDK shipping.)
- steamac makes KosmicKrisp the default on macOS 26+ and measures it faster than MoltenVK (§6). **[V]** (fact-check: its README contradicts itself. The intro calls MoltenVK the default and KosmicKrisp "an experimental alternative", while the "Vulkan driver" section says KosmicKrisp is the default where available.)

### 3.2 muvm + FEX (Asahi Linux's Steam approach). **Not usable on a macOS host as-is**

- muvm **0.7.0** (2026-10-13) links libkrun and sets up FEX `binfmt_misc` in the guest. Its GPU path is **DRM native context**, listed as asahi, freedreno or amdgpu, and not Venus. **[V]** ([muvm](https://github.com/AsahiLinux/muvm))
- Its display uses an X11 bridge to the *host's* X server, and its audio uses a PipeWire/Pulse bridge to the *host's* PipeWire (0.6/0.7 release notes). macOS has neither. **[V]**
- Conclusion **[I]:** muvm's design ("run host programs in a 4K-page VM") assumes a Linux host. We should borrow its *ideas*:
  - FEX `binfmt_misc` setup;
  - FEX rootfs overlays as erofs (`-f`);
  - its guest init.
- Asahi itself (native Linux, not macOS) reports Control "runs well" and indies at full speed. AAA titles "don't hit 60fps", and most games need 16 GB (2024-10-10). That is the upper bound for "VM + FEX on Apple GPU". **[V]** ([Asahi blog](https://asahilinux.org/2024/10/aaa-gaming-on-asahi-linux/))

### 3.3 Virtualization.framework + Rosetta for Linux (`VZLinuxRosettaDirectoryShare`). **CPU yes, GPU no**

- Rosetta for Linux is exposed to VZ guests through `VZLinuxRosettaDirectoryShare`. **[V]** ([Apple](https://developer.apple.com/documentation/virtualization/vzlinuxrosettadirectoryshare))
- When the Rosetta share is mapped, the whole VM runs in TSO mode. **[V, secondary]** ([threedots](https://threedots.ovh/blog/?p=447))
- **GPU:** VZ gives Linux guests only a 2D `VirtioGPU` device. macOS guests get Metal; Linux guests do not. WWDC26 (macOS 27) adds USB passthrough (Accessory Access) and **custom virtio devices** (`VZCustomVirtioDevice`, with queues and notifications), but nothing about Linux GPU. **[V]** ([WWDC26-224](https://developer.apple.com/videos/play/wwdc2026/224/))
- **Could a custom virtio device carry Venus? [I]** Unlikely. Venus needs host-visible blob memory mapped into guest physical space (virtio shared-memory regions), and the session shows no shared-memory mapping API. Treat it as an open question to re-check against the macOS 27 SDK headers.
- **Rosetta outside VZ:** Rosetta checks for VZ with undocumented ioctls and a challenge-response. It fails under libkrun ("Rosetta is only intended to run on Apple Silicon with a macOS host"). The study concludes it "cannot be legally integrated into libkrun", and libkrun upstream removed an earlier hack. **[V]** ([study, Mar 2026](https://tnk4on.github.io/libkrun-rosetta/))
- **Lifetime:** Rosetta 2 stays fully available through macOS 27. After that, only a subset for "older unmaintained gaming titles" remains. **[V]** ([MacRumors, 2025-06-10](https://www.macrumors.com/2025/06/10/apple-to-phase-out-rosetta-2/))
  - Intel binaries in **Linux VMs** reportedly stay supported in macOS 28. **[V, secondary only]** ([iDrop News, 2026-02-17](https://www.idropnews.com/?p=259978))
  - (fact-check: MacRumors does not mention Linux VMs. An Apple engineer [distinguishes](https://developer.apple.com/forums/thread/787530) Rosetta for Linux VMs from the macOS translation environment, but I did not find Apple's own text promising support beyond macOS 27, so that part is unverified.)
- **Verdict [I]:** A VZ + Rosetta VM can only run Linux games on llvmpipe, which means software GL. That is acceptable for 2D or pixel-art games and nothing else. It might be worth a "lite" fallback, but not as the main path.

### 3.4 Lima / UTM / OrbStack

| Tool (version) | Hypervisor | Guest 3D | x86 | Verdict |
|---|---|---|---|---|
| **Lima** 2.2.1 / 2.3.0-rc.0 (2026-10-30) | VZ, QEMU, or **krunkit** (experimental) | Venus with krunkit only | Rosetta (vz) or QEMU/FEX in guest | Dev and test harness only. No game window, audio or controller story. **[V/I]** ([Lima krunkit](https://lima-vm.io/docs/config/vmtype/krunkit/)) |
| **UTM** 5.0.8 (2026-10-17) | QEMU (HVF) or VZ | Venus, Vulkan 1.3 (5.0.0+), with KosmicKrisp selectable (macOS 26+). The CoreGL backend gives GL 4.1 but "does not support Vulkan or DirectX". Linux Vulkan *desktop* rendering is still broken. ~~"DXVK does not work"~~: fact-check says stale, because 5.0.2 "Added geometry shaders support to MoltenVK to enable DXVK" (#7575). | QEMU TCG or Rosetta (VZ) | A general VM manager, not embeddable as a game runner. **[V]** ([UTM 5.0.8 notes](https://github.com/utmapp/UTM/releases/tag/v5.0.8)) |
| **OrbStack** | VZ-based **[I]** | None. "does not currently support running graphical Linux apps by default" | Rosetta | Not viable for games. **[V]** ([docs](https://docs.orbstack.dev/machines/)) |

### 3.5 box64

- box64 is Linux-only (§2). Inside a guest it is a possible alternative to FEX.
- **[I]** FEX is the better choice for us:
  - Valve ships and funds FEX for SteamOS ARM64 / Steam Frame. Valve's docs list "x86 (32-bit and 64-bit) via FEX". **[V]** ([GamingOnLinux, 2026-01-15](https://gamingonlinux.com/2026/01/valves-documentation-highlights-the-different-ways-standalone-games-run-on-steam-frame))
  - Proton 11.0-1 beta 3 (2026-05-13) "Updated to FEX-2605". **[V]** ([GOL, 2026-05](https://www.gamingonlinux.com/2026/05/proton-11-0-1-beta-3-brings-fex-upgrades-for-linux-arm64-like-the-steam-frame/)) (fact-check: the doc had said "FEX 2604 or later".)
  - Valve's [Steam Frame compatibility page](https://partner.steamgames.com/doc/steamhardware/steamframe/compatibility) (primary source) says "x86 (32-bit and 64-bit) via FEX". It also recommends that most developers ship one build, "running Windows x86 via Proton and FEX". That supports §1's ranking. **[V]**
  - FEX releases roughly monthly; there were no 2602 or 2606 tags. The latest is **FEX-2610**, 2026-10-07. **[V]**
- Keep box64 as a per-game fallback; muvm already supports `--emu box`.

### 3.6 steamac: prior art that already does all of this

**Project facts [V]:**
- Repository created 2026-10-04, at **v1.9.7** on 2026-11-01. It has about 1.2k stars, Apache-2.0 licence, and about 323 commits, under the GitHub account `fxgl`.
- It downloads Valve's signed ARM64 SteamOS (Steam Frame) RAUC bundle after the user accepts Valve's EULA. The release DMG is Developer-ID signed. ([README](https://github.com/fxgl/steamac), [wiki](https://github.com/fxgl/steamac/wiki))

**Stack [V]:**
- **CPU:** libkrun on HVF, guest Linux 7.2.9 with the Apple TSO patches, so FEX turns on hardware TSO instead of emulating barriers.
- **x86 code:** FEX, with Venus ICDs for aarch64, x86_64 and i386, so translated code reaches the GPU.
- **Games:** Windows titles through Proton 11 ARM64. Native Linux x86_64 titles through FEX inside the Steam Linux Runtime.
- **Display:** gamescope in the guest, scanned out to a Mac window. Resolutions run from 1280×800 to 3840×2160, with Retina and optional MetalFX upscaling.
- **Audio:** CoreAudio, with about **65 ms** latency on built-in speakers.
- **Controllers:** GameController.framework is mapped to guest uinput pads over virtio-console. DualSense goes through uhid, which gives touchpad, gyro and adaptive triggers. Rumble is forwarded, with up to 4 players.
- **Other:** clipboard sharing, suspend (`krun_pause`), and gvproxy NAT.
- **Requirements:** macOS 15+, about 150 GB sparse disk, and VM RAM defaulting to half of host RAM, capped at 4 to 16 GiB.

**Native-Linux evidence [V]:**
- American Truck Simulator (Linux x86_64, OpenGL 4.6 core through zink) loads a career and renders on both KosmicKrisp and MoltenVK.
- glxgears runs at about 60 FPS.
- Fixes for Dota 2 and CS2 query pools are listed. Both are native-Linux Vulkan titles.

**Maturity caveat [I]:** It is one month old, has a small maintainer base, uses Sentry telemetry by default, and leans heavily on open MRs and forks. It is promising, but the bus-factor risk is high.
- (fact-check [V], GitHub API: about **295 of 323 commits come from one author**, under the names "georgii pl" and "Georgii Plekhanov", so the bus factor is effectively 1.)
- (Crash reports go to the developers' own server `sentry.fxgam.es` and are on by default; the app ships as "FX Steam Launcher". Three releases, v1.9.5 to v1.9.7, came out on 2026-11-01 alone.)

## 4. Graphics inside the guest

- **Vulkan games:** guest Venus, then virtio-gpu, then virglrenderer (Venus), then KosmicKrisp (macOS 26+) or MoltenVK. **[V]**
  - DX12 through vkd3d-proton reaches feature level 12_0 on KosmicKrisp and 11_0 on MoltenVK. Shader Model ≥ 6.2 is unavailable, `logicOp` is unavailable, and there are no sparse 3D textures. **[V]** (steamac wiki)
- **OpenGL games** (most older Linux-native titles: Source 1, ioquake-likes, Unity GL builds): use **zink over Venus**.
  - virgl, the Gallium-over-virtio path, is older and slower. On macOS it bottoms out in GL 4.1 or ANGLE.
  - UTM's own notes recommend the "older VirGL Gallium driver" only for its broken Venus desktop case.
  - Venus + zink is the path that is actually being fixed in 2026. **[V/I]**
- **Shader-compile stutter:** Metal compiles each new pipeline in about **50 to 100 ms**. Metal's disk cache cut one pipeline from 102 ms to 0.95 ms. Stellar Blade's first run spent about 28 min (M1 Max) compiling. We need persistent per-game pipeline caches and a "pre-warm" step. **[V]** (steamac)
- **Experimental alternative:** steamac's "wmtr" context remotes **DXMT** (D3D11 on Metal) out of the guest to the host. It is much faster (§6) but lets guest code run host code as the user. It does nothing for Linux-native GL or Vulkan games. **[V]**

## 5. Audio, input, controllers, display

- **Audio:**
  - Upstream libkrun only has PipeWire. CoreAudio needs steamac's patch (0014/0017) or our own backend. **[V]**
  - About 65 ms output latency is noticeable for rhythm games. Tune period and buffer size, and offer low-latency mode with built-in speakers versus AirPods. Microphone input is untested. **[V/I]**
- **Keyboard and mouse:**
  - Use virtio-input via `krun_add_input_device` (host event provider) **[V]**.
  - Pointer lock and raw mouse deltas have to come from an `NSEvent` / `GCMouse` capture in our host window. **[I]**
- **Controllers:**
  - Map GCController devices to guest uinput, so Steam Input inside the guest sees an Xbox, DS4 or DualSense pad.
  - Use uhid passthrough for DualSense extras. This is the steamac model **[V]**.
  - macOS 27's Accessory Access (USB passthrough) is VZ-only and does not help libkrun. **[V/I]**
- **Display:**
  - Run gamescope in the guest as the compositor, which gives a "one window per game" feel. Use `SET_SCANOUT_BLOB` for zero-copy into a `CAMetalLayer`, with runtime resize. **[V]**
  - Our host side must handle fullscreen spaces, ProMotion/VRR and HDR passthrough. HDR is unverified anywhere. **[I]**
- **Networking:**
  - Use gvproxy NAT (simple) **[V]**.
  - LAN multiplayer discovery inside a NAT'd VM is fragile; steamac's Remote Play relay is opt-in and "not verified end to end". **[V]**

## 6. Realistic 2026 performance

| Workload | HW / driver | Result | Source |
|---|---|---|---|
| Stellar Blade Demo (D3D12, Proton ARM64 + FEX) | M1 Max, KosmicKrisp vs MoltenVK | ~29 FPS vs ~18 FPS | steamac **[V]** |
| Stellar Blade Demo | **M4 Max** | 60 FPS at 1280×800 | steamac **[V]** |
| Death's Door title screen (D3D11) | M1 Max, macOS 27, KosmicKrisp, 6 vCPU / 8 GB | ~41 FPS with DXVK vs ~117 FPS (120 Hz cap) with DXMT-remoting | steamac **[V]** |
| d3d11bench, 100 draws × 16 passes | same | 44 / 50 / 100 FPS (DXVK P11 / DXVK P10 / DXMT) | steamac **[V]** |
| ATS (native Linux, GL 4.6 via zink, FEX) | KK and MoltenVK | renders, no FPS published | steamac **[V]** |
| Xonotic x86_64 under FEX (Asahi *Linux host*, native ctx) | M-series | >130 FPS, VM ≈ native | [slp, Mastodon 2023](https://fosstodon.org/users/slp/statuses/111031658946870639) **[V, secondary, old]** |
| FEX CPU overhead, generic | - | community estimate 10 to 30% slower than native; "50 to 70% of native" in another write-up | [FEX disc.](https://github.com/FEX-Emu/FEX/discussions/5349), [study](https://tnk4on.github.io/libkrun-rosetta/) **[secondary]** |

**Estimate [I]:**
- On an M4 Max, a Linux-native Vulkan or GL indie, or a mid-2010s 3D title, should be playable at 60 FPS at 1080p-class resolutions once shaders are cached.
- The **Venus → Vulkan-on-Metal** layering costs far more than FEX does. The Death's Door gap (41 vs 117 FPS) between Venus/DXVK and DXMT-remoting is a good proxy for the overhead.
- Expect roughly **30 to 50% of what the same game gets through a native-Metal path**, for example its Windows build on D3DMetal or DXMT.
- That is a further reason to prefer the Windows build whenever one exists.
- (fact-check: the 30 to 50% figure has no direct measurement behind it. The DXMT side of the Death's Door comparison was capped at the 120 Hz display. In steamac's other d3d11bench case, 2000 draws × 4 passes, the Venus/DXVK path scored 133 and 139 FPS against DXMT's capped 115. Treat the ratio as a loose guess (unverified).)

## 7. Getting the games: Steam integration

- **Simplest [V/I]:** run the **Linux Steam client inside the guest**. Valve's ARM64 Steam client plus FEX for x86 games is exactly the SteamOS-on-ARM design. It handles auth, DRM (`steamclient.so` IPC), Steam Linux Runtime containers, cloud saves and Steam Input with no work from us. **[V]** (Steam Frame docs via GOL; steamac)
- **Host-side alternative:** SteamCMD can download another platform's depots with `@sSteamCmdForcePlatformType linux`. **[V]** ([Valve wiki](https://developer.valvesoftware.com/wiki/SteamCMD)) Our library could then share the files into the guest over virtio-fs. But the game still needs a running Linux Steam client for Steamworks, so this saves little. **[I]**
- **Detection:** the library shows "Linux VM (experimental)" only when the app's `oslist` lacks `windows` and `macos`. The Steam appinfo/PICS `common.oslist` field needs confirming in the Steam-integration research doc. **[I]** (00-digest cross-check: doc 03 §(e) settles it. Use `IStoreBrowseService/GetItems` `platforms` (`windows`/`mac`/`steamos_linux`, keys absent when false; verified live) as the primary signal, and appinfo `depots/*/config/oslist` for depot-level precision.)

## 8. Licensing and distribution

- libkrun is Apache-2.0. Mesa, virglrenderer and MoltenVK are MIT/Apache-style, and steamac is Apache-2.0. All are compatible with an open-source wintomac. **[V/I]**
- **libkrunfw (fact-check [V], [README](https://github.com/libkrun/libkrunfw)):**
  - The library code is **LGPL-2.1-only**. The bundled kernel and the `patches/` directory are GPL-2.0-only.
  - Linking programs need not be GPL.
  - However, any binary distribution of libkrunfw "is required to be accompanied by the source code of the Linux kernel" plus the library's own source. A wintomac DMG that bundles libkrunfw must therefore ship or offer that source.
- **SteamOS image:** do not redistribute it. Download it from Valve on the user's machine after they accept Valve's EULA and the Steam Subscriber Agreement (the steamac model). **[V]**
- **Rosetta:** only through `VZLinuxRosettaDirectoryShare` in VZ. Never spoof it under libkrun. **[V]**
- **Entitlement:** the VM helper needs `com.apple.security.hypervisor`. That works with ad-hoc signing for local use; steamac ships `steamac-vm.entitlements`. **[V/I]**

## Recommendations for wintomac

1. **v1: do not build it.**
   - In v1, detect Linux-only titles and show "Not supported yet (Linux-only build)".
   - Always pick, in order: native macOS, then the Windows build via Wine (D3DMetal/DXMT/DXVK), then the Linux build.
   - The addressable set is about 15 to 20 obscure Steam titles (§1). The engineering cost is a VM product of its own (§3.1).
2. **Milestone "M-Linux" (experimental, after Wine v1 is stable):** a libkrun-based runner, **built by integrating steamac's components, not re-deriving them.** Possible forms:
   - (a) a "launch in steamac" hand-off if it's installed;
   - (b) vendoring its pinned libkrun + patch set, kernel config, KosmicKrisp/MoltenVK forks and guest layer behind a wintomac-owned helper.
   - Start with (a) and move to (b) only if we also want the SteamOS-VM path for Windows games.
3. **Architecture if built:**
   - **`wintomac-vm` helper** (Rust, separate process, hypervisor entitlement) links libkrun `stable-1.19.x` plus a carried patch queue. It pins libkrunfw/kernel with `ARM64_MEMORY_MODEL_CONTROL=y`, which gives TSO.
   - **Guest:** Valve's ARM64 SteamOS image, downloaded from Valve with user consent and verified via its RAUC signature and sha256, with a read-only overlay layer of ours. Fallback: our own minimal Arch/Fedora aarch64 rootfs with Steam ARM64, FEX (pinned monthly release) and Mesa Venus/zink.
   - **GPU:** Venus, then virglrenderer, then **KosmicKrisp** by default (macOS 26+), with **MoltenVK** as fallback. Use per-game pipeline-cache persistence and a pre-warm step.
   - **Display:** guest gamescope, then `SET_SCANOUT_BLOB`, then a `CAMetalLayer` in a wintomac game window, with optional MetalFX.
   - **Audio:** virtio-snd, then CoreAudio (patch). **Input:** virtio-input (keyboard and mouse), GCController to uinput, DualSense via uhid.
   - **Control plane:** vsock (launch app ID, status, suspend). Library data travels over virtio-fs.
   - **UI:** the Tauri library shows a "Linux VM" badge, the VM RAM budget (default ≤ 25% of host RAM for a single game) and first-run shader-compile progress.
4. **Do not pursue:** muvm on macOS, Rosetta-under-libkrun, UTM/OrbStack embedding, or a syscall-translation layer like noah. That includes the 2026 HVF syscall translators elfuse and Carrick: they have no GPU, and elfuse's Rosetta path spoofs VZ ioctls (fact-check).
5. **Optional "lite" fallback:** VZ + Rosetta + llvmpipe for 2D Linux-only indies. Only if cheap; low priority.
6. **For open-source Linux-only games:** prefer native macOS builds of the engine or source port (curated recipes) over the VM.

## Open questions

1. Does HVF on macOS 26.6 / M4 Max actually let the guest write `ACTLR_EL1.TSO`? This needs a 10-minute krunkit test checking the dmesg line "CPU advertises Apple TSO but it is broken".
2. The §1 figure comes from a roughly 1-in-5 stratified sample. A full census through the Steam Web API (`IStoreBrowseService/GetItems` with platforms), or through SteamDB, would tighten the interval of about 3 to 44 Linux-only titles. Also unmeasured: non-Steam Linux-only games (itch.io, GOG, Humble), which may matter more. Is either worth doing before we close the question?
3. Is wintomac willing to depend on a one-month-old, small-team project (steamac)? Or should we approach its author about upstreaming its libkrun and MoltenVK patches, so we can consume upstream libkrun instead?
4. Does Valve's SteamOS EULA allow a third-party launcher (us) to automate the download and boot of the Steam Frame image, as steamac does?
5. Should the same VM path also be offered for *Windows* games that fail under Wine-on-macOS but work under Proton ARM64? That changes the cost-benefit of building M-Linux at all, and needs a decision with doc 02 (graphics).
6. Can macOS 27's `VZCustomVirtioDevice` expose guest-mappable host memory? If it can, a VZ + Rosetta + Venus design becomes possible: Apple's translator with hardware TSO, plus a GPU.
7. What is the minimum host RAM for a usable experience? The VM carve-out plus Venus host allocations come out of unified memory, and 8 GB and 16 GB Macs may be excluded.

## Fact-check log

Independent check on 2026-11-01. Methods: the GitHub API through `gh`, WebSearch/WebFetch, and re-runs of the Steam store queries. The doc built no local prototype, so the only local re-run was the §1 Steam sample. The Valve wiki and lore.kernel.org pages sit behind bot checks, so those two claims were confirmed through search-result excerpts instead of a direct fetch.

| # | Claim | Verdict |
|---|---|---|
| 1 | Steam counts (27,050 Linux / 197,944 all / 34,472 Mac) and 3 Linux-only apps | **Confirmed.** Totals reproduced exactly, and `appdetails` confirms all 3 apps. A re-sample of 1,100 rows found a 4th (app 3977540, a Steam Frame VR app). Estimate revised from ≈15 to ≈15 to 20. |
| 2 | steamac: repo, Apache-2.0, created 2026-10-04, v1.9.7, ~1.2k stars, ~323 commits, 19 libkrun patches, guest Linux 7.2.9, macOS 15+, ~65 ms audio, ATS on zink, Stellar Blade numbers, d3d11bench figures | **Confirmed** (API and README). **Corrected:** commit 8b2eb6a is dated 2026-11-01, not 2026-11-02. The patches apply to libkrun **v1.19.6**. About 295 of 323 commits come from one author. The README contradicts itself on which Vulkan driver is the default. |
| 3 | libkrun v1.19.7 (2026-10-22); `main` is an incompatible 2.0 API; `stable-1.19.x` exists; header APIs; PipeWire is the only snd backend | **Confirmed** (tag v1.19.7: `libkrun.h`, `audio_backends/` contains only `pipewire`; `main` is `2.0.0-dev`). |
| 4 | libkrunfw v5.6.2 (2026-09-25), kernel 6.12.x, TSO patches 0014 to 0017, `ARM64_MEMORY_MODEL_CONTROL=y`, 4K pages | **Confirmed** (kernel is 6.12.109). **Corrected:** repo URLs now under `libkrun/`. **Corrected:** licensing is LGPL-2.1 library plus GPL-2.0 kernel, with an obligation to ship kernel source alongside binaries. |
| 5 | krunkit v1.3.2 (2026-07-03); Lima ≥ 2.0 has an experimental krunkit vmType with Venus | **Confirmed.** |
| 6 | Rosetta fails under libkrun; DMCA risk; upstream dropped its hack (tnk4on study, Mar 2026) | **Confirmed** as the study's findings, which are one individual's non-legal analysis. **Added:** elfuse (2026) does host Rosetta outside VZ by trapping VZ ioctls. |
| 7 | "No maintained project translates Linux syscalls on Darwin" | **Wrong/stale.** elfuse (2026-05), Carrick (2026-05) and hyper-linux (2026-02) all do it on HVF. They are CPU-only with no GPU, so the conclusion (a VM is needed for games) still holds. |
| 8 | VZ gives Linux guests no 3D GPU; WWDC26-224 adds Accessory Access and `VZCustomVirtioDevice` but no shared-memory API | **Confirmed** (session transcript: no Linux GPU, no named shared-memory API). |
| 9 | Rosetta phased out after macOS 27, Linux VMs still supported (cited to MacRumors) | **Partly corrected.** MacRumors confirms the macOS 27 cutoff and the gaming subset but says nothing about Linux VMs. Linux-VM continuation comes only from secondary reporting (iDrop News, 2026-02-17); Apple primary text was not found (unverified). |
| 10 | KosmicKrisp: Vulkan 1.4 conformant (Phoronix 2026-10-03), macOS 26+, Apple Silicon only, ships in the LunarG SDK | **Confirmed**, but sourced differently: Phoronix gives only the 1.4 conformance; Mesa docs give macOS 26+ and Apple Silicon; LunarG SDK 1.4.357.0 (2026-07-28) confirms SDK shipping. |
| 11 | muvm 0.7.0 (2026-10-13): DRM native context (asahi, freedreno, amdgpu), X11 bridge, Pulse/PipeWire, `--emu box` | **Confirmed** (README and release notes). |
| 12 | FEX-2610 (2026-10-07) is the latest; releases are monthly; Proton 11 ARM64 bundles "FEX 2604 or later"; Valve docs say "x86 (32-bit and 64-bit) via FEX" | **Partly corrected.** Proton 11.0-1 beta 3 bundles FEX-2605. Releases are roughly monthly (2602 and 2606 skipped). The Valve quote is confirmed on the primary Steamworks page. |
| 13 | UTM 5.0.8: Venus Vulkan 1.3; "DXVK does not work" | **Stale.** The DXVK note came from the 5.0.1 notes (2026-01). 5.0.2 enabled DXVK via MoltenVK geometry shaders. 5.0.8 also offers KosmicKrisp. |
| 14 | box64 v0.4.4 (2026-08-02) needs a Linux host; noah archived (last push 2020-06-09); SteamCMD `@sSteamCmdForcePlatformType linux`; Asahi blog quotes (2024-10-10); Apple LKML ACTLR_EL1 quote (2024) | **Confirmed.** SteamCMD and the LKML quote were confirmed via search excerpts only. |

Not re-checked: FEX 2306 TSO blog, threedots TSO claim, the slp Xonotic post, OrbStack docs, and the FEX overhead estimates. Those claims keep their original labels.
