#!/bin/bash
# reg.sh <wine reg args...>: runs `wine reg ...` in the spike prefix under a 30 s hard timeout, then sweep.sh.
. "$(dirname "$0")/../env.sh"
perl -e 'alarm shift; exec @ARGV' 30 "$WINE" reg "$@" 2>&1 | grep -vE '^\s*$|mvk-info|^\s+VK_|^\s+(type|GPU|Metal|supports|Read-Write|Apple|Mac)' | head -20
bash "$NF/tools/sweep.sh"
