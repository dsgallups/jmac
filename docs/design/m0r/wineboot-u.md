# M0-R: `wineboot -u` over PrefixLink symlinks (WP-0R.3)

verdict: kept
verdict_builtin: kept
result: PASS
regression: WP-1.2 (task 8: "`wineboot -u` over PrefixLink symlinks matches the M0-R verdict", in `cargo xtask it -- -E 'test(prefix_)'`)

- **Date:** 2026-11-01. **Host:** Apple M4 Max, 48 GB, macOS 26.6.2 (25G83), Rosetta 2. **Team:** Runtime.
- **Runtime:** Sikarugir `WS12WineSikarugir11.0_1` ("wine sikarugir 11.0 (revision 1)"), `$DEV/runtimes/sikarugir-11.0_1/wswine.bundle`, with the Sikarugir lane env of ARCHITECTURE §8.2: `SikarugirAppWine11=1`, `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:/usr/lib`, `VK_DRIVER_FILES=<MoltenVK 1.4.2 ICD>`, `WINEMSYNC=1`, `winemenubuilder.exe,winedbg.exe=d`.
- **Prefix:** an APFS clone (`cp -c -R`, 0.25–0.30 s) of the settled Sikarugir template from spike S01 Q3, `$DEV/prefixes/rt/t-sik` (WoW64; `.update-timestamp` 1790817845 = the runtime's `wine.inf` mtime). The template itself is never written.
- **DLL:** cnc-ddraw 7.1.0.0 `ddraw.dll` (PE32 i386, `e_lfanew` 0x128), sha256 `85e0f7d5…3b03a9`. `run.sh` checks that `$DEV/downloads/cnc-ddraw-7.1.0.0/cnc-ddraw.zip` matches its pin (`0b13ab89…b908`) and that the extracted `ddraw.dll` equals the archive member before using it.
- **Tool:** [tools/m0r/wineboot-u/](../../../tools/m0r/wineboot-u/) (`run.sh`, `lib.sh`, `ddprobe.c`, `summarize.sh`, offline self-test `test.sh`). Outputs: `$DEV/m0r/wineboot-u/runs/<run-id>/`. Evidence run: **20261101-220910** (all four cases, `+setupapi` tracing); untraced timing run: **20261101-221415** (`TRACE=0`, `native-ro` and `builtin-ro`). An earlier full run, 20261101-220036, gave the same outcomes in every case and slot.
- **Safety:** every Wine step ran under `$DEV/wine.lock` (the MILESTONES `wtm_lock`, with the boot-time fix of CCR-0R.3-1), after a leak check that found nothing and before one that found nothing again; every child had a hard deadline (`wineboot -u` 240 s, probe 30 s); `wineserver -w`/`-k` after every Wine step. Nothing rendered: `wineboot` and a `LoadLibrary` probe only, so no GPU load, no fullscreen, no GUI lock.
  - One attempt (run 20261101-220356) refused to start: another team's Wine Steam client was still alive after that team had released `wine.lock`, and our under-lock leak check caught it. Since then `run.sh` waits (at most 30 min, three attempts) for a machine with no Wine process before taking the lock. This is R27 in practice: a released lock does not prove a quiet machine.
- **Labels:** **[M]** measured here. **[S]** upstream Wine 11.0 `dlls/setupapi/fakedll.c` as read on the GitHub mirror (Sikarugir publishes no source, INVENTORY row 2; the traces match the upstream messages). **[I]** inference.

---

## Answer

**On Sikarugir 11.0_1, `wineboot -u` keeps PrefixLink symlinks** in `system32` and in `syswow64`. It rewrites every other builtin DLL in both directories (1528 files) and puts back a deleted one, but it leaves our link and the read-only store file behind it untouched. The 32-bit probe loads cnc-ddraw through the link before and after the update, and reverting the swap gives Wine's originals back byte-identical [M]. No re-apply is needed after an `InPlaceUpgrade` on this lane.

**Why it is kept depends on the store, and one combination is unsafe.** Wine's setupapi opens the existing file *through the symlink* for read and write [M, S]:

| Case | DLL behind the link | Store file | What setupapi did, per pass (x86_64 / WoW64) | `system32` | `syswow64` | 32-bit probe after |
|---|---|---|---|---|---|---|
| `native-ro` (the PrefixLink shape) | as shipped, unstamped | `0444` in a `0555` dir | `failed-to-create(80)` / `failed-to-create(80)` | **kept** | **kept** | cnc-ddraw (native) |
| `builtin-ro` | builtin-stamped clone | `0444` in a `0555` dir | `failed-to-create(80)` / `failed-to-create(80)` | **kept** | **kept** | wine-builtin |
| `native-rw` | as shipped, unstamped | writable | `not-a-fake-dll` / `not-a-fake-dll` | kept | kept | cnc-ddraw (native) |
| `builtin-rw` | builtin-stamped clone | writable | `rewritten` / `rewritten` | **restored** | **restored** | wine-builtin |

- **kept:** the slot is still a symlink to the same store file, and that file's sha256 is unchanged.
- **restored:** the slot is still a symlink, but Wine has written its own builtin `ddraw.dll` *through* it, so the store file now holds Wine's DLL (sha256 = the runtime's `lib/wine/<arch>-windows/ddraw.dll`). The link survives; the pinned file behind it does not. `plink_reapply` (the reconcile step) re-cloned both targets and the slots classified `kept` again.
- **replaced** (Wine swaps the link for a regular file) and **removed** never happened.
- The `system32` slot is the one the WP names. cnc-ddraw is a 32-bit DLL, so the real PrefixLink slot for it is `syswow64`; both were linked, each to its own store file, and they behaved the same.

**The builtin-stamped flavour is never useful in a PrefixLink slot anyway:** with `ddraw=n,b` the loader ignored the stamped file and loaded Wine's own builtin (`kind=wine-builtin`, before and after `wineboot -u`), which repeats S01 Q4's "builtin-marked copies in `system32` … not loaded" for DirectDraw [M].

## Mechanism

- Wine's fake-DLL pass (`create_dest_file` in `dlls/setupapi/fakedll.c`) first opens an existing destination for `GENERIC_READ|GENERIC_WRITE` [S]:
  - if that succeeds and the file has no Wine stamp, it logs `… is not a fake dll, not overwriting it` and skips it: `native-rw`;
  - if it succeeds and the file carries the builtin (or placeholder) stamp, it truncates the file and writes Wine's builtin into it: `builtin-rw`. Unix `open` follows the symlink, so the write lands in the store;
  - if the open fails for any other reason than a sharing violation (here `EACCES` on the `0444` target), it takes the "no such file" path and calls `CreateFileW(…, CREATE_NEW)`, which fails with `ERROR_FILE_EXISTS` (80) and logs `failed to create … (error=80)`: both `-ro` cases. Nothing is written and nothing is unlinked [M for the log line, I for the exact branch].
- Neither path ever deletes or renames the destination, which is why no case came out `replaced` [S, M].
- Under WoW64 the 32-bit pass sees `syswow64` as `C:\windows\system32`, so both passes print the same destination path. `setupapi_action` tells them apart by process id: the pid that reinstalled `x86_64-windows\ddrawex.dll` is the `system32` pass and the pid that reinstalled `i386-windows\ddrawex.dll` is the `syswow64` pass [M].
- `wineboot -u` does run the DLL pass: the control (`ddrawex.dll`, deleted from both slots before the update) came back byte-identical to the runtime's builtin in every case, and 1528 of the 1703 regular files in `system32` + `syswow64` had a newer mtime afterwards [M].

## Evidence lines

From run **20261101-220910** (`$DEV/m0r/wineboot-u/runs/20261101-220910/cases/<case>/`), verbatim apart from shortened paths (`…` = `Z:\Users\<user>\Library\Application Support\wintomac-dev`):

`<sik>` = `runtimes\sikarugir-11.0_1\wswine.bundle`, `<run>` = `$DEV/m0r/wineboot-u/runs/20261101-220910/cases`. Pids 0144/0148 are the x86_64 pass, 0158/015c the WoW64 pass.

```
# native-ro: wineboot -u, +setupapi lines about ddraw.dll and the ddrawex.dll control (logs/wineboot-u.ddraw.txt)
0144:err:setupapi:create_dest_file failed to create L"C:\\windows\\system32\\ddraw.dll" (error=80)
0144:trace:setupapi:install_fake_dll L"\\\\?\\…\\<sik>\\lib\\wine\\x86_64-windows\\ddrawex.dll" -> L"C:\\windows\\system32\\ddrawex.dll"
0158:err:setupapi:create_dest_file failed to create L"C:\\windows\\system32\\ddraw.dll" (error=80)
0158:trace:setupapi:install_fake_dll L"\\\\?\\…\\<sik>\\lib\\wine\\i386-windows\\ddrawex.dll" -> L"C:\\windows\\system32\\ddrawex.dll"
# builtin-ro: the same two err lines (0144, 0158) and the same two control lines
# native-rw
0148:trace:setupapi:create_dest_file L"C:\\windows\\system32\\ddraw.dll" is not a fake dll, not overwriting it
015c:trace:setupapi:create_dest_file L"C:\\windows\\system32\\ddraw.dll" is not a fake dll, not overwriting it
# builtin-rw
0148:trace:setupapi:install_fake_dll L"\\\\?\\…\\<sik>\\lib\\wine\\x86_64-windows\\ddraw.dll" -> L"C:\\windows\\system32\\ddraw.dll"
015c:trace:setupapi:install_fake_dll L"\\\\?\\…\\<sik>\\lib\\wine\\i386-windows\\ddraw.dll" -> L"C:\\windows\\system32\\ddraw.dll"

# native-ro: state after wineboot -u (state-after-wineboot-u.txt: slot, stat, sha256)
pfx/drive_c/windows/system32/ddraw.dll lrwxr-xr-x 129 -> <run>/native-ro/store/system32/ddraw.dll 85e0f7d530dfda134793a57cb3e76b0287dcc96892ee57162dd68f47283b03a9
store/system32/ddraw.dll -r--r--r-- 411648 85e0f7d530dfda134793a57cb3e76b0287dcc96892ee57162dd68f47283b03a9
pfx/drive_c/windows/syswow64/ddraw.dll lrwxr-xr-x 129 -> <run>/native-ro/store/syswow64/ddraw.dll 85e0f7d530dfda134793a57cb3e76b0287dcc96892ee57162dd68f47283b03a9
store/syswow64/ddraw.dll -r--r--r-- 411648 85e0f7d530dfda134793a57cb3e76b0287dcc96892ee57162dd68f47283b03a9
pfx/.update-timestamp 1790817845

# builtin-rw: state after wineboot -u. The links survive, but the store files now hold Wine's builtins
# (e80d6a42… = lib/wine/x86_64-windows/ddraw.dll, bc523b28… = lib/wine/i386-windows/ddraw.dll)
pfx/drive_c/windows/system32/ddraw.dll lrwxr-xr-x 130 -> <run>/builtin-rw/store/system32/ddraw.dll e80d6a42340d0fc90cfada15c16f915960d0d8e3bf8d0c8337fcd849c2bb8b35
store/system32/ddraw.dll -rw-r--r-- 421888 e80d6a42340d0fc90cfada15c16f915960d0d8e3bf8d0c8337fcd849c2bb8b35
store/syswow64/ddraw.dll -rw-r--r-- 376832 bc523b28241bdd942b7afd35aad6407c75b20052388e3e66f61326f5ab2cef9e
# builtin-rw: after plink_reapply, both targets are the stamped cnc-ddraw again (c96f6a40…, 411648 bytes)
store/system32/ddraw.dll -rw-r--r-- 411648 c96f6a40d6b7c3b04c45805eb556addb5884526dea9f51155b30f0ee3de0bd0f

# 32-bit probe (ddprobe32.exe, WINEDLLOVERRIDES=ddraw=n,b, WINEDEBUG=+loaddll); identical before and after wineboot -u
native-ro:  00d8:trace:loaddll:build_module Loaded L"C:\\windows\\system32\\ddraw.dll" at 7BAC0000: native
            module=C:\windows\system32\ddraw.dll cnc_export=yes builtin_stamp=no kind=cnc-ddraw
builtin-ro: 00d8:trace:loaddll:build_module Loaded L"C:\\windows\\system32\\ddraw.dll" at 7BAD0000: builtin
            module=C:\windows\system32\ddraw.dll cnc_export=no builtin_stamp=yes kind=wine-builtin

# summarize.sh <run>/.. (summary.txt), abridged
case native-ro: outcome=kept system32=kept syswow64=kept control_ddrawex=restored/restored files_rewritten=1528 wineboot_s=5.620 wineboot_rc=0 probe_before=cnc-ddraw probe_after=cnc-ddraw revert=byte-identical/byte-identical setupapi=failed-to-create(80)/failed-to-create(80) update_timestamp=1790817845->1790817845
case builtin-ro: outcome=kept … probe_after=wine-builtin … setupapi=failed-to-create(80)/failed-to-create(80)
case native-rw: outcome=kept … probe_after=cnc-ddraw … setupapi=not-a-fake-dll/not-a-fake-dll
case builtin-rw: outcome=restored … reapply=target-recloned/target-recloned probe_reapplied=wine-builtin revert=byte-identical/byte-identical setupapi=rewritten/rewritten
verdict: kept
verdict_builtin: kept
result: PASS
runtime_integrity entries_before=5229 entries_after=5229 newer_than_start=0
```

The 32-bit probe reports `C:\windows\system32` because WoW64 redirects it to `syswow64`. In the `builtin-ro` probe Wine names our stamped file but maps its own builtin (no `DDIsWindowed` export).

## Numbers

All [M], from 20261101-220910 unless noted:

| What | Value |
|---|---|
| `wineboot -u`, traced (`+setupapi`) | 5.62 / 5.00 / 4.74 / 4.73 s (native-ro, builtin-ro, native-rw, builtin-rw); rc 0 in all cases. Earlier run 220036: 7.30 / 4.73 / 4.69 / 4.80 s |
| `wineboot -u`, untraced (`TRACE=0`) | 4.78 / 4.83 s (native-ro, builtin-ro; run 20261101-221415; an earlier untraced run gave 4.67 / 4.67 s). Same outcomes as the traced run |
| Files in `system32` + `syswow64` rewritten by `wineboot -u` | 1528 of 1703 regular files, in every case (both links untouched in the `-ro` and `native-rw` cases) |
| Control `ddrawex.dll` (deleted beforehand) | back in both slots in every case, byte-identical to the runtime's builtin |
| Clone of the 308 MB template (`cp -c -R`) | 0.25–0.30 s |
| 32-bit probe | 1.7–2.1 s per run, plus ~4 s for the server to linger out and exit |
| `wine.lock` held per case | 22–29 s (probe, `wineboot -u`, server down, probe, optional reconcile and probe, leak check) |
| `.update-timestamp` | 1790817845 before and after, in every case |
| Sikarugir runtime tree | 5229 entries before and after; 0 newer than the run's start |
| Revert after `wineboot -u` | Wine's original `ddraw.dll` back byte-identical in all 8 slots |
| Leak checks | 0 Wine processes before and after every case under the lock |
| Disk | about 2 MB kept per case (logs, state, store files); each case's prefix clone is deleted after its run |

## Consequences for the design

1. **PrefixLink survives `InPlaceUpgrade` on Sikarugir.** `MigratePrefix` (ARCHITECTURE §8.5) needs no link re-apply after `wineboot -u`. WP-1.2 still runs reconcile afterwards, and it must compare each slot **and the target's sha256** with the manifest, because a write-through (`restored`) leaves the link looking healthy.
2. **The store must really be read-only, and PrefixLink must link only the unstamped (`native`) flavour.** A writable, builtin-stamped target is overwritten through the link on every `wineboot -u`, silently corrupting a pinned artifact. ARCHITECTURE §5 says "read-only tree" without saying how; this run shows file mode `0444` in `0555` directories is enough. Filed as **CCR-0R.3-2** in [contract-changes.md](../contract-changes.md) for WP-1.1 (set modes at commit), WP-1.2 (refuse writable or stamped PrefixLink targets) and WP-1.3a (renderer flavours).
3. **Expected Wine noise.** With a read-only store, every `wineboot -u` logs one `err:setupapi:create_dest_file failed to create L"C:\\windows\\system32\\<dll>" (error=80)` per linked DLL per pass. `wtm-diag` and the §10.5 failure signatures must not classify it as an error.
4. **`.update-timestamp`** stayed `1790817845` across `wineboot -u` on the same runtime, so a later plain launch does not trigger another update [M].
5. **The runtime is not written.** `find` over the Sikarugir tree: same entry count before and after, and no entry newer than the start of the run [M].
6. **Scope.** Only Sikarugir was tested, as the WP asks, and only a same-build update. PrefixLink matters most on the lanes without CX prepend variables (dappermint, Gcenx); they run the same upstream setupapi code, so the same verdict is expected [I]. WP-1.2's regression should cover a dappermint prefix when that lane uses PrefixLink, and a cross-build `InPlaceUpgrade` once a second Sikarugir build is in the catalog.

## Risk status

- **Passed.** The S01 open question ("whether `wineboot -u` restores Wine's own DLLs over our `system32` symlinks") is answered for Sikarugir: it does not, given a read-only store and unstamped DLLs.
- **Design change filed** anyway as a clarification (CCR-0R.3-2), because the unsafe combination (writable + stamped) is easy to reach by accident.
- **Regression owner:** WP-1.2 (Runtime), task 8 and `cargo xtask it -- -E 'test(prefix_)'`. It should assert the four rows above through the product's PrefixLink code: `native-ro` kept, probe still native, revert byte-identical.
- **Side finding:** the MILESTONES `wtm_lock` snippet parses `kern.boottime`'s `usec` field as the boot time, so a lock left by a crash before a reboot is never reclaimed. Filed as **CCR-0R.3-1**.

## Re-run

```sh
cd ~/repo/wintomac   # or the WP worktree
tools/m0r/wineboot-u/test.sh                     # offline self-test: no Wine, no lock on the real $DEV
tools/m0r/wineboot-u/run.sh                      # all four cases, ~2 min plus any wait for wine.lock
TRACE=0 tools/m0r/wineboot-u/run.sh native-ro    # untraced timing
tools/m0r/wineboot-u/summarize.sh "$HOME/Library/Application Support/wintomac-dev/m0r/wineboot-u/latest"
test "$(pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine' | wc -l)" -eq 0   # when nobody else holds wine.lock
```

`KEEP=1` keeps each case's prefix (otherwise only logs, state snapshots and the tiny store files stay, about 2 MB per case).
