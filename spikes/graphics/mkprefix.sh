#!/bin/bash
# Create (or re-use) the per-lane spike prefix: gfx-<lane>. 64-bit new-WoW64, mono/gecko disabled.
#   mkprefix.sh <lane>
# Hard timeout (perl alarm, MKPREFIX_TIMEOUT s, default 180) and wineserver -k afterwards.
set -u
. "$(dirname "$0")/lib.sh"
lane_env "$1" || exit 2
export WINEPREFIX; WINEPREFIX=$(prefix_path "$1")
export WINEDEBUG=-all WINEDLLOVERRIDES="$BASE_OVERRIDES"
mkdir -p "$(dirname "$WINEPREFIX")" "$RES/v2"
wait_for_memory
# (read them from bash itself: a child /usr/bin/env would already have them stripped)
dyld=(); for v in $(compgen -e | grep '^DYLD_'); do dyld+=("$v=${!v}"); done
t0=$(date +%s)
/usr/bin/perl -e 'alarm shift; exec @ARGV or die "exec: $!"' "${MKPREFIX_TIMEOUT:-180}" \
  /usr/bin/env ${dyld[@]+"${dyld[@]}"} "$WINE" wineboot -i > "$RES/v2/wineboot-$1.log" 2>&1
rc=$?
/usr/bin/perl -e 'alarm shift; exec @ARGV' 60 /usr/bin/env ${dyld[@]+"${dyld[@]}"} "$WINESERVER" -w
t1=$(date +%s)
/usr/bin/perl -e 'alarm shift; exec @ARGV' 20 /usr/bin/env ${dyld[@]+"${dyld[@]}"} "$WINESERVER" -k > /dev/null 2>&1
echo "lane=$1 prefix=$WINEPREFIX wineboot_rc=$rc wineboot_s=$((t1-t0)) system32_files=$(ls "$WINEPREFIX/drive_c/windows/system32" 2>/dev/null | wc -l | tr -d ' ')"
