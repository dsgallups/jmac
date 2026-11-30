# 06: Native feel and standalone `.app` export

*Researched 2026-11-01 on the dev machine (macOS 26.6.2 build 25G83, M4 Max). Sources are cited inline.*

**Legend:** **[V]** means verified, either from a primary source (Apple docs, Wine source at `wine-mirror/wine` master as of Oct 2026, vendor changelogs) or from a local experiment on this machine. **[I]** means inference or a community report that still needs a prototype to confirm.

---

## 0. TL;DR

- Most of the native feel comes from Wine's Mac driver (`winemac.drv`) registry knobs, plus how we launch the process. The game window is owned by the **Wine process**, not by our launcher. That one fact decides the Dock name, the icon, Game Mode, and direct-to-display behaviour (§2, §9).
- Game Mode on macOS 26 needs `LSSupportsGameMode`, a games category, and full-screen. Apple DTS says Game Mode does **not** migrate to windows created by a child process. Upstream Wine embeds its own `Info.plist` (`org.winehq.wine`, `LSUIElement=1`) in the loader. Getting Game Mode is therefore a prototype task, not a plist checkbox (§7.4, §9).
- Rosetta: AVX/AVX2 works on macOS 15+ but is not advertised by CPUID. macOS 27 is the last release with general Rosetta. A games-only subset continues after that, and whether Wine qualifies is unanswered (§7.2).
- Export: keep the **mutable prefix outside the bundle** and keep the bundle immutable after export. Use a tiny arm64 Rust launcher with ad-hoc signing. Locally created bundles carry no quarantine attribute, so Gatekeeper never prompts (local tests, §10.5).

---

## 1. Retina / high-DPI

- **[V]** `winemac.drv` reads `HKCU\Software\Wine\Mac Driver\RetinaMode` (default false). It is **read only from the global key, not from the per-app `AppDefaults\<exe>\Mac Driver` key** ([macdrv_main.c](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/macdrv_main.c)). Per-game Retina therefore means a per-prefix setting, or writing the key before launch.
- **[V]** When it is on, Wine reports display and window sizes at 2x Cocoa points. The app renders at native pixels and the driver blits the result ([2016 patch thread](https://www.winehq.org/pipermail/wine-devel/2016-May/113153.html)). A 2022 regression (bug 53081) was fixed in Wine 7.21 ([bugs.winehq.org/53081](https://bugs.winehq.org/show_bug.cgi?id=53081)).
- **[V]** CrossOver's "High Resolution Mode" is this same switch. CrossOver describes it as turning off pixel doubling and reporting 192 DPI, and warns that "not all applications render correctly" ([CrossOver Mac 26 advanced settings, 2026-02-10](https://support.codeweavers.com/en_US/miscellanous/advanced-settings-in-crossover-mac-26)).
- **[V]** Sikarugir pairs `RetinaMode="Y"` with `HKCU\Control Panel\Desktop\LogPixels=dword:000000c0` (192 DPI), and uses 96 DPI when it is off ([Sikarugir FOSS source, NSWineskinPortDataWriter.m](https://github.com/Sikarugir-App/Sikarugir-foss-sources)).
- **[V]** In Retina mode the driver doubles relative mouse deltas (`scale = retina_on ? 2 : 1`) ([cocoa_app.m](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/cocoa_app.m)).
- **[I]** At 2x, a 3456×2234 internal panel exposes huge resolutions. Games that pick the native resolution can lose a lot of performance. Default to off and enable per recipe. In Retina mode, MetalFX upscaling (§3) is the natural pairing.

## 2. Fullscreen, Spaces, menu bar, Dock, direct-to-display

**What Wine does today (source-verified [V], [cocoa_window.m](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/cocoa_window.m)):**
- A Win32 window whose content rect covers the screen is flagged `fullscreen`. When active, it is raised to `NSStatusWindowLevel + 1`, which puts it above the menu bar and Dock. It is **not** moved into a native Cocoa full-screen Space.
- Native Cocoa full-screen (the green button and `toggleFullScreen:`) is offered only to resizable, titled, non-child windows (`NSWindowCollectionBehaviorFullScreenPrimary`).
- `CaptureDisplaysForFullscreen` (default off) calls `CGCaptureAllDisplays()` while a fullscreen window is active. The window level then becomes `CGShieldingWindowLevel()+1`. This is true exclusive mode, and it is hostile to Cmd-Tab and to multiple monitors.
- Display-mode changes call `CGDisplaySetDisplayMode` on the real display, with no emulated modes. The driver restores the mode on deactivate and re-applies it on activate ([cocoa_app.m](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/cocoa_app.m), [display.c](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/display.c)).
- `WindowsFloatWhenInactive` (`none`/`all`/non-fullscreen) and `AllowImmovableWindows` control topmost behaviour ([macdrv_main.c](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/macdrv_main.c)).

**What Apple wants for games [V]:** Direct-to-display, where the hardware composites the drawable at low cost, needs **full-screen mode, an opaque `CAMetalLayer`, RGB content, and Apple silicon**. Apple says to use `toggleFullScreen:` and verify with the Metal HUD ([Managing your game window for Metal in macOS](https://developer.apple.com/documentation/metal/managing-your-game-window-for-metal-in-macos.md)). Adaptive Sync on external displays also needs the app to be full-screen ([Apple HT212232](https://support.apple.com/HT212232), [MacRumors 2021](https://www.macrumors.com/2021/06/11/macos-monterey-adaptive-sync-displays/)).

**[I] Gap:** Wine's "level-raised borderless" fullscreen may not count as full-screen for direct-to-display, Game Mode, or VRR. Prototype: run the same game (a) borderless at native resolution, (b) after the green button, and (c) with `CaptureDisplaysForFullscreen=y`. Compare `MTL_HUD_ENABLED=1` output and the Game Mode menu-bar indicator. If (b) wins, the long-term fix is a small `winemac.drv` patch that routes "covers the screen" windows into `toggleFullScreen:`. That is a later or upstream item, since we are not building Wine for now.

**Dock and menu bar [V]:** On first show, Wine switches the process to `NSApplicationActivationPolicyRegular`. It builds a minimal app menu (Hide, Hide Others, Show All, Quit) plus a Window menu (only in that switch: a process that is already a regular app, as a product shim is, gets no menu and so no Quit item; corrected 2026-11-14, `docs/design/m4/research/4.2-quit.md`, the addendum), and sets the Dock icon from the Windows exe's icon ([cocoa_app.m](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/cocoa_app.m)). The menu-bar app name comes from the executable or its containing bundle. It is fixed at build time through `wine_info.plist`, which is compiled into the loader ([Wine bug 44848, Ken Thomases](https://list.winehq.org/pipermail/wine-bugs/2018-March/487563.html)). §9 covers how to fix this.

## 3. Frame pacing, vsync, ProMotion/VRR, upscaling

- **[V]** `AllowVerticalSync` is on by default in the Mac driver ([macdrv_main.c](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/macdrv_main.c)).
- **[V]** DXMT (latest release **v0.80, 2026-04-23**; main pushed 2026-10-30; the licence moves from MIT to LGPL after v0.80):
  - `d3d11.preferredMaxFrameRate` gives Metal/Core Animation control of pacing, so the frame-time graph is flat. Pick a factor of the refresh rate, e.g. 40 on a 120 Hz panel.
  - MetalFX spatial upscaling uses `DXMT_METALFX_SPATIAL_SWAPCHAIN=1` with `d3d11.metalSpatialUpscaleFactor`.
  - `dxgi.handleAltTab` handles Cmd/Alt-Tab in exclusive fullscreen.
  - The presenter handles HDR/EDR colourspaces.
  - Sources: [dxmt.conf](https://github.com/3Shain/dxmt/blob/main/dxmt.conf), [v0.80 release notes](https://github.com/3Shain/dxmt/releases/tag/v0.80).
- **[V]** CrossOver 26 exposes a "DLSS" toggle that maps DLSS to MetalFX on the D3DMetal and DXMT backends, and notes "some games run worse" ([CrossOver Mac 26 settings](https://support.codeweavers.com/en_US/miscellanous/advanced-settings-in-crossover-mac-26)). Game Porting Toolkit 3 (June 2025) added experimental MetalFX support and a customizable Metal HUD ([AppleInsider](https://appleinsider.com/articles/25/06/09/metal-4-game-porting-toolkit-3-boost-frame-rate-ray-tracing-performance)).
- **[V]** On VRR and ProMotion displays a finished frame is presented right away. Apple recommends `presentAfterMinimumDuration`/`presentAtTime` for pacing below the maximum rate ([WWDC21 10147](https://developer.apple.com/wwdc21/10147)). `CAMetalDisplayLink` is the newer VRR-aware API ([docs](https://developer.apple.com/documentation/quartzcore/cametaldisplaylink.md)).
- **[I]** If a display reports `CGDisplayModeGetRefreshRate()==0`, which happens on some variable displays, Wine falls back to 60 Hz ([display.c](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/display.c)). Games may then cap at 60 on ProMotion panels. Check this in the prototype.
- **Recommendation:** Expose a per-game "frame cap" setting. Map it to DXMT `preferredMaxFrameRate` and to the DXVK `dxgi.maxFrameRate` equivalent. For D3DMetal, offer the in-game vsync only.

## 4. Input: mouse and keyboard

**Mouse capture and raw input [V]** ([cocoa_cursorclipping.m](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/cocoa_cursorclipping.m), [cocoa_app.m](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/cocoa_app.m)):
- `ClipCursor` uses the undocumented `-[NSWindow setMouseConfinementRect:]` by default on macOS 10.13+ (`UseConfinementCursorClipping=y`). The fallback is a `CGEventTap` combined with `CGAssociateMouseAndMouseCursorPosition(false)`.
- Relative deltas come from `NSEvent deltaX/deltaY`. They are accumulated with fractional carry and sent as `MOUSE_MOVED_RELATIVE` when the cursor is pinned. `CGWarpMouseCursorPosition` suppression is set to 0 to avoid the 250 ms freeze.
- `CursorClippingLocksWindows=y` stops the window from moving while the cursor is clipped.
- **[I]** `NSEvent` deltas are pointer-accelerated, so they are not true raw input. macOS 14+ has a user toggle at System Settings > Mouse > Advanced > Pointer acceleration ([Tom's Guide](https://tomsguide.com/how-to/how-to-disable-mouse-acceleration-macos)). SDL uses `GCMouse` (macOS 11+, [Apple docs](https://developer.apple.com/documentation/gamecontroller/gcmouse.md)) to get unaccelerated relative input on macOS 14+ ([SDL docs note](https://discourse.libsdl.org/t/sdl-updated-raw-mouse-input-section-in-docs/68566)). A `GCMouse`-fed `WM_INPUT` path in `winemac.drv` would be the "native" fix, but it needs a Wine patch. Until then: a first-run tip to turn off pointer acceleration, and per-game recipes for games that need it.
- **[V]** CrossOver 26.1.0 (2026-04-09) shipped a "mouse input fix for many Unity games" ([changelog](https://www.codeweavers.com/crossover/changelog)). Track which builds include it.

**Modifier mapping [V]:** Set these under `HKCU\Software\Wine\Mac Driver`, or per exe under `AppDefaults\<exe>\Mac Driver`:
- `LeftOptionIsAlt` and `RightOptionIsAlt`.
- `LeftCommandIsCtrl` and `RightCommandIsCtrl`.
- All default to off. The historical default sent Command to Alt and Option to nothing ([bug 35351](https://list.winehq.org/archives/list/wine-bugs@list.winehq.org/thread/RQNDBNMPL26H55WBZVTH2IO7TH6F6LRL)).
- If both Command keys map to Ctrl and neither Option key maps to Alt, the driver warns that the app cannot receive Alt ([macdrv_main.c](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/macdrv_main.c)).
- The mappings do not apply to global hotkeys ([wine-devel](https://list.winehq.org/archives/list/wine-devel@list.winehq.org/thread/VA3AA7TIHHSO7RU5GTCHLOPFGUNM55ME)).
- `UsePreciseScrolling` defaults on.
- **[I] Defaults:** Turn on `Left/RightOptionIsAlt=y` so Alt works like a PC keyboard. Leave Command alone so Cmd-Q, Cmd-H and Cmd-Tab keep working. Offer a per-game "Command acts as Ctrl" toggle. Also show a tip: F-keys need "Use F1, F2 as standard function keys" or Fn. Ctrl-arrow conflicts with Mission Control shortcuts.

## 5. Game controllers

- **[V]** Upstream `winebus.sys` has three backends: **SDL** (dlopens `libSDL2`; still the SONAME in master, Oct 2026), **udev**, and **IOHID** (macOS). The GameController (`GCController`) framework is **not** used directly. Settings live under `HKLM\System\CurrentControlSet\Services\WineBus`:
  - `Enable SDL`=1 and `Map Controllers`=1 (SDL mapping to XInput-style gamepads).
  - `Split Controllers`=0.
  - `DisableHidraw`=0, `DisableInput`=0.
  - Per-device `Devices\<VID/PID>\Hidraw`.
  - Sources: [main.c](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winebus.sys/main.c), [bus_sdl.c](https://github.com/wine-mirror/wine/blob/master/dlls/winebus.sys/bus_sdl.c).
- **[V]** The IOHID backend opens every HID device and passes raw reports through. It marks Xbox VID/PIDs as gamepads ([bus_iohid.c](https://github.com/wine-mirror/wine/blob/master/dlls/winebus.sys/bus_iohid.c)). Opening all devices once required **Input Monitoring** permission, which was mitigated in Wine 6.0-rc6 ([bug 50153](https://list.winehq.org/archives/list/wine-bugs@list.winehq.org/thread/U2IK7D6RLDG2EE6LNJHB5VPJ3H67GZ74)).
- **[V]** The SDL backend supports `SDL_JoystickRumble` and trigger rumble, with a haptic fallback ([bus_sdl.c](https://github.com/wine-mirror/wine/blob/master/dlls/winebus.sys/bus_sdl.c)). SDL on macOS uses the GameController framework, which covers MFi pads and PS4/Xbox rumble ([SDL bug 5355 commit](https://git.axiodl.com/encounter/SDL/commit/1df593fb16c931f6bd5aecea1fec36a31533fce2)). Shipping SDL in the runtime therefore gives Wine GameController coverage without a Wine patch.
- **[V]** macOS 13+ lets users customize buttons, create profiles, and set Home-button overrides in System Settings > Game Controllers. This works only for apps that use the framework, so for us it applies through SDL ([Apple support](https://support.apple.com/en-us/111099)). Game Mode doubles the Bluetooth sampling rate for controllers and AirPods ([MacRumors](https://www.macrumors.com/2023/09/27/apple-explains-how-game-mode-works-in-macos-sonoma/)).
- **[V]** CrossOver 25.1.0 (2025-08-12) fixed wired Xbox One and 8BitDo Pro controllers ([changelog](https://www.codeweavers.com/crossover/changelog)). This is evidence that controllers need ongoing per-build QA.
- **[I] Risks:**
  - The Windows Steam client's Steam Input and SDL can both produce input, giving duplicates. Default Steam Input off for the Wine Steam client.
  - DualSense haptics and adaptive triggers only reach games through the IOHID or hidraw path, not through SDL mapping.
  - Switch Joy-Con pairs need `Split Controllers` logic.
  - Recommend shipping `libSDL2-2.0.0.dylib` (or `sdl2-compat` over SDL3) in our runtime and running a controller test page in the UI.

## 6. Audio (winecoreaudio)

- **[V]** `winecoreaudio.drv` renders through AUHAL (`kAudioUnitSubType_HALOutput`). The default period equals the device's current `kAudioDevicePropertyBufferFrameSize`. A requested period is clamped to the device range and then *set* on the device. Exclusive-mode buffers are rounded to whole periods. Master added a SpatialMixer AU for multichannel input mixing on 2026-09-15 ([coreaudio.c](https://github.com/wine-mirror/wine/blob/master/dlls/winecoreaudio.drv/coreaudio.c)).
- **[I]** There is no user latency knob, unlike `PULSE_LATENCY_MSEC` on Linux. Crackle reports on Apple silicon are anecdotal ([wine-bugs example](https://list.winehq.org/mailman3/hyperkitty/list/wine-bugs@winehq.org/message/GEPR5FJUDI6QUJ7NBHT4KUKJUTMJOM6G)). Bluetooth output latency dominates. Game Mode's doubled Bluetooth sampling rate is the main system lever. Recommend no tuning in v1, and logging `ca_get_max_stream_latency` in diagnostics.

## 7. CPU: sync primitives, Rosetta, cores, Game Mode

### 7.1 esync / msync
- **[V]** msync (Mach semaphores plus `__ulock_wait2` where available) is enabled with `WINEMSYNC=1`, with `WINEMSYNC_QLIMIT` to tune it. It is **not upstream**: the patchsets target CX22/CX23/devel/staging, and the repo was last pushed 2024-08-13 ([marzent/wine-msync](https://github.com/marzent/wine-msync)). Its benchmark (M2 Max) shows a contended wait taking 3.79 s with msync+ulock versus 7.42 s with esync.
- **[V]** CrossOver 25/26 offers Default/ESync/MSync and warns that some apps break ([CrossOver 25 settings](https://support.codeweavers.com/en_US/advanced-settings-in-crossover-mac)). Older builds stalled near the end of Steam downloads under msync ([Whisky docs](https://docs.getwhisky.app/common-issues.html)). This was fixed in CrossOver 25.1.0 ([changelog](https://www.codeweavers.com/crossover/changelog)).
- **[V]** Gcenx's plain `wine-devel`/`wine-staging` 11.21 builds (2026-10-31) list no msync patches ([release](https://github.com/Gcenx/macOS_Wine_builds/releases/tag/11.21)). NTSync is Linux-kernel only; CrossOver 26 enables it only on Linux ([alternativeto](https://alternativeto.net/news/2026/2/crossover-26-released-with-wine-11-ntsync-on-linux-and-support-for-many-new-games-on-mac)).
- **Recommendation:** Treat the sync mode as a per-runtime capability flag (`none|esync|msync`) plus a per-game recipe value. Default to msync on CrossOver-source builds, and add `WINEESYNC=1` when D3DMetal is active (Whisky's rule). *00-digest cross-check correction:* the earlier "esync elsewhere" is not possible. Doc 01 §1 verified that upstream Gcenx 11.21 contains **neither** `WINEESYNC` nor `WINEMSYNC`, so the upstream lane's capability is `none`.

### 7.2 Rosetta 2: AVX, performance, end of life
- **[V]** On macOS 15+ (Darwin 24), Rosetta executes AVX and AVX2, but neither CPUID nor sysctl reports them. Go's runtime special-cases this ([cpu_x86_darwin.go](https://go.googlesource.com/go/+/refs/heads/master/src/internal/cpu/cpu_x86_darwin.go)). `ROSETTA_ADVERTISE_AVX=1` makes Rosetta advertise AVX to macOS processes ([Apple forums 769486](https://developer.apple.com/forums/thread/769486)). XSAVE-based detection can still fail ([r/macgaming backport thread](https://lr.eu.psf.lt/r/macgaming/comments/1dd8jvs/tutorial_backport_rosetta_2_runtime_with_avx2)).
- **[V]** CrossOver 25 automatically enables AVX for games that need `ROSETTA_ADVERTISE_AVX=1` ([CodeWeavers blog 2025-03-11](https://codeweavers.com/blog/mjohnson/2025/3/11/experience-next-level-gaming-on-mac-with-crossover-25)). Whisky's documentation states that "AVX instructions are only supported in Rosetta in macOS Sequoia and later" ([Whisky docs](https://docs.getwhisky.app/common-issues.html)).
- **[V]** Apple announced on 2026-09-01 that **macOS 27 is the final release to support Rosetta** (00-digest cross-check: page re-read, title "Upcoming changes to Rosetta support for Intel-based macOS apps". The plan was first announced at WWDC 2025 ([MacRumors 2025-06-10](https://www.macrumors.com/2025/06/10/apple-to-phase-out-rosetta-2/)); this 2026 post restates it). The announcement adds: "Rosetta functionality for older, unmaintained gaming titles that rely on Intel-based frameworks will continue to be supported" ([Apple developer news](https://developer.apple.com/news/?id=w5ngl9k2)). Since macOS 26.4, users get a notification when they launch a Rosetta app ([MacRumors](https://www.macrumors.com/2026/02/16/macos-tahoe-26-4-rosetta-2-warnings/)). Apple's reply about which parts survive covered only x86_64 *macOS* games and pointed to `game-test-tool`. A forum question about whether Wine and CrossOver qualify went unanswered ([forums 830692](https://developer.apple.com/forums/thread/830692)).
- **[V]** The CodeWeavers **CrossOver Preview (2026-07-31)** ships ARM64 Wine with a **custom macOS FEX**, plus ARM64 DXMT. It requires macOS 26.5+ and does not include D3DMetal yet. CodeWeavers targets CrossOver 27 for it ([CodeWeavers blog](https://www.codeweavers.com/blog/mjohnson/2026/7/31/crossover-preview-the-right-to-bear-arm64-on-mac)).
- **Implication:** Our runtime abstraction must treat "x86_64 Wine on Rosetta" and "ARM64 Wine + FEX" as two CPU-translation backends. The `ROSETTA_ADVERTISE_AVX` recipe field applies to the Rosetta backend only.

### 7.3 P/E cores and QoS
- **[V]** On macOS, wineserver maps Windows thread priorities onto Mach policies:
  - IDLE/LOWEST map to throughput tier 5 and latency tier 3.
  - NORMAL/ABOVE_NORMAL map to tier 1.
  - HIGHEST maps to tier 0.
  - Real-time-class threads get `THREAD_TIME_CONSTRAINT_POLICY`.
  - Precedence importance runs from -31 to +32.
  - Source: [server/thread.c](https://github.com/wine-mirror/wine/blob/master/server/thread.c).
- **[V]** Wine holds an `NSActivityUserInitiatedAllowingIdleSystemSleep` activity, so App Nap stays off unless `EnableAppNap=y` ([cocoa_app.m](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/winemac.drv/cocoa_app.m)).
- **[V]** Apple DTS (Jul 2026): Game Mode "is not documented as a control over which CPU cores your work runs on." Core placement follows the QoS and thread context the work is started from ([forums 836878](https://developer.apple.com/forums/thread/836878)). Eclectic Light measured Game Mode giving the game exclusive E-core access, with P-core scheduling unchanged ([2023-11-16](https://eclecticlight.co/2023/11/16/game-mode-revisited-why-e-cores-are-so-important/)).
- **[I]** Do not spawn games from a low-QoS Tauri worker thread, and never use `taskpolicy -b`. Launch through LaunchServices (`open`/`NSWorkspace`) so the game starts with app-level QoS. This also helps Dock and Game Mode identity (§9).

### 7.4 Game Mode requirements
- **[V]** macOS 26 key: `LSSupportsGameMode`. Apple warns that "if you don't include this key… Game Mode might not turn on" ([docs](https://developer.apple.com/documentation/bundleresources/information-property-list/lssupportsgamemode.md)). `GCSupportsGameMode` is deprecated. The system may still decline apps it does not consider resource-intensive ([forums 836878](https://developer.apple.com/forums/thread/836878)).
- **[V]** `LSApplicationCategoryType` must be a games category, and Game Mode engages in full screen ([Eclectic Light](https://eclecticlight.co/2023/11/16/game-mode-revisited-why-e-cores-are-so-important/), [MacRumors](https://www.macrumors.com/2023/09/27/apple-explains-how-game-mode-works-in-macos-sonoma/)).
- **[V]** DTS (Jun 2025): Game Mode "won't migrate to the new window" when a launcher's child process creates it. The same poster saw Game Mode activate when the child was started from Steam ([forums 787702](https://developer.apple.com/forums/thread/787702)).
- **[V]** Upstream `loader/wine_info.plist.in` declares `org.winehq.wine`, `LSUIElement=1`, and no category ([source](https://raw.githubusercontent.com/wine-mirror/wine/master/loader/wine_info.plist.in)).
- **[I] Conclusion:** With a stock Wine loader, Game Mode most likely won't engage. §9 has the candidate fixes.

## 8. Common mac-specific failure modes (triage list for recipes and diagnostics)

| Symptom | Cause | Mitigation |
|---|---|---|
| "Illegal instruction" at start | AVX on macOS ≤14, or AVX not advertised [V] | Require macOS 15+; recipe `ROSETTA_ADVERTISE_AVX=1` |
| Freeze or no window (Diablo IV, Overwatch 2) | Rosetta deadlock with Blizzard anti-cheat ([Blizzard forum](https://us.forums.blizzard.com/en/d4/t/diablo-iv-invisibleno-game-window-after-season-12-update-macos-via-crossover/242939)) [I] | Track macOS point releases; reportedly fixed with CX 26.1 + macOS 26.5 ([MacHow2](https://machow2.com/crossover-mac-review/)) |
| `explorer.exe` hang in a fresh prefix | Quarantined Wine files; Sikarugir strips with `xattr -drs com.apple.quarantine` ([source](https://github.com/Sikarugir-App/Sikarugir-foss-sources)) [V] | Never set quarantine on runtime downloads; strip after hash check |
| Steam download stalls at ~99% | msync on older builds [V] | esync fallback or a fixed build |
| Controller not detected | IOHID permission, or SDL missing [V] | Ship SDL; check Input Monitoring |
| "Not working since Sequoia 15.4" | e.g. Metro 2033 Redux ([AppleGamingWiki](https://www.applegamingwiki.com/wiki/Metro_2033_Redux)) [I] | Per-game recipe flags pinned to macOS ranges |
| Older runtimes crash on new macOS (CrossOver 25.1.1 shipped a Tahoe fix for Intel Macs) | [V] [changelog](https://www.codeweavers.com/crossover/changelog) | Pin runtimes by macOS version range |
| Kernel anti-cheat | Out of scope [V] [Whisky docs](https://docs.getwhisky.app/common-issues.html) | Flag in the UI using ProtonDB/AreWeAntiCheatYet data |

## 9. Launching with no terminal; process identity

- **[V] Prior art:** Steam's own game shortcuts in `~/Applications/*.app` are **unsigned** bundles. `CFBundleExecutable=run.sh` (bash) contains `open steam://run/<appid>`, and the icon is `shortcut.icns`. They carry only `com.apple.provenance`, no quarantine, and they launch fine (inspected `~/Applications/Left 4 Dead.app` locally). A script launched by LaunchServices never opens Terminal.
- **[V]** Wineskin/Sikarugir use a compiled `Contents/MacOS/WineskinLauncher` ([NSPathUtilities.m](https://github.com/Sikarugir-App/Sikarugir-foss-sources)).
- **[I] Recommendation:** Use a small **arm64 Rust launcher**, not a script. It reads `Contents/Resources/wintomac-game.toml`, sets the env (`WINEPREFIX`, `WINEDLLOVERRIDES`, `WINEMSYNC`, DXMT/D3DMetal vars, `ROSETTA_ADVERTISE_AVX`), spawns Wine, logs to `~/Library/Logs/wintomac/<id>.log`, waits for `wineserver -w`, and shows a native alert on failure.
- **The identity problem [V]:** The Dock and menu-bar name and Game Mode eligibility come from the executable or its containing bundle, and Wine's loader carries its own embedded plist ([bug 44848](https://list.winehq.org/pipermail/wine-bugs/2018-March/487563.html)). The launcher and the Wine process are therefore two different "apps".
- **Candidate fixes to prototype, in order [I]:**
  - **(A)** Patch the `__TEXT,__info_plist` section of our pinned Wine loader. Do a same-length XML edit, using whitespace or comment padding, that adds `LSApplicationCategoryType`/`LSSupportsGameMode`. Then re-sign ad hoc. x86_64 code under Rosetta does not need a signature, but re-sign anyway.
  - **(B)** In an exported app, place a copy of the loader under `Contents/MacOS/` with the embedded plist neutralised, so the bundle's `Info.plist` (name, icon, category) applies. This is Ken Thomases's suggestion in bug 44848.
  - **(C)** Have the launcher `exec()` into Wine, which keeps the same PID and the LaunchServices registration.
  - Measure each candidate with the Game Mode indicator, the Dock icon count, and the menu-bar name.

## 10. Standalone `.app` export

### 10.1 Prior-art layouts
- **[V] Sikarugir** (Wineskin successor; Kegworks was renamed and then replaced by it per [community notes](https://gist.github.com/gangstead/7f4047145aee48957219cbb4c77c3489); macOS 14.6+; [README](https://github.com/Sikarugir-App/Sikarugir)). Everything is embedded and self-contained ([source paths](https://github.com/Sikarugir-App/Sikarugir-foss-sources)):

```
Foo.app/Contents/
  Info.plist                      # wrapper keys + CFBundle*
  MacOS/WineskinLauncher          # compiled launcher
  Configure.app                   # per-wrapper settings GUI
  Frameworks/                     # shared dylibs (replaced on wrapper update)
  Resources/                      # icons, winetricks
  SharedSupport/wine/             # engine (unpacked wswine.bundle from ~/Library/Application Support/... Engines/*.tar.xz)
  SharedSupport/prefix/           # WINEPREFIX: drive_c, dosdevices, system.reg, user.reg, userdef.reg
  SharedSupport/Logs/
```
- **[V] Steam shortcut:** a 3-file stub that launches the game through a URL scheme (above).
- **[I] Porting Kit:** generates Wineskin-style wrappers per game ([dev post 2016](https://steamcommunity.com/discussions/forum/2/364040166672378960)). No current primary layout docs were found.
- **[V]** Whisky posted its maintenance notice on 2025-04-09; the repo is archived and its last push was 2025-05-11 (GitHub API; 00-digest cross-check, previously "archived on 2025-04-09"). Community forks continue ([AppleInsider](https://forums.appleinsider.com/discussion/239965), [frankea/Whisky](https://github.com/frankea/Whisky)).

### 10.2 Proposed wintomac export modes [I]

*00-digest cross-check:* the user's requirement is "Export as **standalone** .app", so **Standalone is the default** and Linked is the lightweight option. That reverses this table's original default. Standalone's size cost is near zero on the same APFS volume when the runtime is copied with `clonefile` (`cp -c`). For Steamworks titles a standalone export still needs a logged-in Windows Steam client (doc 03 §d), so it is "runs without wintomac", not "DRM-free".

| | **Linked** (option) | **Standalone** (default) |
|---|---|---|
| Bundle size | ~2–5 MB | runtime (+ optional game files) |
| Runtime | shared `~/Library/Application Support/wintomac/runtimes/<id>` | `Contents/SharedSupport/runtime/` (D3DMetal only if licence allows; otherwise refer to the user-imported copy) |
| Prefix | library prefix `…/wintomac/prefixes/<game>` | seeded on first run into `…/wintomac/exports/<bundle-id>/` |
| Needs wintomac installed | yes (falls back to a `wintomac://run/<id>` URL) | no |

Reasons to keep the prefix outside the bundle:
1. **[V] Local test:** any write inside a signed bundle breaks the seal (`codesign --verify`: "a sealed resource is missing or invalid").
2. **[V]** App Translocation runs a quarantined app from a read-only randomized path ([Objective-See](https://objective-see.org/blog/blog_0x15.html), [Lapcat](https://lapcatsoftware.com/articles/app-translocation.html)).
3. **[I]** macOS 13+ App Management blocks or prompts when one app modifies another app's bundle and the two are not signed by the same team ([mjtsai summary](https://mjtsai.com/blog/2022/11/07/ventura-app-management/)). Ad-hoc bundles have no team.
4. Saves survive when the `.app` is deleted or replaced.

### 10.3 Info.plist keys for exported apps
| Key | Value | Why |
|---|---|---|
| `CFBundleIdentifier` | `io.github.dsgallups.wintomac.game.<slug>` (unique, stable; aligned with doc 07's app ID, since the project owns no `wintomac.dev` domain) | Dock, TCC, and Game Mode identity |
| `CFBundleName` / `CFBundleDisplayName` | game title | menu bar and Finder |
| `CFBundleExecutable` / `CFBundlePackageType` | launcher / `APPL` | required |
| `CFBundleIconFile` (+ `CFBundleIconName` if `Assets.car`) | `AppIcon` | icon (§10.4) |
| `LSApplicationCategoryType` | `public.app-category.games` (or a subcategory) | Game Mode; [I] Games app library detection ([report](https://allthings.how/explore-the-new-games-app-and-manage-your-game-library-on-macos-26)) |
| `LSSupportsGameMode` | `true` | macOS 26+ ([docs](https://developer.apple.com/documentation/bundleresources/information-property-list/lssupportsgamemode.md)) |
| `GCSupportsGameMode` | `true` | deprecated; macOS 14–15 ([forums](https://developer.apple.com/forums/thread/836878)) |
| `NSHighResolutionCapable` | `true` | backing scale for the launcher UI; Wine Retina is separate (§1) |
| `GCSupportsControllerUserInteraction` | `true` | App Store badge and system controller customization ([docs](https://developer.apple.com/documentation/bundleresources/information-property-list/gcsupportscontrolleruserinteraction.md)); low value for us |
| `LSMinimumSystemVersion` | `15.0` (Rosetta AVX); `26.5` for the ARM64/FEX runtime | gate |
| `NSMicrophoneUsageDescription` | text | [I] voice-chat games trigger the microphone permission prompt (TCC) |
| `CFBundleShortVersionString`, `CFBundleVersion` | export version | updates |

### 10.4 Icons: PE resources to `.icns`
- **[I] Pipeline:**
  1. Parse the PE file with `pelite`, as `exeico` does ([crate](https://rust-digger.code-maven.com/crates/exeico)).
  2. Take the first `RT_GROUP_ICON`, which is what Explorer shows, and rebuild the ICO from `GRPICONDIRENTRY` to `RT_ICON` mappings.
  3. Decode the entries. Entries of 256 px and up are PNG; smaller ones are BMP/DIB with an AND mask.
  4. Pick the largest entry. Generate 16–1024 px sizes, upscaling to 512 and 1024 when needed.
  5. Write the `.icns` with the `icns` crate (PNG-only types ic07–ic14; `ic10` is 512@2x; [docs](https://docs.rs/crate/icns/latest)), or with `/usr/bin/iconutil -c icns` on an `.iconset`. iconutil, sips and actool are present on the dev machine.
  6. Fallback order: the Steam library icon or capsule from our Steam integration, then a generic icon.
- **[V/I] Tahoe:** macOS 26 shrinks non-conforming icons and puts them on a grey squircle ([heise](https://heise.de/-11075561), [successfulsoftware](https://successfulsoftware.net/2025/09/26/updating-application-icons-for-macos-26-tahoe-and-liquid-glass/)). Composite the extracted icon onto our own squircle template (an 824/1024 body with margins) so exports look native. Optionally build an `Assets.car` with `actool`.

### 10.5 Signing, quarantine, Gatekeeper (local tests on macOS 26.6.2 [V])
1. arm64 binaries produced by clang/rustc are automatically **linker-signed ad hoc** (`flags=0x20002(adhoc,linker-signed)`). Apple silicon refuses native arm64 code without a valid signature ([Apple Platform Security](https://support.apple.com/guide/security/rosetta-2-on-a-mac-with-apple-silicon-secebb113be1/1/web/1)).
2. `codesign --force -s - Foo.app` gives a valid bundle signature. `spctl -a -t exec` still reports **"rejected"** because the bundle is not notarized. That only matters when the bundle is quarantined.
3. **An ad-hoc-signed app with a broken seal (Info.plist edited and a file added after signing) launched via `open` when not quarantined.**
4. Bundles written locally by our process get `com.apple.provenance` only, no quarantine, so there is no Gatekeeper prompt and no translocation. This matches the Steam shortcut behaviour.
5. If a user shares an export, for example via a zip download, the recipient's copy is quarantined. Since macOS 15 the Control-click bypass is gone, and the user must use System Settings > Privacy & Security > "Open Anyway" ([Apple, 2024-08-06](https://developer.apple.com/news/?id=saqachfa)).
6. wintomac.app itself is in the same position. Homebrew 5.0 deprecated `--no-quarantine`, and **casks failing Gatekeeper are disabled from 2026-09-01** ([Homebrew #20755](https://github.com/Homebrew/brew/issues/20755)). An unsigned official cask is therefore not viable.

---

## Recommendations for wintomac

1. **Per-game "native feel" profile in recipes.** Write registry and env at launch:
   - Retina: `RetinaMode` + `LogPixels`, set per prefix.
   - Modifiers: Option-as-Alt on by default; Command-as-Ctrl as a per-game toggle.
   - Fullscreen: `CaptureDisplaysForFullscreen` off by default.
   - Sync mode (`msync`/`esync`), `ROSETTA_ADVERTISE_AVX`, and frame cap (DXMT `preferredMaxFrameRate`).
   - MetalFX/DLSS toggles.
2. **Ship SDL2 (or sdl2-compat) inside every runtime.** Default Steam Input off for the Wine Steam client and add a controller test screen. Plan a `GCMouse` raw-input patch as a later or upstream Wine contribution.
3. **Prototype Game Mode and direct-to-display first.** It is the biggest "feels native" unknown. Try loader plist patching (A), the bundle-embedded loader (B), and exec (C) under borderless, green-button, and captured fullscreen. Measure with the Metal HUD and the Game Mode indicator.
4. **Export = tiny arm64 Rust launcher plus immutable bundle.** Standalone by default, as the user requires (runtime APFS-cloned into the bundle), with Linked as an option (00-digest cross-check). Keep prefixes and saves in `~/Library/Application Support/wintomac/…`. Ad-hoc sign after assembly and never write into the bundle afterwards.
5. **Icon pipeline:** PE `RT_GROUP_ICON`, then PNG set, then Tahoe squircle composite, then `.icns` (plus optional `Assets.car`), with Steam artwork as the fallback.
6. **Abstract the CPU-translation backend** (Rosetta x86_64 Wine versus ARM64 Wine + FEX) now. Gate the Rosetta path on macOS 15–27 and the ARM64 path on macOS 26.5+.

## Open questions

1. Does Game Mode engage for a Wine process whose embedded plist is patched (A) or that runs from a bundle's `Contents/MacOS` (B)? Does it need Cocoa full-screen, or is a level-raised borderless window enough?
2. Will Apple's post-macOS-27 "games subset" of Rosetta cover x86_64 Wine? `game-test-tool` on macOS 27 can test this. Should wintomac default to the ARM64/FEX path once a non-CrossOver FEX-for-macOS build exists?
3. Is D3DMetal redistributable inside a standalone export? (This defers to the licensing research doc. Sikarugir links a D3DMetal v4.0 licence PDF.)
4. Does updating an exported ad-hoc bundle from wintomac trigger an App Management prompt on macOS 26? If so, should re-export write a new bundle and swap it atomically?
5. Should we pay for Developer ID signing and notarization (about $99/yr) to get a Homebrew cask and avoid "Open Anyway" for wintomac.app and shared exports?
6. On ProMotion panels, do Wine and DXMT report 120 Hz or 60 Hz to games, and does VRR engage without Cocoa full-screen?
