#!/bin/bash
# Install / remove a renderer in a spike prefix as *symlinks* in system32 (x64) and syswow64 (x86).
# Existing files are moved aside to <name>.wtm-orig and restored by `clear`.
#
#   overlay.sh <prefix-lane> apply <x64-dir|-> <x86-dir|-> <dll> [dll...]
#   overlay.sh <prefix-lane> clear
# MODE=copy uses APFS clones (cp -c) instead of symlinks.
set -u
. "$(dirname "$0")/lib.sh"
pfx=$(prefix_path "$1"); cmd=$2; shift 2
sys64="$pfx/drive_c/windows/system32"; sys32="$pfx/drive_c/windows/syswow64"
manifest="$pfx/.wtm-overlay"

place() { # src dstdir name
  local src=$1 dst=$2/$3
  [ -f "$src" ] || { echo "missing $src" >&2; return 1; }
  if [ -e "$dst" ] || [ -L "$dst" ]; then
    if [ -L "$dst" ]; then rm "$dst"; else mv "$dst" "$dst.wtm-orig"; fi
  fi
  if [ "${MODE:-link}" = copy ]; then cp -c "$src" "$dst"; else ln -s "$src" "$dst"; fi
  echo "$dst" >> "$manifest"
}

case $cmd in
  apply)
    x64=$1 x86=$2; shift 2
    for d in "$@"; do
      [ "$x64" != - ] && [ -f "$x64/$d" ] && place "$x64/$d" "$sys64" "$d"
      [ "$x86" != - ] && [ -f "$x86/$d" ] && place "$x86/$d" "$sys32" "$d"
    done
    [ -f "$manifest" ] && sort -u "$manifest" -o "$manifest"
    ;;
  clear)
    [ -f "$manifest" ] || exit 0
    while IFS= read -r dst; do
      rm -f "$dst"
      [ -e "$dst.wtm-orig" ] && mv "$dst.wtm-orig" "$dst"
    done < "$manifest"
    rm -f "$manifest"
    ;;
  *) echo "usage" >&2; exit 2 ;;
esac
