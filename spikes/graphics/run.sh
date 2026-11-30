#!/bin/bash
# Run one graphics test case and record raw output + a summary row.
#
#   run.sh <case-id> <lane> <exe-name> [exe args...]
#
# Safety (post-crash rules): the Wine process gets a hard timeout (perl alarm, HARD_TIMEOUT s,
# default 90), the prefix's wineserver is killed afterwards, and free memory is checked first.
#
# Extra environment is passed through from the caller, e.g.
#   WINEDLLOVERRIDES (appended to the base set), WINEDLLPATH, VK_DRIVER_FILES,
#   DXVK_*, DXMT_*, MVK_*, WINE_D3D_CONFIG ...
# Set NOHUD=1 to skip the Metal HUD, PREFIX_LANE to use another lane's prefix.
# Output: results/v2/raw/<case-id>.{out,err,hud,env}, a row appended to results/v2/summary.tsv.
# Exit status: 0 normally; 10 when a GPU-error/hang signature was seen (caller should stop that driver).
set -u
. "$(dirname "$0")/lib.sh"

id=$1 lane=$2 exe=$3; shift 3
lane_env "$lane" || exit 2
export WINEPREFIX; WINEPREFIX=$(prefix_path "${PREFIX_LANE:-$lane}")
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEDLLOVERRIDES="$BASE_OVERRIDES${WINEDLLOVERRIDES:+;$WINEDLLOVERRIDES}"
if [ -z "${NOHUD:-}" ]; then
  export MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1
fi
OUT="$RES/v2"
mkdir -p "$OUT/raw"
raw="$OUT/raw/$id"

wait_for_memory   # from lib.sh: blocks while free memory < 20 %

# list exported vars from bash itself (a child env(1) would show DYLD_* stripped)
for v in $(compgen -e); do printf '%s=%s\n' "$v" "${!v}"; done | grep -E '^(WINE|DYLD_|VK_|DXVK|DXMT|MVK|MTL_|VKD3D|D3DM|ROSETTA|__GL|LIBGL|Sikarugir|CX_|EXTRA_)' | grep -v '^WINEPREFIX=' | sort > "$raw.env"
echo "WINEPREFIX=$WINEPREFIX" >> "$raw.env"
echo "CMD=$WINE $BIN/$exe $*" >> "$raw.env"
echo "HARD_TIMEOUT=${HARD_TIMEOUT:-90}" >> "$raw.env"
echo "MEM_FREE_PCT_BEFORE=$(mem_free_pct)" >> "$raw.env"

# neutral cwd so DXVK/VKD3D caches and logs do not land in the repo
mkdir -p "$OUT/cwd" && cd "$OUT/cwd" || exit 2
t0=$(date +%s)
# Hard timeout: SIGALRM terminates the exec'd wine process after HARD_TIMEOUT seconds.
# /usr/bin/perl is a SIP platform binary, so dyld strips DYLD_* from its environment; re-inject
# them through /usr/bin/env (which sets them after its own launch) so wine still sees them.
# (read them from bash itself: a child /usr/bin/env would already have them stripped)
dyld=(); for v in $(compgen -e | grep '^DYLD_'); do dyld+=("$v=${!v}"); done
/usr/bin/perl -e 'alarm shift; exec @ARGV or die "exec: $!"' "${HARD_TIMEOUT:-90}" \
  /usr/bin/env ${dyld[@]+"${dyld[@]}"} "$WINE" "$BIN/$exe" "$@" > "$raw.out" 2> "$raw.err"
rc=$?
t1=$(date +%s)
# Always tear the prefix down (kills explorer.exe, services, any leftover child).
/usr/bin/perl -e 'alarm shift; exec @ARGV' 20 /usr/bin/env ${dyld[@]+"${dyld[@]}"} "$WINESERVER" -k > /dev/null 2>&1
/usr/bin/perl -e 'alarm shift; exec @ARGV' 20 /usr/bin/env ${dyld[@]+"${dyld[@]}"} "$WINESERVER" -w > /dev/null 2>&1

grep -a 'metal-HUD' "$raw.err" > "$raw.hud" 2>/dev/null

kv() { grep -a -m1 "^$1=" "$raw.out" | cut -d= -f2- | tr -d '\r'; }
verdict=$(grep -a -E '^(PASS|FAIL) ' "$raw.out" | tail -1 | tr -d '\r')
[ -z "$verdict" ] && verdict="NOVERDICT rc=$rc"
[ "$rc" -ge 128 ] && verdict="$verdict (killed by hard timeout/signal $((rc-128)))"
hudn=$(bash "$SPIKE/hudstats.sh" "$raw.hud")
err1=$(grep -a -E 'err:|error|Error|ERROR|fail' "$raw.err" | grep -v -E 'metal-HUD|fixme|winebth|winemenubuilder|ZwLoadDriver' | head -1 | cut -c1-160)
gpuerr=$(grep -a -E 'CommandBufferCallbackError|GPU Hang|GPU hang|kIOGPU|Impacting Interactivity|MTLCommandBufferError|VK_ERROR_DEVICE_LOST|DEVICE_REMOVED|DXGI_ERROR_DEVICE_HUNG' "$raw.err" "$raw.out" | head -1 | cut -c1-200)
row=$(printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
  "$id" "$lane" "$exe $*" "$verdict" "$rc" "$(kv adapter)" "$(kv resolution)" "$(kv mode)" \
  "$(kv first_frame_ms)" "$(kv avg_ms)" "$(kv p99_ms)" "$(kv fps)" "$hudn" "$err1" "$gpuerr")
[ -f "$OUT/summary.tsv" ] || printf 'id\tlane\tcmd\tverdict\trc\tadapter\tresolution\tmode\tfirst_ms\tavg_ms\tp99_ms\tfps\thud\tfirst_err\tgpu_err\n' > "$OUT/summary.tsv"
printf '%s\n' "$row" >> "$OUT/summary.tsv"
printf '%s | %s | rc=%s | %s | %s | avg=%s p99=%s fps=%s | %s | %ss%s\n' "$id" "$verdict" "$rc" "$(kv adapter)" "$(kv resolution)" "$(kv avg_ms)" "$(kv p99_ms)" "$(kv fps)" "$hudn" "$((t1-t0))" "${gpuerr:+ | GPUERR: $gpuerr}"
[ -n "$gpuerr" ] && exit 10
exit 0
