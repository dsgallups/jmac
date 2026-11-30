# Checklist: the supervised Steam session (M2)

- **Owner:** WP-1.8a (Team Steam A). Used by WP-2.1, WP-2.2 and WP-2.3 in the M2 sitting; results go to `docs/design/supervised/{steam-client,steam-web,steamworks}.md`.
- **Source:** spike 03 Q5 (`docs/spikes/03-steam.md`), moved onto the product CLI, plus the Steam Cloud, DLC and redistributable rows of WP-2.3 (ARCHITECTURE §12.2, §12.3).
- **Status of what M1 built** (so the sitting knows what it is testing):
  - `wintomac steam qr-probe`, `signin`, `signout`, `status`, `library [--refresh]`, `scan --manifest-only` and `install` are real. Their non-login parts are tested unattended (`cargo nextest run -p wtm-steam`, `-p wintomac-core -E 'test(steam)'`, `-p wintomac-cli`; `cargo nextest run -p wtm-it --features network -E 'test(steam_web_)'`).
  - **Downloaders:** steamroom (the default) and DepotDownloader 3.4.0 are both wired, and both are proven against Valve with the **anonymous** logon (app 1007: `cargo nextest run -p wtm-it --features network -E 'test(steam_web_)'`). steamroom's logon **with our refresh token** is R4 and is first tried here (row B7). If it is refused, record the EResult the CLI prints (`detail`), install with `--downloader depotdownloader` (rows B5–B6) and set `downloader.default = "depotdownloader"` (WP-2.2 task 6). See contract-changes "WP-1.8a" item 5.
  - **PICS:** every install and manifest-only scan asks PICS through the account's CM session, then anonymously, so the folder is PICS's `installdir`, the acf `buildid` is the branch's build and `--dlc all` resolves to the app's DLC. With DepotDownloader and no PICS (both sessions failing), the folder is the owned-games title (made safe) and `buildid` is 0; row B8's variants cover what the client makes of that.
  - The Windows client (`steam client …`) is WP-1.8b's.

## Session rules (unchanged from spike 03, plus the product's)

- The user types or scans everything. Agents never touch a login field, never read or print a token, `account.config`, `config.vdf`, `local.vdf`, `localconfig.vdf` or `userdata/`. Checks confirm only that a file or Keychain item exists.
- Quit native macOS Steam first.
- Every run is bounded (`--timeout`); one Wine tree at a time under `$DEV/wine.lock`.
- Never pass `-cef-enable-debugging` to a logged-in client.
- Watch WindowServer: `log stream --predicate 'process == "WindowServer" AND eventMessage CONTAINS "Clearing datagram"'` in the background; stop at the first sustained flood for one `cid`.
- Preamble: MILESTONES "Acceptance commands", then `cargo xtask keyhelper` (prints `keyhelper=up-to-date|built` and the helper's `cdhash`). The first Keychain write asks once; the user answers "Always Allow" themselves.
- **Stop: until M3 merges into `main`, no tree without the `int/m2` merge runs any `steam` command on `$DEV/home`** (`git merge-base --is-ancestor int/m2 HEAD` must exit 0, and the preamble's gates must pass). `main` and branches cut from it still POST `GenerateAccessTokenForApp`, which kills the token, and the user must scan a new QR. After any `STOP:` line from the preamble, run nothing here.

## A. Windows Steam client login (WP-2.1, about 10 min)

| # | Step | Record |
|---|---|---|
| A1 | `wintomac steam client start --show --timeout 600`; the user signs in **in Valve's window** (QR or Valve's own fields) | seconds to `Logged On` (`connection_log.txt`); whether the QR survives the ~62 s `Try another CM` drop or rotates; the Steam Guard path the user saw |
| A2 | Right after login | `user.reg` `ActiveProcess` has `pid`, `SteamClientDll64` and a non-zero `ActiveUser` (the readiness signal); `config/loginusers.vdf` **exists** (existence and key names only) |
| A3 | Idle cost, window visible then minimised (`spikes/steam/sample.sh 60 <prefix>`) | CPU %, footprint MB |
| A4 | `wintomac steam client stop && wintomac steam client start --timeout 120` (`-silent`) | logs on with no UI; idle cost; seconds to `ActiveUser != 0` |
| A5 | Whether the client accepts `S:\` (our shared library folder) as a library folder | `library_location` in `catalog/steam.toml` |

## B. wintomac QR, library, downloads and acf adoption (WP-2.2, about 25 min)

| # | Step | Record |
|---|---|---|
| B1 | `wintomac steam signin --timeout 300`: the QR is drawn in the terminal; the user scans **wintomac's** QR with the Steam Mobile app | seconds to approval; whether the code rotated (`The QR code changed:` on stderr); then `security find-generic-password -s "$(wintomac steam status \| sed -n 's/^keychain_service=//p')" > /dev/null && echo token-present` (never `-w`) |
| B2 | The refresh token's claims, **names only**: a one-off `cargo test` helper that reads the item through `wtm-keyhelper get`, prints `jwt::claims(..).aud` and drops the token | `aud` (expect `client` + `web`); the poll's form-encoded `request_id` worked ([I] until now) |
| B3 | `test "$(wintomac steam library --refresh --count \| sed -n 's/^count=//p')" -gt 0` | CM `Player.GetOwnedGames` count (steamroom's CM session with our token, the source every process but the one that did the QR approval reaches; to read it directly, a one-off `cargo test` helper calls `SteamroomCm::owned_games` through `wtm-keyhelper` and prints only the count), with the profile as it is; compare with the Wine client's library count. **Never send `GenerateAccessTokenForApp`:** it answered eresult 63 and killed the token in sitting 1, the product no longer sends it, and only trees at or after the `int/m2` merge are safe near a real token. The Web API `GetOwnedGames` needs the access token cached at approval, so it stays unmeasured. **Optional, user-performed:** the user switches their profile to Private and back; record the count again. Agents never change account settings |
| B4 | Manifest-only scans: `wintomac steam scan 588430 --manifest-only`, `… 356670 …`, `… 967460 …` | `drm=` (is `steam_api*` present?), `redists=`, PICS `oslist` (from the scan's PICS: the account's CM session, else anonymous). If Red Eclipse 2 lists `macos`, M3 criterion 2 uses a Windows override |
| B5 | `wintomac steam install 356670 --downloader depotdownloader`: on the first run the user scans **DepotDownloader's** QR (drawn on stderr) | `account.config` **exists** under `steam/accounts/<acct8>/dd-home` (`find … -name account.config`, never its content); `dd-home/username` exists (mode 0600 in a 0700 folder); MB/s and wall time; `$WINTOMAC_HOME/steam/library/steamapps/appmanifest_356670.acf` exists with `StateFlags 4` and `AutoUpdateBehavior 1`; no `.DepotDownloader/` left in the game folder |
| B6 | A second install (`wintomac steam install 588430 --downloader depotdownloader`) | no second QR (`-username` reuse); `appmanifest_588430.acf` written |
| B7 | **steamroom with our token (R4):** `wintomac steam install 356670 --downloader steamroom`, then `wintomac steam install 588430 --downloader steamroom`, then the 356670 line again | the CM logon with our refresh token and login name is accepted (no second QR) or the EResult it refuses with; depot keys and manifests; MB/s and wall time; the acf has PICS's `installdir` and `buildid`; the re-run prints `downloaded_bytes=0` (resume: nothing fetched); `steam/accounts/<acct8>/steamroom/depots/` has one file per depot |
| B8 | acf adoption: `wintomac steam client start --timeout 120 && wintomac steam status \| grep -q '^app_588430=installed$'` | the client shows **Play**; keeps `StateFlags 4`; honours `AutoUpdateBehavior 1`; `content_log.txt` shows no re-download or verify. Repeat with the acf written while the client runs. Variants, one at a time: `LastOwner 0`; `buildid 0` (what DepotDownloader writes without PICS); `installdir` = our title-derived name; `.DepotDownloader/` left in place |
| B9 | Fallback: `steam.exe -silent steam://install/<appid>` on a second small title | the install dialog renders (CEF); the download finishes under msync |
| B10 | Revocation is **not** tested here: it is the last attended step of the plan (WP-6.4) | — |

## C. Steamworks and DRM (WP-2.3, about 20 min)

| # | Step | Record |
|---|---|---|
| C1 | With the client `-silent`, `cargo xtask with-lock gui -- wintomac run steam:588430 --timeout 300`; the user plays briefly, then quits in-game | `steam_api` init; the client's `console_log.txt` game line; `ActiveProcess\RunningAppID`; Dock name; Game Mode `on` (fullscreen) |
| C2 | The same exe with Steam **not** running | whether `SteamAPI_RestartAppIfNecessary` fires or the game errors; the exact log lines for `signatures.toml`'s DRM class |
| C3 | The same exe in a different prefix (a second wineserver) while Steam runs | expected failure; the error |
| C4 | `steam.exe -applaunch 588430` | which env and DLL overrides the game inherits |
| C5 | 356670 (D3D8 smoke test): `wintomac run steam:356670 --timeout 120` | starts through wined3d (GL-first since CCR-0R.2-2); uses `steam_api`? |
| C6 | A SteamStub title (a `.bind` PE section) among the user's free titles | direct exe launch works or not |
| C7 | Steam overlay with DXMT, then with the overlay disabled in Steam's settings (the user toggles it) | crash, black screen or fine |
| C8 | Offline: quit, start the client in offline mode, launch the game | the DRM behaviour |

## D. Steam Cloud, DLC and redistributables (WP-2.3 tasks 9–11)

| # | Step | Record |
|---|---|---|
| D1 | **Cloud, direct spawn:** on a Cloud-enabled title, launch through our shim (direct spawn) and change a save | does `remotecache.vdf` change; does the client log an upload at exit (`cloud_log.txt`). Write `cloud_direct_spawn: synced` or `not_synced` in `steamworks.md` |
| D2 | **Cloud, `-applaunch`:** the same through `steam.exe -applaunch <id>` | same records; the difference decides `CloudPolicy` (`ViaApi` vs `ViaApplaunch`, §12.3) and `catalog/steam.toml` `cloud.default` |
| D3 | **Auto-Cloud titles:** which of the user's free titles have PICS `ufs/savefiles` (`AppInfo::auto_cloud`) | the list; they default to `-applaunch` if D1 says `not_synced` |
| D4 | **DLC:** if a free title with free DLC is owned, install it with `--dlc all`, then with `--dlc none` into a fresh library (both downloaders apply the list: steamroom through its depot choice, DepotDownloader through `-depot` from PICS; an unowned DLC's depot is skipped) | the game sees the DLC; the acf `InstalledDepots` has the DLC depot (`dlcappid`) with `all` and not with `none` |
| D5 | **Redistributables:** list `installscript.vdf` and `_CommonRedist/` of the downloaded titles (from B4's file lists) | which entries `catalog/redists.toml` must carry (id, path under `_CommonRedist/`, silent args, registry check) |
| D6 | Run each listed redistributable as a `RedistStep` in a snapshot of the prefix (`wintomac prefix snapshot …` first) | exit code, time, the registry check that proves it installed |

## E. Stability (passive, during all of the above)

- Total time the Wine client ran, peak footprint, any `Clearing datagram buffer` flood or WindowServer hiccup.
- Whether the spike-03 freeze reproduces with only the Wine client running.

## Afterwards

```sh
wintomac steam client stop && wintomac doctor --leaks
cargo xtask locks
```

The user stays signed in (M2 exit criterion 3): the Keychain token and the client's machine-bound login stay. `wintomac steam signout` is not part of the sitting.
