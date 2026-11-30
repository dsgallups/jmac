# 03 — Steam integration: see, download and launch Steam games

Status: research, 2026-11-01 (fact-checked same day; see log). Scope: how wintomac lists a
Steam library, installs Windows (and Linux) builds and launches them with Steamworks/DRM
working. Graphics, Wine builds and Linux-only execution are other topics.

Legend: **[V]** = verified this session (fetched source or tested on the dev machine),
**[S]** = stated by a cited source but not independently tested, **[I]** = my inference.

## TL;DR

- Every Steamworks game calls `steam_api(64).dll`, which needs a **running, logged-in
  Windows Steam client in the same Wine prefix/wineserver**. On macOS today, the only way
  around that is a macOS port of Proton's `lsteamclient` (NotProton, Oct 2026, tied to
  CrossOver 26.3). So **the Windows Steam client in a managed "Steam prefix" is
  required at runtime**, even if something else downloads the game. [I, see section d]
- The weak point is the Windows Steam UI (`steamwebhelper`, which is CEF/Chromium) under
  Wine on macOS. It works in CrossOver 26.x. On stock Wine 11.0 it shows a black window
  unless you force CEF into `--disable-gpu --single-process`. Heroic removed its macOS
  "install Windows Steam" button in Jan 2026 because of "persistent issues". [S]
- Recommended: **QR sign-in in wintomac** (no password ever touches us). **Library from
  `IPlayerService/GetOwnedGames`**, enriched by the keyless `IStoreBrowseService/GetItems`
  (platforms, Steam Deck rating, hashed artwork URLs). **Install** with
  **DepotDownloader (macOS arm64)**, writing a valid `appmanifest_<id>.acf`, and fall back to the
  Windows Steam client (`steam://install/<id>`). *(00-digest cross-check: the original
  draft had these reversed, which contradicted approach B below and its "CEF needed for
  first login only" rationale. Both paths are gated on the acf-adoption prototype.)* **Launch** the game exe
  directly with per-game env while Steam runs `-silent` in the same prefix; fall back to
  `steam.exe -applaunch <id>`.

## 0. What is on the dev machine (verified 2026-11-01)

Native macOS Steam lives at `~/Library/Application Support/Steam/`. I listed file names
and VDF *keys only* (values redacted). [V]

| Path | Observed content (keys) |
|---|---|
| `config/loginusers.vdf` | `users/<SteamID64>/{AccountName, PersonaName, RememberPassword, WantsOfflineMode, SkipOfflineModeWarning, AutoLogin, timestamp}` |
| `config/libraryfolders.vdf` (+ copy in `steamapps/`) | `libraryfolders/<n>/{path, label, contentid, totalsize, update_clean_bytes_tally, time_last_update_verified, apps/{<appid>: <size>}}` |
| `steamapps/appmanifest_<appid>.acf` | `AppState/{appid, universe, name, StateFlags, installdir, lastupdated, LastPlayed, SizeOnDisk, StagingSize, buildid, LastOwner, DownloadType, UpdateResult, BytesTo*/Bytes*, TargetBuildID, AutoUpdateBehavior, AllowOtherDownloadsWhileRunning, ScheduledAutoUpdate, InstalledDepots/<depot>/{manifest,size}, InstallScripts, UserConfig/language, MountedConfig/language}` |
| `userdata/<accountid>/config/` | `localconfig.vdf`, `licensecache` (opaque/encrypted), `remotecache.vdf`, `librarycache/`, `cloudstorage/`, plus `remote/` dirs per app (Steam Cloud) |
| `localconfig.vdf` sections | `UserLocalConfigStore/{Software/Valve/Steam/{apps,...}, friends, apptickets, nettickets, streaming, WebStorage, ...}`. **`apptickets` and `nettickets` are auth material: never read, log or upload.** |
| `appcache/appinfo.vdf` | magic `29 44 56 07` = `0x07564429` = **format version 41** (string table, since June 2024, per [SteamDatabase/SteamAppInfo](https://github.com/SteamDatabase/SteamAppInfo)), universe 1, then a u64 string-table offset. About 1.9 MB. |
| `appcache/packageinfo.vdf` | magic `28 55 56 06` = `0x06565528` = **packageinfo version 40** (PICS token, since Apr 2020, same source). |
| `appcache/librarycache/<appid>/` | 379 per-app folders with `header.jpg`, `logo.png`, `library_600x900.jpg`, `library_hero.jpg`, `library_hero_blur.jpg`, hashed `.jpg`. Usable as an offline artwork cache. [V] |

No `steamcmd` is installed. The native client is a separate process space and ABI from a
Wine prefix: its files can be *read* for hints but cannot satisfy a Windows game's
`steam_api.dll`. [I]

## (a) Windows Steam client inside a Wine prefix (2026)

### Verified/sourced state

- Valve does not support the Windows client under emulation on macOS, per a support reply
  quoted on the forums ([steamcommunity](https://steamcommunity.com/discussions/forum/1/4625853520754546053)). [S]
- The Windows client went **fully 64-bit** in the Dec 19, 2025 update. 32-bit Windows
  support ended Jan 1, 2026 ([Windows Central](https://www.windowscentral.com/gaming/pc-gaming/steams-december-update-finally-brings-a-fully-64-bit-client-to-windows-modernizing-the-platform-after-years-of-partial-support),
  [Linuxiac](https://linuxiac.com/steam-client-now-runs-fully-64-bit-on-windows-10-and-11/),
  [Phoronix](https://phoronix.com/news/Steam-Ending-32-bit-Windows)). Old Wine/macOS
  recipes that relied on `-cef-force-32bit` are obsolete. [V: date/facts; I: obsolescence]
- **CrossOver** (commercial): 25.1.0 (Aug 12, 2025) "Fix for Steam downloads with msync
  enabled" and "Fix for general steam connection issues"; 26.0.0 (Feb 10, 2026) Wine 11.0,
  D3DMetal 3.0, DXMT v0.72; then 26.1.0 (Apr 9), 26.2.0 (Jun 9) and newest 26.3.0
  (Jul 21, 2026), none with Steam notes
  ([changelog](https://www.codeweavers.com/crossover/changelog), [Phoronix](https://phoronix.com/news/crossover-26)). [V]
  It carries macOS Wine changes not upstream, which is why Steam behaves better there [I]
  ([WineHQ bug list](https://list.winehq.org/mailman3/hyperkitty/list/wine-bugs@winehq.org/thread/T3V2Q4QOZ6GNFHNLIM2BY32OKRZFC5L4)).
- **Whisky**: "Maintenance Notice" commit Apr 9, 2025; repo **archived May 11, 2025**
  (GitHub API [V]); its author recommends CrossOver
  ([AppleInsider](https://forums.appleinsider.com/discussion/239965),
  [Neowin](https://www.neowin.net/news/whisky-a-popular-tool-for-playing-windows-games-on-mac-is-almost-dead/)).
  A community fork, [frankea/Whisky](https://github.com/frankea/Whisky) (~1.0k stars, last
  push 2026-10-01), ships Wine 11.0, DXMT and DXVK/MoltenVK, has Steam orchestration code
  and a [Steam Compatibility Guide](https://github.com/frankea/Whisky/blob/HEAD/docs/SteamCompatibility.md)
  (see flags table). [S] **The user's note is confirmed: Whisky development stopped in 2025.**
- **Heroic** 2.17 added a button to automate Windows Steam install on macOS. 2.19
  (Jan 27, 2026) removed it because of "persistent issues"
  ([AlternativeTo](https://alternativeto.net/news/2026/1/heroic-games-launcher-2-19-brings-zoom-games-integration-dxmt-support-on-macos-and-more)). [S]
- **Stock Wine 11.0 + 2026 client** ([notpop/steam-on-m1-wine](https://github.com/notpop/steam-on-m1-wine/), MIT, macOS 26.4, M1):
  Homebrew `wine-stable` 11.0 starts Steam but CEF renders black; a mingw-built
  `steamwebhelper` wrapper "forces CEF into `--disable-gpu --single-process`" (CPU raster).
  It also says Whisky/GPTK "frozen at Wine 7.7" cannot boot the 2026 client. [S, one
  M1 machine; the GPTK Wine-version part is (unverified)]

### Known flags and workarounds (status: historical, re-test before relying)

| Flag / trick | Source | Notes |
|---|---|---|
| Env `LC_ALL=en_US.UTF-8`, `STEAM_DISABLE_CEF_SANDBOX=1`, `STEAM_RUNTIME=0`; DXVK forced per-exe for `steam.exe`/`steamwebhelper.exe` | [frankea/Whisky guide](https://github.com/frankea/Whisky/blob/HEAD/docs/SteamCompatibility.md) (2026-10-01) | Newest community recipe; says a non-UTF-8 locale crashes CEF. Untested by us. |
| `-cef-single-process` | [WineHQ bug 56014](https://list.winehq.org/archives/list/wine-bugs@list.winehq.org/thread/3ROV7L2OZOJC3B6REUUUQVQEYK54FYK6) | CEF needs cross-process rendering. A Wine-specific report says this flag works around it. |
| `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox` | [Steam forum](https://steamcommunity.com/discussions/forum/1/601900667412454196) | Windows-side GPU workaround, not tested under Wine. |
| `-cef-in-process-gpu` + IFEO helper wrapper | [AveYo gist](https://gist.github.com/AveYo/e98a6284d6ab2ba4ad725d605d23fd3e) | Windows-oriented, tied to specific Steam builds. |
| `-no-dwrite` | [Whisky #836](https://github.com/Whisky-App/Whisky/issues/836) | 2024 report: let Steam start. |
| Copy a known-good `bin/cef` folder and block updates with `steam.cfg` | [r/macgaming 2024](https://reddit.birdcat.cafe/r/macgaming/comments/1gkkhva/whisky_error_steamwebhelper_is_not_responding) | Brittle. Shows that **pinning the client build** is a real lever. |
| `-allosarches`, `-udpforce`, `-no-browser` | [community gist list](https://gist.github.com/davispuh/6600880) | `-no-browser` is long dead. `-allosarches` lets the client see depots for other OSes. |

### Driving the client programmatically

- `steam://install/<appid>` and `steam://rungameid/<appid>` are documented browser-protocol
  commands. Some listed commands no longer work ([Valve dev wiki](https://developer.valvesoftware.com/wiki/Steam_browser_protocol)). [S]
- `steam.exe -applaunch <appid> [args]` is a command-line option that launches through Steam
  ([steam(6) man page](https://git.gnous.eu/Alnotz/bazar/raw/branch/master/Man/steam.6)). [S]
- With a running client, `wine steam.exe steam://install/<id>` should hand the URL to the
  running instance over IPC. The install dialog is a CEF dialog, so it needs a working
  `steamwebhelper`. [I] The console command `app_install <id>` (Kaon uses it from the
  console) avoids the store UI ([Kaon](https://github.com/natbro/kaon)). [S]
- **Login inside the Windows client cannot be automated by us.** Its tokens are stored
  machine-bound inside the prefix, and the login screen is CEF. The user signs in once in
  Steam's own UI (QR or password typed into Valve's UI, never ours). [I]

### Performance

- CPU-raster Steam UI is fine for an idle client: start `-silent`, hide after first login. [I]
- The overlay (`gameoverlayrenderer64.dll` hooking D3D) often breaks translation layers:
  plan a per-game "disable overlay" recipe. [I]
- Wine-client downloads go through Wine winsock/file I/O (cf. the CrossOver 25.1 msync
  download fix); a native downloader avoids that. [I]

## (b) Native downloaders: steamcmd, DepotDownloader, own Rust client

### steamcmd (macOS)

- Bootstrap: `https://steamcdn-a.akamaihd.net/client/installer/steamcmd_osx.tar.gz`. The
  HEAD request gives 2,523,751 bytes, Last-Modified 2020-04-02. It self-updates after
  launch. [V] Its CPU architecture is (unverified): **probably x86_64 (Rosetta)** [I].
  That matters because Apple will offer full Rosetta only through macOS 27, then keep "a
  subset" aimed at older unmaintained games
  ([AppleInsider, Jun 10 2025](https://appleinsider.com/articles/25/06/10/macos-27-will-be-the-last-operating-system-to-fully-support-rosetta-2)). [S]
- `+@sSteamCmdForcePlatformType windows` makes it fetch Windows depots. Kaon shows the
  same ConVar in `steam_dev.cfg` flips even the native macOS client to Windows depots
  ([Kaon](https://github.com/natbro/kaon)). [S]
- Gotchas ([SteamCMDHelper](https://github.com/tunbridgep/SteamCMDHelper), [Steam forum](https://steamcommunity.com/discussions/forum/1/492379159713970561)):
  `+force_install_dir` creates a nested `steamapps/` the client ignores; the folder must
  match `installdir` (`+app_info_print`); paths with spaces cause trouble. [S] Our
  `.../Application Support/...` path has a space: use a symlink or space-free root. [I]
- Auth: interactive `+login <user>` with password + Steam Guard in steamcmd's TTY; cached
  in `config/config.vdf` (`ConnectCache`); no QR ([steampkg](https://github.com/ztgasdf/steampkg),
  [Codemagic](https://docs.codemagic.io/yaml-publishing/steam.md)). [S] `+licenses_print`
  lists owned packages ([steamgifts](https://steamgifts.com/discussion/doi5r/getting-all-you-licenses-steamconsolesteamcmd)). [S]
  A PTY wrapper still routes the password through our stdin: weaker than QR. [I]

### DepotDownloader (SteamRE, C#, GPL-2.0)

- Latest release **3.4.0 (2025-05-09)**, with a `DepotDownloader-macos-arm64.zip` asset
  (native arm64, no Rosetta) ([GitHub API](https://api.github.com/repos/SteamRE/DepotDownloader/releases?per_page=3)). [V]
  The repo is active: `master` is 49 commits past 3.4.0 (SteamKit2 3.5.0 bump on
  2026-10-27), so 3.4.0 is 18 months old. A pinned `master` build may be needed if
  Valve's protocol moves. [V/I]
- Flags ([README](https://github.com/SteamRE/DepotDownloader)) [V]: `-qr` ("display a
  login QR code to be scanned with the Steam mobile app"), `-remember-password`,
  `-no-mobile`, `-os windows|macos|linux`, `-osarch 32|64`, `-language`,
  `-all-platforms`, `-dir`, `-validate`, `-manifest-only`.
- The README says .NET 8, but the 3.4.0 tag targets **`net9.0`** and the macos-arm64 zip
  is a **self-contained single-file** publish, so no .NET runtime is needed
  ([csproj](https://github.com/SteamRE/DepotDownloader/blob/DepotDownloader_3.4.0/DepotDownloader/DepotDownloader.csproj),
  [build.yml](https://github.com/SteamRE/DepotDownloader/blob/DepotDownloader_3.4.0/.github/workflows/build.yml)). [V]
  GPL-2.0 (GitHub API [V]): ship it as a separate subprocess, not linked. [I]
- It does not document writing `appmanifest_*.acf`. We must write it so the Wine client
  adopts the install. [S/I]

### Own Rust client (later)

- `steam-vent` 0.5.0 (2026-04-03, "early development"): Steam CM protocol, password +
  Steam Guard, machine tokens, RPC; protobufs in `steam-vent-proto` 0.5.2
  ([docs.rs](https://docs.rs/crate/steam-vent/latest), crates.io API [V]).
- Smaller/younger: `steamkit-rs` 0.1.2 (2026-10-24), `vapour-protocol` 0.4.0 (2026-06-08),
  `steam-auth-rs` 0.1.2 (2026-05-05) [V]. Depot download (manifest + chunk decrypt) is
  not confirmed in any of them. [I]
- **Keyless QR auth over HTTPS** (`IAuthenticationService/BeginAuthSessionViaQR` then
  `PollAuthSessionStatus`): both POST, no API key ([xpaw](https://steamapi.xpaw.me/IAuthenticationService)).
  [V] A keyless form POST with only `device_friendly_name` + `platform_type=2` returned
  200 with `client_id`, `challenge_url` (`https://s.team/q/1/…`), `request_id`,
  `interval: 5`. The poll response carries `refresh_token`, `access_token`,
  `account_name` ([SteamDatabase protobufs](https://github.com/SteamDatabase/Protobufs/blob/master/steam/steammessages_auth.steamclient.proto)). [V]
  Easy to implement natively in Rust with `reqwest`.

### Making the Wine Steam client recognise a pre-downloaded game

1. Download into `<prefix>/drive_c/Program Files (x86)/Steam/steamapps/common/<installdir>`.
   `installdir` comes from PICS/appinfo `config/installdir`.
2. Write `steamapps/appmanifest_<appid>.acf` with `appid`, `name`, `installdir`,
   `StateFlags "4"` (fully installed), `buildid`, `InstalledDepots/<depot>/manifest` and
   `LastOwner` (SteamID64). Use the key set observed in section 0.
3. Start or restart the client. It should treat the app as installed. If buildid or
   manifests mismatch, it will patch or verify instead of redownloading. [I: standard
   community practice. **Must be prototyped.**]

### Credential policy (requirement: never store passwords)

- Preferred: QR via the Steam Mobile app; persist only the **refresh token** in the macOS
  Keychain (`security-framework`), per SteamID64; revoke on sign-out. [I]
- Fallback: credentials typed into **Valve-owned UIs only** (Windows Steam login, or the
  steamcmd/DepotDownloader prompt shown verbatim in a terminal pane).
- Never read native `config.vdf`/`local.vdf` tokens or `localconfig.vdf` `apptickets`;
  send nothing except to `*.steampowered.com`/`*.steamstatic.com`. [I]

## (c) Enumerating the library without the client

| Source | What it contains | Proves ownership? | Needs |
|---|---|---|---|
| `IPlayerService/GetOwnedGames` | appid, name/icon (`include_appinfo`), playtime; `include_played_free_games`, `appids_filter` ([partner docs](https://partner.steamgames.com/doc/webapi/IPlayerService)) | Yes (for visible data) | Web API **key** or user access token. "Visible to you" privacy rule applies [S]. Our own user-authenticated access token should see the user's private library [I] (unverified: the partner docs list only `key`; no source found). |
| CM `ClientLicenseList` + PICS (steam-vent / DepotDownloader / steamcmd `licenses_print`) | packages owned → apps/depots via packageinfo; app details via PICS | Yes, authoritative | Logged-in CM session |
| `config/loginusers.vdf` | SteamID64, AccountName, PersonaName, auto-login flags [V] | No | Read-only local |
| `libraryfolders.vdf` | library roots, installed appids + sizes [V] | No (installed only) | Local |
| `appmanifest_*.acf` | install state, buildid, depots+manifests, language [V] | No | Local |
| `userdata/<id>/config/localconfig.vdf` | per-app LastPlayed/Playtime/LaunchOptions (the latter per Kaon); **also auth tickets** [V] | No | Local, handle carefully |
| `userdata/<id>/` other | `remote/` Steam Cloud files, `760/` screenshots, `config/shortcuts.vdf` non-Steam games [I] | No | Local |
| `appcache/appinfo.vdf` (binary) | cached PICS app info: `common` (name, type, `oslist`, assets), `config` (launch entries per OS, `installdir`), `depots` (per-depot `oslist`/`osarch`) [I, standard; Kaon edits launch/oslist here] | No (cache covers seen apps) | Local, binary parser |
| `appcache/packageinfo.vdf` (binary) | packages → appids/depotids | No (ownership is in the opaque `licensecache`) | Local |
| `appcache/librarycache/<appid>/` | artwork for library items (379 dirs here) [V] | Heuristic only | Local |

**The Steam Web API key cannot be embedded.** The terms say: "keep your Steam Web API key
confidential, and not to share it with any third party". The limit is 100,000 calls/day
([API terms](https://steamcommunity.com/dev/apiterms)). [V] So we either use the user's
QR-derived access token or ask users to paste their own key. That is a bad UX fallback.
[I]

### Rust crates (versions from crates.io API, 2026-11-01 [V])

| Crate | Version / updated | Handles |
|---|---|---|
| `keyvalues-parser` / `keyvalues-serde` | 0.2.4 / 2026-05-17/18 | text VDF parse+render, serde. Use for acf/libraryfolders/loginusers/localconfig, and for **writing** acf. |
| `vdf-reader` | 0.3.4 / 2026-07-11 | text VDF (icewind) |
| `steamlocate` | 2.1.1 / 2026-08-13 | finds Steam root, libraries, app manifests, shortcuts. For a Wine prefix, pass the path explicitly. [I] |
| `steam-vdf-parser` | 0.1.2 / 2026-07-14 | zero-copy text+binary. `parse_appinfo` handles `0x07564428` (v40) and `0x07564429` (v41, string table), which matches our file; **`parse_packageinfo`** handles packageinfo v39/v40 ([README](https://github.com/mexus/steam-vdf-parser)) [S] |
| `new-vdf-parser` | 0.2.0 / 2025-10-13 | appinfo.vdf + shortcuts.vdf (from Steam-Art-Manager). v41 support not confirmed. [I] |
| `steam_shortcuts_util` | 1.1.9 / 2026-10-02 | read/write `shortcuts.vdf` |

`packageinfo.vdf` (v40): `steam-vdf-parser` claims support; validate it on our file
before writing our own (~150 LOC). [S/I]

## (d) Steamworks DRM and `steam_api.dll`

- The Steam DRM wrapper (SteamStub) "verifies game ownership and ensures that Steamworks
  features work properly by launching Steam before launching the game". It does not
  support .NET games, which use `SteamAPI_RestartAppIfNecessary` instead
  ([partner docs](https://partner.steamgames.com/doc/features/drm)). [S]
- `steam_api(64).dll` loads the *running client's* `steamclient(64).dll`. It finds it
  through `HKCU\Software\Valve\Steam\ActiveProcess` (pid, `SteamClientDll[64]`) and talks
  to it over IPC. [I; partly V: Proton's `steam_helper` writes `ActiveProcess\pid`
  ([steam.cpp, proton_9.0](https://github.com/ValveSoftware/Proton/blob/proton_9.0/steam_helper/steam.cpp));
  the `SteamClientDll` lookup is (unverified)] Under
  Wine that only works when the client and the game share **one prefix and one
  wineserver**. So the game must run with the same Wine build as the Steam client. [I]
- Proton solves this with **`lsteamclient`**, "a Win32 build of the Steamworks API ...
  trampolines ... into `steamclient.so`", plus `steam_helper` (a `steam.exe` stand-in that
  sets the registry) ([WineHQ wineconf post](https://list.winehq.org/mailman3/hyperkitty/list/wineconf@winehq.org/message/FAZBAR2GR3CUTZVAIJBED5CHY57UONRG)). [S]
- **NotProton** ([repo](https://github.com/NotProtonNot/NotProton), [iThinkDifferent, Oct 9 2026](https://www.ithinkdiff.com/notproton-steam-play-macos/)):
  - Force-enables the inert Steam Play in **native macOS Steam**, with a macOS port of
    `lsteamclient` and of Proton 9's steam-helper; patches a CrossOver copy in
    `~/Library/Application Support/notproton/runners/`.
  - Requires CrossOver 26.3 or Previews 20260821/20261006/20261015 and exact Steam builds
    (stable 1792618285, beta 1792626604); Rosetta or FEX. VAC games run in Insecure Mode.
  - Licenses ([NOTICE](https://github.com/NotProtonNot/NotProton/blob/HEAD/NOTICE)): GPL-3.0
    bulk, `lsteamclient` Steamworks SDK license, steam-shim BSD-3. Created 2026-09-23,
    2,376 stars on 2026-11-01. [V]
- **Kaon** ([natbro/kaon](https://github.com/natbro/kaon), Apache-2.0) does the same via
  `steam_dev.cfg` + `libraryfolders.vdf` + `appinfo.vdf` edits. Its `lsteamclient` was not
  working. It needs the Windows Steam in a CrossOver bottle running for Steamworks and
  ownership. It warns that forcing Windows depots can break macOS installs, e.g. BioShock
  (7670). [S]
- Implications for wintomac [I]:
  1. **Short term**: one managed **Steam prefix per user + per Wine build**; its games must
     launch with that Wine build, so graphics backends must be switchable *per process*
     (DLL overrides/env). **This constrains the Wine/graphics topics.**
  2. A game needing another Wine build needs its own prefix *with its own Steam* (a few
     hundred MB and a second login).
  3. **Long term**: an `lsteamclient`-style bridge to native macOS Steam (NotProton shows
     it is feasible) removes the CEF problem; the Steamworks SDK license needs review first.
  4. Kernel anti-cheat is out of scope. VAC-protected multiplayer may not work.
  5. An **exported standalone .app** for a Steamworks game still starts the Windows client
     (or a bridge), logged in: "standalone launcher", not DRM-free.

## (e) Metadata and artwork

- **Fixed CDN paths work for older apps only.** `500`, `1245620`, `2358720` return 200 on
  `header.jpg`, `library_600x900(_2x).jpg`, `library_hero.jpg`, `logo.png`,
  `capsule_231x87.jpg` under `shared.akamai.steamstatic.com/store_item_assets/steam/apps/<id>/`,
  `cdn.cloudflare.steamstatic.com/steam/apps/<id>/` and `steamcdn-a.akamaihd.net/steam/apps/<id>/`.
  PEAK (`3527290`) returns **404** there (only `library_hero.jpg` is 200); its assets live
  under content hashes such as `…/3527290/31bac6…/header.jpg`. [V]
- **`IStoreBrowseService/GetItems` (keyless, batch)**: `input_json` with `ids:[{appid}]`
  and `data_request:{include_assets, include_platforms}`. [V] It returns
  `assets.asset_url_format` (`steam/apps/<id>/${FILENAME}?t=…`) plus hashed `header`,
  `library_capsule(_2x)`, `library_hero(_2x)`, `main_capsule`, `small_capsule`,
  `community_icon`, `last_modified`; and `platforms` with `windows`/`mac`/`steamos_linux`
  (keys absent when false), `steam_deck_compat_category`, `steam_os_compat_category`,
  `steam_frame_compat_category`, `steam_machine_compat_category`.
  - Prefix `asset_url_format` with `https://shared.akamai.steamstatic.com/store_item_assets/`;
    Deck category 3 ≈ Verified, 2 ≈ Playable, a compat hint next to ProtonDB. [I]
- **`store.steampowered.com/api/appdetails?appids=<id>`**: one app per call. `platforms`
  is `{windows, mac, linux}` booleans, and `header_image` is already hashed for new apps.
  Multi-appid returns **HTTP 400** with or without `filters=platforms`; only
  `filters=price_overview` accepts several appids (200). [V] Cache aggressively; it is
  rate-limited (community-reported, figure unverified).
- **appinfo `depots/*/config/oslist`** is the most precise "is there a Windows/Linux
  build" signal, at depot granularity (e.g. a Windows-only DLC). It is available locally
  from the native client's `appinfo.vdf` cache or live via PICS. [I]
- Offline: reuse `appcache/librarycache/<appid>/` from native Steam when present. [V]

## Approach comparison

| | A: Windows Steam does everything | B: Native downloader + Windows Steam as runtime | C: Native macOS Steam + lsteamclient bridge |
|---|---|---|---|
| Library | client UI (CEF) or our Web API view | our Web API view | native Steam UI |
| Download | Wine client (msync/IO risk) | DepotDownloader arm64 / own Rust client | native client with Windows platform forced |
| DRM/Steamworks | works | works (client must run `-silent`) | needs ported `lsteamclient` |
| Fragility | high (every Steam update can break CEF) | medium (CEF needed for first login only) | high (pinned Steam + CrossOver builds today) |
| Effort | low | medium | very high |
| Verdict | fallback | **v1 default** | v2 research track |

## Recommended end-to-end flow (v1)

1. **Detect** native Steam (`steamlocate`). Read-only prefill of SteamID64 / PersonaName
   from `loginusers.vdf`, installed macOS games from `libraryfolders.vdf`, and art from
   `librarycache`.
2. **Sign in (wintomac)**: QR via `IAuthenticationService` → refresh token in Keychain →
   mint access tokens as needed. Never accept a password.
3. **Library**:
   - `GetOwnedGames(include_appinfo, include_played_free_games)` with the access token;
     fallback CM license list + PICS (steam-vent); last resort a user-supplied API key.
   - Enrich in batches of ~50 via `GetItems` (platforms, Deck category, hashed art), plus
     ProtonDB plus our recipes. Cache in SQLite with a TTL. 
4. **Classify**: `mac` → "Play in Steam" via `open steam://run/<id>` (native, no Wine);
   `windows` → Wine path; `steamos_linux` only → Linux path (other topic), download with
   DepotDownloader `-os linux`; neither → hide or mark unsupported.
5. **Provision the Steam prefix** (once per Wine build): install `SteamSetup.exe`, apply
   the CEF workaround set our CI found working for the pinned client, start with
   `-silent`, and show the Steam window only for the one-time login (QR in Steam's UI).
   Pin the client build (see risks); upgrade only after CI passes.
6. **Install** *(order swapped by the 00-digest cross-check so that it matches approach B)*:
   - Default: DepotDownloader
     `-app <id> -os windows -osarch 64 -dir <steamapps/common/installdir> -qr`, then write
     the acf and restart the client so it adopts the install. This costs one extra QR scan
     (DepotDownloader keeps its own token) until a `steam-vent` downloader can reuse
     wintomac's refresh token.
   - Fallback (adoption fails, or a title needs Steam's install scripts):
     `wine steam.exe -silent steam://install/<id>` (or console `app_install`). Progress comes
     from polling `appmanifest_<id>.acf` (`BytesDownloaded/BytesToDownload`, `StateFlags`).
7. **Launch**: wait until the client is running and logged in (`ActiveProcess` pid in the
   prefix registry), then start the game exe **directly** with the per-game
   env/backend/recipe (entry from appinfo `config/launch`; set `SteamAppId`/`SteamGameId`),
   which keeps per-game graphics selection a Steam-spawned child would not get. Recipe
   fallback: `steam.exe -applaunch <id> <args>` for launcher-heavy titles.
8. **Updates/cloud/DLC** stay with the Windows client. We surface status from the acf and
   offer "Update now" via `steam://install/<id>` (Steam updates installed apps).
9. **Uninstall**: delete `common/<installdir>` + acf with the client stopped. Valve's wiki
   now describes `steam://uninstall/<id>` as deleting "cache files", so whether it fully
   uninstalls is (unverified).

## Risks (ranked)

1. **steamwebhelper breakage** after Steam updates (2024 Whisky outage, Heroic 2026).
   Mitigate: pin the client, nightly CI that boots it and screenshots login, B-path so
   only first login needs CEF.
2. **One Wine build per Steam prefix** collides with per-game backends if D3DMetal, DXMT
   and DXVK need different Wine builds.
3. **Valve ToS / unsupported APIs** (DepotDownloader, steam-vent, QR auth) can change
   without notice.
4. **Rosetta narrowing after macOS 27** (macOS 28 keeps only a gaming-oriented subset;
   whether Wine qualifies is unknown) for x86_64 Windows Steam and maybe steamcmd;
   CrossOver Previews already ship FEX ([NotProton](https://github.com/NotProtonNot/NotProton)).

## Recommendations for wintomac

1. Adopt **approach B** for v1: Windows Steam client in a managed per-Wine-build "Steam
   prefix", kept `-silent`, required at runtime for Steamworks/DRM; wintomac owns
   library, art and launch.
2. Implement **QR sign-in natively in Rust** (`IAuthenticationService` over HTTPS), with
   the refresh token in the Keychain. No password field anywhere in wintomac.
3. Library = `GetOwnedGames` (access token: unverified, so prototype it first and keep the
   CM license-list fallback) + `IStoreBrowseService/GetItems` for
   platforms, Deck category and **hashed** artwork. Never hard-code
   `/<appid>/library_600x900.jpg` without a GetItems fallback.
4. Parse text VDF with `keyvalues-parser`/`keyvalues-serde`. Parse binary appinfo with
   `steam-vdf-parser` (validate on our v41 appinfo and v40 packageinfo files first;
   write our own packageinfo reader only if it fails). Treat `localconfig.vdf` tickets
   and all token files as off-limits.
5. Ship **DepotDownloader 3.4.0 macos-arm64** (self-contained, .NET 9) as the default
   subprocess downloader (GPL-2.0, not linked; 00-digest cross-check, was "optional"), with a CI-built pinned `master` as the
   escape hatch, plus an **acf writer** so the Wine client adopts installs.
   Plan a Rust replacement on `steam-vent` later.
6. Launch games **directly in the Steam prefix with per-game env**, with
   `-applaunch` as a recipe fallback. Ask the Wine/graphics teams to guarantee per-process
   backend switching inside one Wine build.
7. Open a **v2 research track**: a macOS `lsteamclient` bridge to native Steam
   (study NotProton/Kaon). Get a license review of the Steamworks SDK terms first.

## Open questions

1. Is a one-time **Steam Mobile QR scan** acceptable as the only wintomac sign-in? A
   pasted personal Web API key would be an optional fallback.
2. Should the Windows Steam window be **hidden by default** (power users can open it), or
   should we just embed the "Steam is running" state?
3. Is it acceptable to **pin the Windows Steam client build** and block self-updates
   until our CI validates a new one? This conflicts with Valve's forced-update model.
4. Does `GetOwnedGames` accept our QR-derived `access_token` for private profiles? This
   needs a prototype (not tested this session).
5. Exact CEF flag set and Wine patches that make the 2026 64-bit client's UI render on
   our pinned Wine 11.x. Can we use CrossOver's open-sourced Wine tree patches?
6. Architecture of current `steamcmd_osx` (x86_64 vs arm64). Is it needed at all if
   DepotDownloader + steam-vent cover downloads?
7. Is redistributing a ported `lsteamclient` (Steamworks SDK license) compatible with
   wintomac's open-source license?

## Fact-check log

Independent check, 2026-11-01 (WebSearch/WebFetch, GitHub and crates.io APIs, local re-runs).

| # | Claim | Verdict |
|---|---|---|
| 1 | Windows Steam fully 64-bit in Dec 19, 2025 update; 32-bit Windows support ended Jan 1, 2026 | Confirmed (Windows Central, Linuxiac, Phoronix) |
| 2 | CrossOver 25.1.0 Steam fixes; 26.0.0 = Wine 11.0 / D3DMetal 3.0 / DXMT v0.72; newest 26.3.0 (Jul 21, 2026) | Confirmed on CodeWeavers changelog; added 26.1.0 and 26.2.0 |
| 3 | Whisky "archived Apr 9, 2025" | **Corrected**: Apr 9 was the maintenance-notice commit; archived May 11, 2025 (GitHub API) |
| 4 | frankea/Whisky "documents no Steam-specific flags" | **Corrected**: has a Steam guide (env set + per-exe DXVK); added to flags table |
| 5 | Heroic 2.19 (Jan 27, 2026) removed the macOS one-click Steam install over "persistent issues" | Confirmed (AlternativeTo) |
| 6 | DepotDownloader 3.4.0 (2025-05-09) latest, macos-arm64 asset, `-qr` and other flags, .NET 8, GPL-2.0 | Release, asset, flags, license confirmed. **Corrected** .NET 8 → net9.0 self-contained; noted 49 unreleased commits |
| 7 | steamcmd_osx HEAD: 2,523,751 bytes, Last-Modified 2020-04-02 | Re-run: confirmed. Architecture still (unverified); I did not download it |
| 8 | Rosetta phased out after macOS 27 (cited TechRadar, which doesn't cover it) | **Corrected source** to AppleInsider; added the macOS 28 gaming-subset nuance |
| 9 | Steam Web API terms: key confidential, 100,000 calls/day | Confirmed verbatim (steamcommunity.com/dev/apiterms) |
| 10 | Keyless QR auth; poll returns refresh/access token + account_name | Confirmed by a live keyless `BeginAuthSessionViaQR` call (200) plus the SteamDatabase protobuf. Poll not exercised |
| 11 | GetItems keyless with hashed assets + platform/compat fields; PEAK 404 on fixed CDN paths | Re-run: confirmed (500 vs 3527290 on two CDNs) |
| 12 | appdetails multi-appid returns 400 with `filters=platforms` | **Refined**: 400 even without filters; 200 only with `filters=price_overview` |
| 13 | appinfo magic `0x07564429` "v29"; packageinfo "v28"; no crate parses packageinfo | Magic re-run: confirmed. **Corrected** names to v41/v40 (SteamDatabase); `steam-vdf-parser` claims packageinfo support |
| 14 | Crate versions (steam-vent 0.5.0 … steam_shortcuts_util 1.1.9) | All 12 re-queried on crates.io: confirmed |
| 15 | NotProton: CrossOver 26.3/Previews, Steam build 1792618285, Insecure Mode, licenses, ~2.4k stars | Confirmed (README, NOTICE, GitHub API: 2,376 stars); added Preview and beta build IDs |
| 16 | Kaon: steam_dev.cfg, appinfo edits, lsteamclient not working, BioShock warning, Apache-2.0 | Confirmed (README) |
| — | Still unverified | GetOwnedGames with an access token on private profiles; `SteamClientDll` registry lookup; `steam://uninstall` semantics; steamcmd arch; GPTK "Wine 7.7" |
