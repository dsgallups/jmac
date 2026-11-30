#!/bin/bash
# Make APFS clones of each lane's runtime for the Rosetta AOT-cache experiment (Q2).
#   plain    : cp -c -R of the runtime (same bytes, new path)  -> tells whether the AOT cache is path-keyed
#   resigned : cp -c -R, then every Mach-O re-signed ad hoc with a new identifier (new bytes)
#              -> forces a Rosetta cache miss, i.e. what a fresh install pays on first run
# The pinned runtimes under $DEV/runtimes are never modified.
set -u
. "$(dirname "$0")/lib.sh"
C="$WORK/clones"; mkdir -p "$C"
SALT="${SALT:-$(date +%s)}"

clone() { # src dst
  rm -rf "$2"; mkdir -p "$(dirname "$2")"
  local t0 t1; t0=$(/usr/bin/perl -MTime::HiRes=time -e 'printf "%.3f", time')
  cp -c -R "$1" "$2"
  t1=$(/usr/bin/perl -MTime::HiRes=time -e 'printf "%.3f", time')
  echo "clone $(basename "$1") -> $2 : $(echo "$t1 - $t0" | bc) s, $(find "$2" | wc -l | tr -d ' ') entries"
}

resign() { # dir tag
  local n=0 f
  while IFS= read -r -d '' f; do
    case "$f" in *.dll|*.exe|*.drv|*.sys|*.ocx|*.acm|*.cpl|*.tlb|*.nls|*.ttf|*.ttc|*.fon|*.msi|*.inf|*.png|*.h|*.txt|*.json|*.xml) continue ;; esac
    if file -b "$f" | grep -q '^Mach-O'; then
      codesign -f -s - -i "wintomac.spike.$2.$SALT.$n" "$f" 2>/dev/null && n=$((n+1))
    fi
  done < <(find "$1" -type f -print0)
  echo "resigned $n Mach-O files in $1"
}

targets="${*:-ups cxg sik}"
for t in $targets; do case "$t" in
  ups) clone "$UPS" "$C/ups-plain"; clone "$UPS" "$C/ups-resigned"; resign "$C/ups-resigned" ups ;;
  cxg) clone "$CXG" "$C/cxg-plain"; clone "$CXG" "$C/cxg-resigned"; resign "$C/cxg-resigned" cxg ;;
  sik) clone "$SIK" "$C/sik-plain"; clone "$SIK" "$C/sik-resigned"; resign "$C/sik-resigned" sik
       # separate re-signed copy of the Gcenx lib/ so the sik cold run also pays for its dylib provider
       clone "$UPS/lib" "$C/sik-provider-resigned"; resign "$C/sik-provider-resigned" sikprov ;;
esac; done
