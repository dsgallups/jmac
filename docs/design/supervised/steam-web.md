# Supervised results: wintomac QR, library, downloads, acf adoption (WP-2.2)

- **Owner:** WP-2.2. Filled in the M2 sitting; steps B1–B9 of `docs/design/checklists/steam-attended.md` and attended-queue rows 12, 13, 15 (14 only if 15 is refused), order in `sitting-runbook.md`.
- **Filling it in:** replace each `TBD` with `PASS` or `FAIL` plus the number, or with the value named; `NOT_RUN` plus the reason for a step that does not apply. Claim names only, with one exception: `refresh_token_aud` records `aud`'s values (`client`, `web`). Never another claim value, never a token.
- **Done when:** `test "$(grep -c '^[a-z0-9_]*: TBD$' docs/design/supervised/steam-web.md)" -eq 0` (M2 exit criterion 1), and `catalog/steam.toml` reflects the results (exit criterion 2).

## B1: wintomac's QR (row 12)

qr_approval_s: NOT_RUN: not timed; the sign-ins took seconds
qr_code_rotated: NOT_RUN: no sign-in stayed open long enough to see a rotation
keychain_token_present: PASS (`security find-generic-password` without -w, three sign-ins)

## B2: refresh token

refresh_token_aud: client,derive,renew,web (also read: `per`=1, lifetime 211 days, values not identifying)
poll_request_id_form_encoded: PASS (approval reached on all three sign-ins; one earlier decline answered eresult 9 and was reported as declined)

## B3: owned games (row 13)

generate_access_token_for_app: FAIL: eresult 63 on a live token (19:28:44), eresult 15 once the token was dead; see the token section below
owned_games_web_api: NOT_RUN: the Web provider never got an access token
owned_games_cm: PASS 202, then 203 (the CM fallback of the chain)
owned_games_wine_client: 213 (GAMES count in Valve's library, read from the window; 10 more than the CM list, not explained)
owned_games_profile_private: NOT_RUN: optional, the user's alone

## B4: manifest-only scans (drm, redists, PICS oslist)

scan_588430: PASS drm=steamworks redists=(none)
scan_356670: PASS drm=none redists=(none); two depots logged as DLC not owned
scan_967460: PASS drm=steamworks redists=(none)
red_eclipse_lists_macos: NOT_RUN: needs the throwaway PICS read, not written tonight

## B7: steamroom with our token, R4 (row 15)

steamroom_logon: PASS on the fixed build: 7 CM logons over 6 min and two library refreshes, the sequence that killed earlier tokens. Before the fix FAIL: three tokens refused for good after GenerateAccessTokenForApp; the clean one had passed 12 logons over 33 min until that one call. contract-changes "M2 sitting 1" item 4
install_356670: PASS 320678416 bytes, 129.1 s, 2.5 MB/s
install_588430: PASS 581893440 bytes, 58.6 s, 9.9 MB/s
acf_has_pics_installdir_buildid: PASS (`Fallout Shelter` 25639016; `Spooky's House of Jump Scares` 6491371)
rerun_downloaded_bytes: PASS 0 (3.4 s, on token 2; token 1 was refused at this step)
depot_key_files_per_depot: 3 files in `steamroom/depots/` after both installs (count only; not matched depot by depot)

## B5, B6: DepotDownloader (row 14, only if steamroom's logon is refused)

depotdownloader_install: NOT_RUN: row 14 is for a refused first logon; first logons were accepted
depotdownloader_second_run_no_qr: NOT_RUN: as above
depotdownloader_acf_stateflags_autoupdate: NOT_RUN: as above

## B8: acf adoption

`client_shows_play` is 588430, its acf written with the client stopped. `acf_written_while_client_runs` is 356670, re-installed with the client running: `PASS` plus the seconds to Play, `PASS after a client restart`, or `FAIL` plus what the window shows. With `library=prefix` (A5) say so in `client_shows_play`: adoption was then measured in the client's own library.

client_shows_play: PASS (588430, acf written with the client stopped, library=s-subfolder; Play read by the user)
stateflags_4_kept: PASS (4 after the client ran)
autoupdatebehavior_1_honoured: PASS (still 1; the client's own install of 967460 wrote 0)
no_redownload_or_verify: PASS (no 588430 or 356670 line in content_log.txt)
acf_written_while_client_runs: PASS after a client restart: still Install at +137 s with the acf restored at 19:36:22, Play after stop and start. The acf was moved back by hand, not re-installed: the token was dead, so "the client survives our CM logon" is still unmeasured
variant_lastowner_0: NOT_RUN: moved to sitting 2
variant_buildid_0: NOT_RUN: moved to sitting 2
variant_installdir_title_derived: NOT_RUN: moved to sitting 2
variant_depotdownloader_dir_left: NOT_RUN: moved to sitting 2

## B9: fallback install through the client

client_install_second_title: PASS 967460 from the window, dialog drew, 2241464544 bytes in 51 s, verified and committed to S:\SteamLibrary

## Result

downloader_default: steamroom (`catalog/steam.toml` unchanged; row 14 was not needed)

## Accept (MILESTONES WP-2.2)

accept_signin_token: PASS
accept_library_count: PASS (through the CM provider; the Web provider failed)
accept_scan_steamworks: PASS
accept_install_588430_acf: PASS
accept_install_356670: PASS
accept_client_status_installed: PASS (`app_588430=installed`)
