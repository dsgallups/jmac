#!/bin/bash
# Q2 follow-up: what keys the Rosetta AOT cache? Boot a fresh prefix from
#   hardlink : a tree whose regular files are hard links to the pinned runtime (same inodes, new paths)
#   clone    : a fresh APFS clone (cp -c -R: same bytes, new inodes, new paths)
#   pinned   : the pinned runtime itself (warm reference)
# and record wineboot time plus how long any oahd-helper (Rosetta AOT translator) was alive.
#   q2-aotkey.sh [lane] [variants]     default: ups  "pinned hardlink clone"
set -u
. "$(dirname "$0")/lib.sh"
lane="${1:-ups}"; shift || true
variants="${*:-pinned hardlink clone}"
T="$WORK/aotkey"; mkdir -p "$T"
TSV="$RES/q2-aotkey.tsv"
[ -f "$TSV" ] || printf 'lane\tvariant\troot\twineboot_s\tsettle_s\trc\toahd_busy_s\toahd_max_procs\n' > "$TSV"

sampler_start() { ( while :; do pgrep -x oahd-helper | wc -l | tr -d ' '; sleep 0.25; done ) > "$T/oahd.samples" 2>/dev/null & SAMPLER=$!; }
sampler_stop() { kill "$SAMPLER" 2>/dev/null; wait "$SAMPLER" 2>/dev/null
  awk '$1>0{n++} $1>m{m=$1} END{printf "%.2f\t%d", n*0.25, m}' "$T/oahd.samples"; }

for v in $variants; do
  memcheck
  src="$(lane_root "$lane")"; root="$src"
  case "$v" in
    hardlink) root="$T/$lane-hl-$(date +%H%M%S)"; mkdir -p "$root"; (cd "$src" && pax -rw -l -pe . "$root") ;;
    clone)    root="$T/$lane-cl-$(date +%H%M%S)"; cp -c -R "$src" "$root" ;;
    pinned)   ;;
  esac
  [ "$v" != pinned ] && export ROOT_OVERRIDE="$root"
  [ "$v" = hardlink ] && echo "hardlink check: $(stat -f %i "$src/bin/wineserver") vs $(stat -f %i "$root/bin/wineserver")"
  p="$PFX/aot-$lane-$v"; kill_server "$lane" "$p"; rm -rf "$p"
  sleep 3   # let Spotlight's first pass over the new tree start before timing (it does not translate code)
  sampler_start
  export WTO=240
  r1=$(timeit "$RES/q2-aotkey.log" "$SPIKE/wrun.sh" "$lane" "$p" -- WINE wineboot -i)
  r2=$(timeit "$RES/q2-aotkey.log" "$SPIKE/wrun.sh" "$lane" "$p" -- WINESERVER -w)
  busy=$(sampler_stop)
  unset WTO
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$lane" "$v" "${root#$DEV/}" "${r1% *}" "${r2% *}" "${r1#* }" "$busy" | tee -a "$TSV"
  kill_server "$lane" "$p"
  unset ROOT_OVERRIDE
done
