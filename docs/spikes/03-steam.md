# Spike 03: Steam without logging in

- **Date:** 2026-11-01 (second attempt; the first attempt was cut short by a host hard-freeze and forced reboot, cause unknown). Dev Mac: M4 Max, 48 GB, macOS 26.6, Rosetta 2.
- **Scope:** settle what can be settled about Steam with no Steam login. Questions 1-5 from the spike brief. Nothing was typed into any Steam login field; no credential was entered, stored or automated.
- **`$DEV`** = `~/Library/Application Support/wintomac-dev`. Spike scripts live in `spikes/steam/`.
- **Safety envelope used for every Wine run:** a hard timeout (`perl -e 'alarm shift; exec {$ARGV[0]} @ARGV'`, see the pitfalls in Q1), windowed only (no fullscreen, so the GUI lock was never needed), one Wine prefix at a time, `wineserver -k` for that prefix afterwards, memory checked with `memory_pressure -Q` before each heavy step.
- This file is written incrementally; sections appear in the order the work was done.

## State reused from the crashed attempt

- **Downloads (re-hashed today, reused):**
  - `$DEV/downloads/steamsetup/SteamSetup.exe`: 2,380,800 B, sha256 `7d3654531c32d941b8cae81c4137fc542172bfa9635f169cb392f245a0a12bcb`. NSIS PE32 installer, no Authenticode signature visible to `codesign` (expected for a PE). Server headers saved next to it: `Last-Modified: Mon, 20 May 2024`, `ETag: "664bcd75-245400"`. Valve publishes no checksum, so this is TOFU; re-checked against the CDN below.
  - `$DEV/downloads/depotdownloader-3.4.0/DepotDownloader-macos-arm64.zip`: 32,245,964 B, sha256 `60e80c7c496f3f9a079cd3c62036b35d088c27bc0149baf38f009eb57a52f6a5`; extracted to `$DEV/tools/depotdownloader-3.4.0/DepotDownloader` (Mach-O arm64, 85,785,824 B, sha256 `e5588dff…40fa5`) + `LICENSE`.
- **Prefixes from the crashed attempt:**
  - `prefixes/steam-spike` (Sikarugir): half-initialised (`wineboot` failed with `run_wineboot failed to start wineboot 1`, 3 tiny .reg files). Root cause found by the runtime spike: Sikarugir's `ntdll.so` `_exit(1)`s unless `SikarugirAppWine11` is set (see `spikes/runtime/lib.sh`). **Deleted and recreated** as `prefixes/steam-sik`.
  - `prefixes/steam-cx26` (dappermint winecx-gptk 4.8.1, the CX fallback): Steam was installed and bootstrapped there (336,229 KB client update, 18:56:57 to 18:57:20). Kept for comparison only; the primary result below is on Sikarugir.
  - `prefixes/steam-spike-upstream` (Gcenx 11.21): wineboot only. Not used.
- **What the crashed attempt was doing when the Mac froze** (from `$DEV/logs/steam-spike/run2-nogpu.log` and `/Library/Logs/DiagnosticReports/.WindowServer-2026-11-01-190945.ips`):
  - The Wine Steam client (dappermint lane, `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`) had been running for 5.5 min **with no timeout**. The user's native macOS Steam (`steam_osx`, 7 `Steam Helper`) was also running.
  - The freeze was a **WindowServer watchdog kill**: `"monitoring timed out for service" ... "unresponsive work processor(s): WindowServer main thread" ... "40 seconds since last successful checkin"` at 19:09:45. The stackshot lists `steam.exe`, 5 `steamwebhelper.exe`, `steamservice.exe`, two `wineserver`s and a `wineboot.exe` (another spike's prefix). No kernel AGX/GPU fault and no jetsam event were logged in the 2 minutes before. The Wine Steam client kept running after WindowServer was killed: its logs continue until 19:10:43, retrying the CM connection.
  - From 19:07:13 to 19:09:04 WindowServer logged 138 `Clearing datagram buffer for cid 0x115623 ... Data count: ~17000 ... clientMayIgnoreEvents: 1`: one client was not draining its event queue. I could not map that cid to a pid from the unified log.
  - **Verdict: cause not established, but the Wine Steam client is a plausible contributor.** So in this attempt every Steam run has a hard timeout of at most 150 s, the native macOS Steam is not started, and only one prefix runs at a time.

## Q2. DepotDownloader 3.4.0 (osx-arm64)

**Commands and env**
```sh
DEV="$HOME/Library/Application Support/wintomac-dev"
X="$DEV/tools/depotdownloader-3.4.0/DepotDownloader"; H="$DEV/tools/dd-home"   # isolated HOME
# second fetch into an empty dir, to check the first download (upstream publishes no digest for this 2025 release)
curl -sSfL -o "$DEV/downloads/depotdownloader-3.4.0/refetch-<ts>/DepotDownloader-macos-arm64.zip" \
  https://github.com/SteamRE/DepotDownloader/releases/download/DepotDownloader_3.4.0/DepotDownloader-macos-arm64.zip
cd "$H"; perl -e 'alarm shift; exec @ARGV' 30 env -i HOME="$H" PATH=/usr/bin:/bin TMPDIR="$H/tmp" "$X" -V
cd "$H"; perl -e 'alarm shift; exec @ARGV' 90 env -i HOME="$H" PATH=/usr/bin:/bin TMPDIR="$H/tmp" \
  "$X" -app 1007 -os windows -osarch 64 -manifest-only -dir "$DEV/spike-steam/dd-anon-1007"
```

**Results**
- **Integrity.** GitHub's API has `digest: null` for every 3.4.0 asset (published 2025-05-09, before GitHub started recording digests). Asset size 32,245,964 B matches. Two independent fetches give the same sha256 `60e80c7c496f3f9a079cd3c62036b35d088c27bc0149baf38f009eb57a52f6a5` (TOFU; record it in our manifest).
- **Binary.** Mach-O thin arm64, ad hoc signed (`Identifier=DepotDownloader-5555…`), links only system frameworks. `-V`: `DepotDownloader v3.4.0+c553ef4d60c00a4f5fd16c9fe017f569001589ff`, `Runtime: .NET 9.0.4 on Darwin 25.6.0`. No .NET install needed. Usage print: 0.04 s, 40 MB max RSS. No Gatekeeper prompt (no quarantine flag on our own download).
- **No-account run.** `-app 1007` (Steamworks SDK Redist) with no username uses Valve's **anonymous** CM logon ("Using anonymous account with dedicated server subscription"): no account, no credentials, no token written. 4.3 s wall. It resolved depot 1004 (the Windows depot) and manifest `7604377918839582995` (2026-09-15) and wrote:
  - `<dir>/manifest_1004_7604377918839582995.txt`: header (`Manifest ID / date`, `Total number of files: 8`, `chunks: 69`, `bytes on disk: 67863136`, `bytes compressed: 24251776`) then one row per file: `Size Chunks SHA1 Flags Name`.
  - `<dir>/.DepotDownloader/1004_7604377918839582995.manifest` (+ `.manifest.sha`, 20-byte SHA-1), `depot.config` (Deflate-compressed protobuf `InstalledManifestIDs: map<depot, manifest>`), and an empty `staging/`.
  - Nothing outside `-dir`; the isolated HOME stayed empty.
  - `-debug` output does **not** include the app's `buildid`, `installdir` or `oslist`.

**Flags we will use** (from the 3.4.0 usage text and `Program.cs` / `Steam3Session.cs` / `ContentDownloader.cs` at tag `DepotDownloader_3.4.0`, saved under `$DEV/downloads/depotdownloader-3.4.0/src-3.4.0/`):

| Need | Flag(s) | Notes from the source |
|---|---|---|
| QR login | `-qr` | Calls SteamKit2 `BeginAuthSessionViaQRAsync` with `DeviceFriendlyName = "DepotDownloader"`, prints an ASCII QR to stdout (`Use the Steam Mobile App to sign in with this QR code:`) and reprints it when the challenge URL rotates. `-qr` is rejected together with `-username`. |
| Persist the token | `-qr -remember-password` on the first run, then `-username <account> -remember-password` on later runs | `IsPersistentSession = RememberPassword`. After a QR success the refresh token is stored in `LoginTokens[accountName]` **even without `-remember-password`**, but only a persistent session survives. If the stored token is rejected (`Expired`, `Revoked`, `AccessDenied`, …) it is deleted and the run aborts, so wintomac must detect "Access token was rejected" and fall back to `-qr`. |
| Where the token lives | .NET `IsolatedStorageFile.GetUserStoreForAssembly()`, file `account.config` | Deflate-compressed protobuf, **not encrypted**. Holds `LoginTokens`, `GuardData` and `ContentServerPenalty`. Its directory derives from `$HOME`, so wintomac should run DepotDownloader with `HOME=<wintomac data>/depotdownloader-home` (as done here) to keep it out of the user's real profile and delete it on sign-out. The exact subpath appears only after a real login (unverified). |
| Windows build | `-os windows -osarch 64` (and `-language english`) | Default is the host OS (macos), so `-os windows` is mandatory. `-all-platforms` / `-all-archs` exist. |
| Target dir | `-dir <steamapps/common/<installdir>>` | DepotDownloader writes `.DepotDownloader/{depot.config, staging/, <depot>_<manifest>.manifest}` inside that dir. Delete or hide `.DepotDownloader/` after adoption, or the Wine client may flag extra files during a verify (unverified). |
| Manifest output | `-manifest-only` | Writes `manifest_<depot>_<manifest>.txt` per depot and downloads no content. That gives the depot and manifest ids that `appmanifest_<id>.acf` `InstalledDepots` needs. |
| Pin a version | `-depot <id> -manifest <id>` (and `-branch`, `-branchpassword`) | |
| Several instances | `-loginid <u32>` | Required for concurrent runs. |
| Other | `-validate`, `-max-downloads <n>` (default 8), `-cellid`, `-filelist`, `-debug` | |

- **DepotDownloader never writes `appmanifest_*.acf`** (no `appmanifest`/`.acf` string anywhere in its source). wintomac must write it, and it must get `buildid` and `installdir` from PICS (steam-vent, our own CM client, or the Wine client), because DepotDownloader does not print them.

**Verdict:** settled. It runs natively on arm64 with no runtime, the flags are as documented, and token persistence is an unencrypted IsolatedStorage file under `$HOME`. **Unverified (needs login):** the QR flow end to end, the `account.config` path, `-username X -remember-password` reuse, and downloading a paid app.

## Q3. Native QR auth and the owned-games list

**The one live call** (allowed by the brief; it creates a pending challenge that expires on its own; it was never polled or approved, and the response file was deleted after its shape was recorded):
```sh
curl -sS -X POST https://api.steampowered.com/IAuthenticationService/BeginAuthSessionViaQR/v1/ \
  --data-urlencode 'device_friendly_name=wintomac-spike' --data-urlencode 'platform_type=1'
```
- `HTTP/2 200`, `x-eresult: 1`, 0.18 s, **no API key**. Response shape (values redacted):
  ```json
  {"response": {"client_id": "<u64 as string, 19 chars>", "challenge_url": "https://s.team/q/1/<redacted>",
                "request_id": "<base64, 24 chars = 16 bytes>", "interval": 5,
                "allowed_confirmations": [{"confirmation_type": 4}, {"confirmation_type": 3}], "version": 1}}
  ```
  `confirmation_type` 4 = DeviceConfirmation (approve in the Steam app), 3 = DeviceCode.
- **New fact vs. doc 03:** the research call used `platform_type=2` (WebBrowser). `platform_type=1` (**SteamClient**) also works keyless over HTTPS. That matters because only a SteamClient-platform refresh token can be used for a CM logon (downloads, licence list, PICS) **and** to mint web access tokens. A WebBrowser token cannot log on to a CM. So one QR scan can feed both the library and a Rust downloader [I: token audiences per SteamKit2 / steamroom, which both use the SteamClient platform for QR; the CM logon with our token is unverified].
- **GetOwnedGames without credentials:** `GET https://api.steampowered.com/IPlayerService/GetOwnedGames/v1/?steamid=<public example id>&include_appinfo=1` → `HTTP 401`, `text/html` "Unauthorized … Please verify your key= parameter". Adding `access_token=invalid` gives the same 401. So the endpoint needs a key or a valid token, and the error is HTML, not JSON (handle both).

**Rust options** (crates.io API and crate sources downloaded to `$DEV/downloads/crates-inspect/`, 2026-11-01):

| Crate | Version / updated | Licence | QR begin + poll | Refresh-token logon | Owned games | Notes |
|---|---|---|---|---|---|---|
| **steamroom** + **steamroom-client** (landaire/steamroom) | 0.3.0 / 2026-07-15 (repo pushed 2026-08-20, 13 stars) | MIT OR Apache-2.0 | Yes: `LoginBuilder::with_qr()` → `QrLoginFlow { challenge_url(), wait_for_scan() }` over a CM WebSocket, SteamClient platform | Yes: `with_refresh_token(..)` | No (but has PICS access tokens) | A Rust DepotDownloader: depot keys, manifests, CDN pool, delta patching, `DepotJob` downloads. tokio, reqwest 0.13, prost 0.14. Young, one maintainer. |
| **steam-vent** (codeberg) | 0.5.0 / 2026-04-03 | MIT | Proto types only (no QR helper) | Yes: `Connection::access(server_list, account, refresh_token)` | Yes, over CM: `connection.service_method(CPlayer_GetOwnedGames_Request{..})` (example `access_token.rs`) | CM `Player.GetOwnedGames` runs as the logged-in user, so web privacy settings should not apply [I]. |
| **steamguard** (dyc3/steamguard-cli) | 0.18.4 / 2026-07-16 (repo pushed 2026-09-22, 1,081 stars) | crate: MIT OR Apache-2.0 | Yes: `UserLogin::begin_auth_via_qr()` + polling via `api.steampowered.com` protobuf transport | n/a | No | Mature, but blocking reqwest and aimed at the mobile-authenticator role. |
| steam-auth-rs | 0.1.2 / 2026-05-05 | MIT | Yes (`WebApiTransport`) | n/a | No | Young. |
| steam-cm-protocol, steamkit-rs (LGPL-2.1), steam-client-lib | 0.4.1 / 0.1.2 / 0.2.1 | | partial | | | Too young to pick. |

**Minimal HTTP calls** (no crate; each is a keyless form POST to `https://api.steampowered.com/IAuthenticationService/<Method>/v1/`, plus a GET for the library):
1. `BeginAuthSessionViaQR`: `device_friendly_name`, `platform_type=1` → `client_id`, `request_id`, `challenge_url`, `interval` (verified above). Render `challenge_url` as a QR in the Tauri UI.
2. `PollAuthSessionStatus`: `client_id`, `request_id` (base64), every `interval` s. It returns `new_challenge_url` when the code rotates, and finally `refresh_token`, `access_token`, `account_name` (fields per SteamDatabase protobufs; not exercised).
3. `GenerateAccessTokenForApp`: `refresh_token`, `steamid` (and `renewal_type=1` to also rotate the refresh token) → a fresh `access_token` (not exercised). **Note added 2026-11-04 (M2 sitting):** now exercised, and wintomac must not send it. On a SteamClient-platform token (`platform_type=1`) one HTTP POST with `renewal_type=1` answered eresult 63; the CM logon in the same process, under a second later, was refused `AccessDenied`, and every logon after it stays refused. Without the call the same token passed 12 CM logons over 33 minutes. An access token now comes only from `PollAuthSessionStatus` (step 2) and stays in-process; see `crates/wtm-steam/src/auth/mod.rs`. Public record: steam-session's README says SteamClient-platform tokens are refused on this route unless the call runs on an authenticated CM session (since 2025-04-30).
4. `GET https://api.steampowered.com/IPlayerService/GetOwnedGames/v1/?access_token=<jwt>&steamid=<id>&include_appinfo=1&include_played_free_games=1` (not exercised; see the login checklist).
The SteamID is the JWT `sub` claim of the access token, so wintomac never needs `loginusers.vdf` for it.

**Verdict:** settled for v1 as **our own ~150-line reqwest module for steps 1-3** (no protobuf dependency; form fields and JSON suffice), storing the refresh token in the Keychain. Library: Web API `GetOwnedGames` with the access token first; fallback is steam-vent's CM `Player.GetOwnedGames` with the same refresh token. The Rust-downloader track should evaluate **steamroom-client** (QR + refresh-token logon + depot download, permissive licence) before steam-vent; it could remove DepotDownloader's separate QR scan. **Unverified:** polling to completion, token audiences in practice, GetOwnedGames on a private profile, and steamroom/steam-vent logon with our token.

## Q4. Reading the native macOS Steam data (read-only)

**Commands and env** (the native Steam client was not started; files were only opened for reading; `config.vdf`, `local.vdf`, `localconfig.vdf` and `userdata/` were never opened):
```sh
DEV="$HOME/Library/Application Support/wintomac-dev"
export CARGO_HOME="$DEV/cargo-home" CARGO_TARGET_DIR="$DEV/spike-steam/target"   # crates downloaded only under $DEV
cd spikes/steam/vdf-probe && cargo build --release                               # keyvalues-parser =0.2.4, steam-vdf-parser =0.1.2
perl -e 'alarm shift; exec {$ARGV[0]} @ARGV or die' 60 "$CARGO_TARGET_DIR/release/vdf-probe"   # default root: ~/Library/Application Support/Steam
python3 -I spikes/steam/appinfo_walk.py                                          # independent header walk, no VDF parser
```
`vdf-probe` (spike code in `spikes/steam/vdf-probe/`) prints key paths with every id-like key collapsed to `<id>`, plus counts. It prints no values except Steam's enum-like fields (`oslist`, `osarch`, `type`, `StateFlags`). No account name, SteamID, persona, path or appid is recorded here.

**Results** (whole probe: 0.02 s wall, 31 MB max RSS)

| File | Format confirmed | Structure (ids collapsed) | Counts |
|---|---|---|---|
| `config/loginusers.vdf` (230 B) | text KeyValues, root `users` | `users/<steamid64>/{AccountName, PersonaName, RememberPassword, WantsOfflineMode, SkipOfflineModeWarning, AutoLogin, timestamp}` | 1 user |
| `config/libraryfolders.vdf` and `steamapps/libraryfolders.vdf` (478 B each) | text, root `libraryfolders` | `libraryfolders/<n>/{path, label, contentid, totalsize, update_clean_bytes_tally, time_last_update_verified, apps/<appid> = size}` | 1 library folder, 8 apps listed |
| `steamapps/appmanifest_<appid>.acf` | text, root `AppState` | `appid, universe, name, StateFlags, installdir, lastupdated, LastPlayed, SizeOnDisk, StagingSize, buildid, LastOwner, DownloadType, UpdateResult, BytesToDownload, BytesDownloaded, BytesToStage, BytesStaged, TargetBuildID, AutoUpdateBehavior, AllowOtherDownloadsWhileRunning, ScheduledAutoUpdate, InstalledDepots/<depot>/{manifest, size}, InstallScripts/<depot>, UserConfig/language, MountedConfig/language` | 8 files; `StateFlags` 4 (installed) ×7, 6 (installed + update required) ×1; 14 `InstalledDepots` entries; 8/8 `installdir` dirs exist under `steamapps/common/` |
| `appcache/appinfo.vdf` (1,958,964 B) | binary, magic `0x07564429` (v41, string table), universe 1 | `<appid>/appinfo/{appid, common, config, depots, extended, install, ufs, albummetadata, public_only}`; the full depth-3 key list is in the probe output | **690 apps** (the Python walker agrees: 690 entries, string table of 3,993 keys at offset 1,922,583); parse time **7.3 ms** |
| `appcache/packageinfo.vdf` (67,899 B) | binary, magic `0x06565528` (v40) | `<packageid>/{packageid, change_number, sha1, <packageid>/{packageid, billingtype, licensetype, status, appids, depotids, appitems, extended}}` | 234 packages, 0.9 ms |

- **Per-app platform data parses.**
  - `appinfo/common/oslist` is present for 526 of 690 apps. Distribution: windows 176, linux+macos+windows 179, linux+windows 63, macos+windows 54, linux 32, macos 13, linux+macos 1, empty 6, unexpected tokens 2, absent 151 (mostly DLC, config and tool entries; types: game 223, dlc 222, tool 146, config 58, demo 10, music 9, application 7, beta 1, video 1).
  - `appinfo/config/launch/<n>/config/oslist` (per launch entry, 878 entries): windows 474, macos 149, linux 145, any-OS 109, other 2.
  - `appinfo/depots/<depot>/config/oslist` (3,126 depots): any-OS 1,524, windows 972, macos 315, linux 295, other combos 20. `osarch` is set on 230 depots, as **int32** (64 ×214, 32 ×16).
  - `appinfo/config/installdir` is present for 436 apps; `appinfo/depots/branches/public/buildid` for 390 apps (an **int32**, not a string).
- **Joining installed apps with appinfo works:** 8/8 installed appids are in appinfo, and 8/8 `acf installdir == appinfo config/installdir`. Their `common/oslist`: macos+windows ×5, linux+macos+windows ×3, so on this Mac every installed title already has a native build (→ `open steam://run/<id>`). 7/8 also have a Windows depot and 8/8 a Windows launch entry.
- **Parser notes for wintomac-core:**
  - `keyvalues-parser` 0.2.4 and `steam-vdf-parser`'s text parser agree on all 8 acf files.
  - `steam-vdf-parser` 0.1.2 parses v41 appinfo and v40 packageinfo with no error; no hand-written packageinfo reader is needed.
  - Binary VDF stores some numbers as int32 (`buildid`, `osarch`, `appid`), so typed accessors must accept both `Str` and `I32`. My first pass, which read strings only, found 0 buildids.
  - `appinfo.vdf` is a **cache of apps this client has seen** (690 entries, including DLC, tools and config apps), not the owned library. Use it for offline hints only.

**Verdict:** settled. Every format named in the brief parses with the two crates already picked in doc 07, in milliseconds, and per-app and per-depot `oslist` is there to classify mac / windows / linux. **Unverified:** a multi-library setup (only one library folder here), and appinfo v42+ if Valve bumps the format.

## Q1. Windows Steam client on the CX-lane primary runtime (Sikarugir 11.0_1)

**Runtime and env** (script: `spikes/steam/sik.sh`; every Wine call goes through `perl -e 'alarm N; exec {$ARGV[0]} @ARGV' /usr/bin/env -i <env> wine ...` from an empty cwd):
```sh
RT="$DEV/runtimes/sikarugir-11.0_1/wswine.bundle"            # WS12WineSikarugir11.0_1, sha256 67e29fb3…200a0e
WINEPREFIX="$DEV/prefixes/steam-sik"  WINEMSYNC=1  WINEDEBUG=fixme-all  WINEDLLOVERRIDES=winemenubuilder.exe=d
LANG=LC_ALL=en_US.UTF-8  SikarugirAppWine11=1                 # without it Sikarugir's ntdll.so _exit(1)s
DYLD_FALLBACK_LIBRARY_PATH="$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib:/usr/lib"
spikes/steam/sik.sh boot        # wine wineboot -i            (timeout 150 s)
spikes/steam/sik.sh install     # wine SteamSetup.exe /S      (timeout 150 s)
SHOT_AT=90 SAMPLE_AT=105 SAMPLE_SECS=30 spikes/steam/sik.sh run r1-bootstrap-nogpu 150 \
    -cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox
# then steam.cfg (below), and:
CDP_AT=40 SHOT_AT=50 SAMPLE_AT=60 SAMPLE_SECS=60 spikes/steam/sik.sh run r2-pinned-nogpu-debug 150 \
    -cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox -cef-enable-debugging
```
- **Two harness pitfalls, now fixed in `sik.sh`; other spikes should copy the fix:**
  - (a) `perl -e 'alarm shift; exec @ARGV' N cmd` with a **single** argument that contains a space goes through `/bin/sh`, fails, and exits 0 silently. Use `exec {$ARGV[0]} @ARGV or die`.
  - (b) `env -i DYLD_FALLBACK_LIBRARY_PATH=… /usr/bin/perl … wine` loses the variable, because SIP strips `DYLD_*` when it execs a protected binary. Put perl **before** `env -i`. Symptom: `Library not loaded: @rpath/libinotify.0.dylib` from Sikarugir's `wineserver`.

**Results**

| Step | Result | Numbers |
|---|---|---|
| `wineboot -i` (fresh 64-bit prefix) | rc 0 | 18 s wall, prefix 308 MB |
| `SteamSetup.exe /S` (2.4 MB NSIS bootstrapper from the CDN, identical `ETag "664bcd75-245400"`, 2,380,800 B and Last-Modified 2024-05-20 on `cdn.cloudflare.steamstatic.com`, `steamcdn-a.akamaihd.net` and `cdn.akamai.steamstatic.com`) | rc 0; did **not** auto-launch Steam | 3 s; `Program Files (x86)/Steam` = `Steam.exe, bin, public, uninstall.exe` (8 MB) |
| First `steam.exe` run (bootstrap) | Two-stage self-update: the 2024 updater pulls the Jan-2026 updater, which pulls client **1792618285** (built Oct 21 2026). Same build the dappermint lane got an hour earlier, and the "stable" build NotProton pins | 19:31:17 → 19:32:00 = **43 s** bootstrap; Steam dir 1,724 MB (961 MB of it `bin/cef`), `package/` 247 MB |
| steamwebhelper | 5 `steamwebhelper.exe` (browser, gpu-process with software GL, network, storage, renderer) + `steamservice.exe` | Webhelper launched 2 s after the final client start (19:32:00 → 19:32:02); 1 s after launch on a warm start (r2: 19:36:14 → 19:36:15) |
| **Login window** | `webhelper.txt`: `SP DesktopLoginWindow_uid0: Created window: size: 700,440 … 'Sign in to': WasHidden 0`. `CGWindowList`: one on-screen layer-0 window, 700×440, owned by the steamwebhelper browser pid. **Rendered content confirmed** through the CEF DevTools endpoint (`-cef-enable-debugging`, `127.0.0.1:8080/json` lists `page 'Sign in to Steam'`; `Page.captureScreenshot` → 700×440 PNG): Steam logo, account-name/password fields, "Remember me", Sign in button and **a rendered QR code** ("Or sign in with QR"). The QR code means the client's CM-side `BeginAuthSessionViaQR` worked. | **6 s** from `steam.exe` start to "Sign in to" on a bootstrapped install (r2); 51 s on the first run including bootstrap |
| `screencapture -x -l <windowid>` | **Not permitted**: `could not create image from window`. This session has no Screen Recording permission, and window titles in `CGWindowList` come back empty for the same reason. The DevTools screenshot above replaces it and needs no TCC permission. | — |
| Idle cost at the login window (`spikes/steam/sample.sh`: CPU from `ps` cumulative-time deltas; memory = summed `top` phys_footprint, and RSS) | 15 processes: 7 Steam (steam.exe, 5 webhelpers, steamservice) + the prefix's wineserver and Wine services | r1: **6.9 % of one core**, 2,208 MB footprint (2,434 MB RSS) over 31 s. r2: **4.6 %**, 2,162 MB footprint (2,385 MB RSS) over 61 s. Largest: browser 522 MB, renderer 492 MB, gpu-process 376 MB, steam.exe 225 MB. Free memory stayed at 91-92 % throughout |
| CM connection at the login screen | Connects (WebSocket CM), then the CM sends `RecvMsgClientLogOnResponse() : 'Try another CM' / 'Failure'` and drops it **every ~62 s**; the client reconnects within 5-11 s. During each gap one `Login: Failed to poll auth session. Result 2. Transport Error: 2` appears. The dappermint lane does exactly the same. | Probably the CM's idle timeout for a connection that never logs on (not seen in Windows logs here), so the QR may flicker or rotate once a minute. **Check during the supervised login.** |
| WindowServer health | During r1/r2 the unified log shows only single `Clearing datagram buffer` lines for assorted clients (all agents), and **no sustained flood** like the 138 lines for one client before the freeze. | — |

**Comparison with the crashed attempt** (dappermint winecx-gptk 4.8.1, same client build, logs in `prefixes/steam-cx26/.../Steam/logs/`): **without** the CEF flags (run1) the renderer hung (`killing unresponsive browser` after 90 s), the GPU process restarted with `--use-gl=disabled`, and no login window appeared within 5 min. **With** `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox` (run2) the login window appeared in 6 s. So the flags are required on dappermint; Sikarugir without flags is tested below.

### Pinning the client build and blocking self-updates

- **`steam.cfg` works.** I wrote `Steam/steam.cfg` (CRLF):
  ```
  BootStrapperInhibitAll=enable
  BootStrapperForceSelfUpdate=disable
  ```
  On the next start `bootstrap_log.txt` says `Suppressing Steam update` straight after the host list. There is **no** `Verifying installation`, and no `Background update loop checking for update` within 150 s; without the file that check runs at about 120 s and fetches `https://client-update.steamstatic.com/steam_client_win64`. The login window still came up in 6 s.
- **Valve's CDN keeps old client builds.** The installed manifest `package/steam_client_win64.manifest` is the text VDF that `client-update.steamstatic.com/steam_client_win64` serves (`"version" "1792618285"` today, 20 packages, each with `file`/`size`/`sha2` and a `zipvz`/`sha2vz` variant). SteamTracking's history of that manifest gives older builds. **All** package files of 1791918634 (2026-10-14), 1788291500 (2026-09-02) and 1784669098 (2026-07-21) still return HTTP 200 at `https://client-update.steamstatic.com/<file>` (37/37 each). So wintomac can pin a build by shipping only the small manifest text (our data, not Valve binaries) and fetching the packages from Valve on the user's machine, verified against `sha2`. Whether installing an older build works is tested below.

- **Installing a pinned build works (tested on an APFS clone of the prefix, `cp -c -R steam-sik steam-sik-pin`).**
  - Staging: `python3 -I spikes/steam/fetch_pinned_client.py <SteamTracking manifest of 1791918634> $DEV/downloads/steam-client-pinned/1791918634` downloaded 19 packages (257,960,877 B, `zipvz` variants) from `client-update.steamstatic.com` in 12 s. Every one matched the manifest's `sha2vz`/`sha2`.
  - Serving: a localhost HTTP server in that directory (`python3 -I -m http.server 18080 --bind 127.0.0.1 -p HTTP/1.1`). The bootstrapper also accepts `-bootstrapperproxy`, `-forcepackagedownload`, `-nobootstrapperupdate`, `-norepairfiles`, `-noverifyfiles` and `-skipinitialbootstrap`, plus the `steam.cfg` keys `BootStrapperInhibitAll`, `BootStrapperInhibitBootstrapperChecksum`, `BootStrapperInhibitClientChecksum` and `BootStrapperInhibitUpdateOnLaunch` (all from `strings` on the Oct-2026 `steam.exe`).

  | Run | What changed | Bootstrap log | Result |
  |---|---|---|---|
  | r4 | `-overridepackageurl http://127.0.0.1:18080/ -forcesteamupdate`, server speaking **HTTP/1.0** (stock Python 3.9 `http.server`) | `1. http://127.0.0.1:18080, /, … source = '-overridepackageurl'` then `Download failed: http error 0`; falls back to `client-update.steamstatic.com` | The server must speak **HTTP/1.1** |
  | r5 | Same, HTTP/1.1 server | `Download skipped: /steam_client_win64 version 1791918634, installed version 1792618285` | **No automatic downgrade**, even with `-forcesteamupdate` |
  | r6 | Moved `package/steam_client_win64.{manifest,installed}` aside, same override | `Downloaded new manifest: … version 1791918634, installed version 0`, fetched only the **6 packages that differ** from our server (the rest matched by name), `Update complete` at +11 s; the restarted updater is "built Oct 13 2026" | `steamui_login.txt`: `Client version: 1791918634`. Login window with QR rendered (DevTools screenshot) 7 s later |

- **Pinning recipe for wintomac** (no Valve binaries redistributed; all packages come from Valve's CDN to the user's machine):
  1. `SteamSetup.exe /S`.
  2. First `steam.exe` run with `-overridepackageurl http://127.0.0.1:<port>/`, where our in-process HTTP/1.1 server serves the **pinned `steam_client_win64` manifest** (shipped in our data) and either proxies or pre-fetches the packages it names from `client-update.steamstatic.com`, verified by `sha2`. The 2024-era stage-1 updater first pulls the frozen `steam_client_win32` 1769731672 transition build from `cdn.steamstatic.com/client/`. That build is unchanged since Jan 2026, so it can stay unpinned. Which host stage 1 uses while the override is set was not tested separately.
  3. Write `steam.cfg` (`BootStrapperInhibitAll=enable`, `BootStrapperForceSelfUpdate=disable`).
  4. To move to a newer validated build, remove `steam.cfg` and launch once with the override serving the new manifest. Upgrades apply directly. Downgrades need `package/steam_client_win64.{manifest,installed}` removed first.
  5. Caveat: whether Valve's CM refuses a client after some age is unknown; 1791918634 (18 days old) reached the QR screen.
- **CEF flags are not required on Sikarugir, but keep them.** r3 (no CEF flags, steam.cfg present): Steam's own GPU probe gave up (`webhelper_gpu.txt`: `Disabling GPU acceleration: Disabled/RuntimeDetect`, `Gpu compositing has been disabled … fall back to software compositing`). Sikarugir logged one `GL_INVALID_FRAMEBUFFER_OPERATION` from `wined3d`. The login window was created twice (+10 s and +13 s); QR page rendered; idle **5.3 %**, 2,272 MB footprint over 30 s; 7 steamwebhelper processes instead of 5. So the flags save a GPU process, a window re-creation and about 4 s. The dappermint lane hangs without them. **Recommended set: `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`** plus `LC_ALL=en_US.UTF-8`, and add `-silent` after the first login.
- **Side finding for the runtime team:** Sikarugir's `wined3d` error message embeds the build path `/Users/gcenx/Documents/GitHub/wine-private/dlls/wined3d/context_gl.c`, so the engine was built from Gcenx's private `wine-private` tree. That matters for the provenance gap in doc 01 §8.

**Verdict:** settled.
- On Sikarugir 11.0_1 (with the Gcenx 11.21 dylibs), the 2026 64-bit client installs, bootstraps in 43 s, starts steamwebhelper, and renders a working login window with a QR code in 6 s. It idles at about 5 % of one core and 2.2 GB.
- `steam.cfg` blocks self-updates.
- A specific build can be installed from Valve's CDN through `-overridepackageurl` and a local HTTP/1.1 server.

**Unverified:** on-screen pixels (no Screen Recording permission; the user can see the window), behaviour after login, `-silent`, and whether the 62-second CM drop disturbs QR login.

## Q5. Checklist for the supervised session with the user's Steam login

**Ready state left on disk:**
- `$DEV/prefixes/steam-sik`: Sikarugir 11.0_1, Steam client 1792618285, `steam.cfg` blocking updates, never logged in.
- `$DEV/tools/depotdownloader-3.4.0/DepotDownloader` with an isolated HOME at `$DEV/tools/dd-home`.
- Helpers in `spikes/steam/`: `sik.sh`, `sample.sh`, `windows.js`, `cdp_shot.py`, `write_acf.py`, `vdf-probe/`.

**Session rules:**
- The user types or scans everything; Claude never touches a login field.
- Close the native macOS Steam first (it was running during the freeze).
- Keep every run under a timeout (`sik.sh run NAME SECS`).
- **Do not pass `-cef-enable-debugging` once logged in**: it exposes an unauthenticated DevTools port on 127.0.0.1:8080.
- Watch WindowServer: `log stream --predicate 'process == "WindowServer" AND eventMessage CONTAINS "Clearing datagram"'`. Stop at the first sustained flood for one `cid`.
- Never print token files or `account.config` contents; check only that they exist.

### A. Windows Steam client login (about 10 min)
1. `spikes/steam/sik.sh run login 600 -cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`. The user scans the QR in Valve's window (or types into it). Record:
   - Seconds to "logged in": `connection_log.txt` `Logged On`, `steamui_login.txt` state change.
   - Whether the QR survives the ~62 s `Try another CM` drop or rotates. If scanning fails, retry right after a reconnect.
   - The Steam Guard path the user saw.
2. Right after login:
   - `HKCU\Software\Valve\Steam\ActiveProcess` in `user.reg` has `pid`, `SteamClientDll64` and a non-zero `ActiveUser`. This is the "client ready" signal for launches.
   - `config/loginusers.vdf` exists in the prefix. Check only that it exists and its key names.
3. Idle CPU/footprint with the library window visible, then minimised (`sample.sh 60 steam-sik`).
4. Quit; relaunch with `-silent` plus the flags:
   - Does it log on with **no UI** (machine-bound token persists)?
   - Idle cost under `-silent`.
   - Time from launch to `ActiveUser` ≠ 0.
5. Optional: open one store page and check the CPU-rastered UI is usable. Do not buy anything.

### B. DepotDownloader + acf adoption (about 15 min; use a small free Steamworks title, e.g. Spooky's Jump Scare Mansion 356670 from the acceptance list)
1. `cd $DEV/tools/dd-home && env -i HOME=$PWD PATH=/usr/bin:/bin DepotDownloader -app 356670 -os windows -osarch 64 -qr -remember-password -manifest-only -dir $DEV/spike-steam/dd-356670-manifests`. The user scans **DepotDownloader's** QR.
   - Record the `Success! Next time you can login with -username …` line, with the name redacted.
   - Record the `account.config` path: `find $DEV/tools/dd-home -name account.config`.
   - Record whether a FreeOnDemand licence was requested.
2. Download: `DepotDownloader -app 356670 -os windows -osarch 64 -username <acct> -remember-password -dir "<prefix>/drive_c/Program Files (x86)/Steam/steamapps/common/<installdir>"`.
   - It must not show a second QR.
   - Record MB/s and wall time.
   - `installdir` comes from the Wine client's `appinfo.vdf` after A: run `vdf-probe` against `<prefix>/.../Steam`.
3. `buildid`: read `appinfo/depots/branches/public/buildid` (an int32) from the Wine client's `appinfo.vdf`. Then: `python3 -I spikes/steam/write_acf.py --appid 356670 --name … --installdir … --buildid … --manifests $DEV/spike-steam/dd-356670-manifests --depot-config <installdir>/.DepotDownloader/depot.config --owner <steamid64> --out "<prefix>/…/Steam/steamapps"`. Remove `<installdir>/.DepotDownloader` afterwards.
4. Start the client `-silent` and record:
   - Does the app show as installed ("Play")?
   - Does `appmanifest_356670.acf` keep `StateFlags 4`?
   - Does `content_log.txt` show a re-download, a verify or nothing?
5. Variants, one at a time: `--owner 0`; `--buildid 0`; acf written while the client is running vs. stopped; leave `.DepotDownloader/` in place.
6. Fallback path: `wine steam.exe -silent steam://install/<appid>` on a second small title. Does the install dialog render (CEF) and does the download finish under msync?

### C. Library and tokens over the Web API (about 10 min; Rust or curl in a throwaway shell, tokens kept in memory only)
1. Our minimal QR flow: `BeginAuthSessionViaQR` (`platform_type=1`), the user scans, poll `PollAuthSessionStatus` until `refresh_token`. Record:
   - The JWT `aud` claim of the refresh token (expect `client` + `web`).
   - Whether `GenerateAccessTokenForApp` mints an access token.
2. `GetOwnedGames?access_token=…&steamid=<sub>&include_appinfo=1&include_played_free_games=1`. Record the count, with the user's profile game details first **Public**, then **Private**. Compare the count with:
   - CM `Player.GetOwnedGames` via steam-vent `Connection::access(…, refresh_token)`;
   - the Wine client's library count.
3. One-QR goal: log steamroom-client on with `with_refresh_token(<the same token>)` and download one depot manifest. If that works, DepotDownloader's separate QR can go.
4. Revocation: sign out in Steam Mobile → "Authorized devices", then check that the refresh token stops working.

### D. Steamworks / DRM handshake (about 10 min)
1. With the client running `-silent` and logged in, start the game exe **directly** in the same prefix and wineserver, with `SteamAppId=356670 SteamGameId=356670` and the game's cwd. Check:
   - `steam_api` init: the game runs past its Steam check, and achievements/overlay are reachable;
   - the client's `console_log.txt` shows a game-process line;
   - `ActiveProcess\RunningAppID`.
2. Same exe while Steam is **not** running: expect `SteamAPI_RestartAppIfNecessary` to relaunch through Steam, or an error.
3. Same exe in a **different** prefix (a second wineserver) while Steam runs: expect failure. This confirms "Steamworks games share the Steam prefix and Wine build".
4. Fallback `wine steam.exe -applaunch 356670`: does it launch, and with which DLL overrides/env does the game inherit?
5. A SteamStub-wrapped title (find one with a `.bind` PE section among owned free titles): does it start via a direct exe launch?
6. Overlay: does `GameOverlayRenderer64.dll` injection break DXMT/D3DMetal? Try once with the overlay disabled in Steam settings.
7. Offline: quit, start the client with Steam set to offline mode, launch the game, and record the DRM behaviour.

### E. Stability (passive, during all of the above)
- Total time the Wine client ran, peak footprint, and any `Clearing datagram buffer` floods or WindowServer hiccups.
- Whether the freeze reproduces with only the Wine client running (no native Steam, no other spikes).

## Implications for the architecture

1. **The Steam prefix lives on the Sikarugir lane, and it works.**
   - The runtime provider must always inject `SikarugirAppWine11=1` and the dylib provider (`DYLD_FALLBACK_LIBRARY_PATH` = Gcenx 11.21 `lib/`) for this lane, and must spawn Wine with the timeout/`env -i` ordering shown in Q1 (DYLD vars survive only if `env -i` is the last hop).
   - The Steam launch profile is a recipe like any other: env `LC_ALL=en_US.UTF-8`; args `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`; `-silent` after the first login.
2. **Treat the Windows Steam client build as a pinned component, like a Wine build.**
   - wintomac ships only the small `steam_client_win64` manifest text for each validated build.
   - `wintomac-core` runs a localhost **HTTP/1.1** package server that serves that manifest and proxies or pre-fetches the packages it names from `client-update.steamstatic.com`, verified by `sha2`. Steam is pointed at it with `-overridepackageurl`, and `steam.cfg` (`BootStrapperInhibitAll=enable`, `BootStrapperForceSelfUpdate=disable`) blocks Valve's self-update.
   - Upgrades apply directly. Downgrades need `package/steam_client_win64.{manifest,installed}` removed first.
   - Valve's CDN still served every package of builds back to July 2026.
   - No Valve binary is redistributed. The user's answer on doc 03 open question 3 (pinning) is still worth getting, since this works against Valve's forced-update model.
3. **Steam health checks come from log and registry files, not screenshots.** The supervisor can tail:
   - `logs/bootstrap_log.txt`: `Suppressing Steam update`, `Download skipped …`, `Update complete`;
   - `logs/webhelper.txt`: `'Sign in to': WasHidden 0`;
   - `logs/steamui_login.txt`: login state;
   - `logs/connection_log.txt`: CM state;
   - `user.reg` `ActiveProcess`.

   For CI (never on a logged-in user's machine), `-cef-enable-debugging` plus `Page.captureScreenshot` gives a pixel check of the login page, QR code included, with no macOS Screen Recording permission. That is the "boot it and screenshot login" CI gate doc 03 asked for.
4. **Budget about 2.2 GB of memory and about 5 % of one core for an idle Steam prefix** (measured at the login window, 15 processes). The prefix is 1.7 GB on disk (961 MB CEF) plus 308 MB of Wine prefix. Start it on demand for Steamworks titles and hide it (`-silent`). Consider stopping it after an idle period when no Steamworks game is running. Post-login numbers are still to be measured (Q5 A3/A4).
5. **Auth module.**
   - Our own reqwest code: `BeginAuthSessionViaQR` with `platform_type=1`, then `PollAuthSessionStatus` and `GenerateAccessTokenForApp`.
   - Keep the refresh token in the Keychain, and take the SteamID from the JWT `sub`.
   - Library: Web API `GetOwnedGames` with the access token. Fallback: steam-vent `Connection::access` + CM `Player.GetOwnedGames`.
   - Downloads: steamroom-client (MIT/Apache) with `with_refresh_token` is the candidate that removes the second QR. Until it is proven, DepotDownloader runs with a wintomac-owned `HOME` per Steam account, because its `account.config` is an unencrypted IsolatedStorage file. Delete that HOME on sign-out, and treat `Access token was rejected` as "re-scan QR".
6. **`wintomac-core` needs an acf writer and PICS data.**
   - DepotDownloader `-manifest-only` gives the depot/manifest ids and sizes; `.DepotDownloader/depot.config` proves completion (`spikes/steam/write_acf.py` implements both).
   - `buildid` and `installdir` must come from PICS (steam-vent/steamroom anonymous or authenticated `PICSProductInfo`) or from the Wine client's `appinfo.vdf`, since DepotDownloader never prints them. Adoption by the client is still unverified (Q5 B).
7. **VDF parsing is settled.**
   - `keyvalues-parser` for text, `steam-vdf-parser` for appinfo v41 and packageinfo v40 (both validated on real files in milliseconds).
   - Accessors must accept `Str` and `I32` for `buildid`, `osarch` and `appid`.
   - Native `appinfo.vdf` is an offline cache of seen apps, good for hints such as per-depot `oslist`, but it is not the owned library.
8. **Process-safety requirements for the launcher and for CI**, from the freeze investigation:
   - Every Wine child gets a supervisor with a hard deadline and a `wineserver -k` cleanup.
   - Never leave a Wine Steam client running unattended in tests.
   - Log WindowServer `Clearing datagram buffer` floods during long runs. The pre-freeze flood came from one unidentified client while the Wine Steam client had been up for 5.5 min; my bounded runs (at most 150 s each, 6 runs) showed no flood. Cause still open.
9. **Open risks carried forward.**
   - The ~62 s CM `Try another CM` drop at the login screen may disrupt QR sign-in. It is identical on both CX builds, and the fallback is the password field in Valve's UI.
   - The CM may refuse old pinned builds after some time.
   - The client build installed today (1792618285) is the same one NotProton pins, so the v1 Steam prefix and the v2 `lsteamclient` research track can share one validated build.
