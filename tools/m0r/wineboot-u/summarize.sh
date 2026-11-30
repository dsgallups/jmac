#!/bin/bash
# summarize.sh RUN_DIR : per-case summary and verdict lines from RUN_DIR/results.tsv (written by run.sh).
#   verdict: <outcome>          the native-ro case: unmarked DLL in a read-only store, the PrefixLink shape
#   verdict_builtin: <outcome>  the builtin-ro case: the same with Wine's builtin stamp
#   result: PASS|FAIL           PASS when native-ro is "kept" in both slots, wineboot -u exited 0, its DLL
#                               pass demonstrably ran (Wine put ddrawex.dll back in both slots) and the
#                               32-bit probe still loads cnc-ddraw afterwards (or the probe was skipped)
# An outcome is kept | restored | replaced | removed | other:<why> (classify_slot in lib.sh), or
# mixed(system32=…,syswow64=…) when the two slots disagree, or n/a when the case did not run.
set -u
run="${1:?usage: summarize.sh RUN_DIR}"
tsv="$run/results.tsv"
[ -f "$tsv" ] || { echo "summarize: $tsv missing" >&2; exit 2; }
awk -F'\t' '
NR == 1 { for (i = 1; i <= NF; i++) col[$i] = i; next }
{
  cs = $col["case"]; sl = $col["slot"]
  if (!(cs in seen)) { seen[cs] = 1; order[++n] = cs }
  out[cs, sl] = $col["outcome"]; ctl[cs, sl] = $col["control_ddrawex"]
  rea[cs, sl] = $col["reapply"]; rev[cs, sl] = $col["revert"]; sa[cs, sl] = $col["setupapi"]
  rw[cs] = $col["files_rewritten"]; wbs[cs] = $col["wineboot_s"]; wbrc[cs] = $col["wineboot_rc"]
  pb[cs] = $col["probe_before"]; pa[cs] = $col["probe_after"]; pr[cs] = $col["probe_reapplied"]
  ts0[cs] = $col["ts_before"]; ts1[cs] = $col["ts_after"]; runid = $col["run"]
}
function outcome(cs) {
  if (out[cs, "system32"] == out[cs, "syswow64"]) return out[cs, "system32"]
  return "mixed(system32=" out[cs, "system32"] ",syswow64=" out[cs, "syswow64"] ")"
}
END {
  print "run: " runid
  for (i = 1; i <= n; i++) {
    cs = order[i]
    printf "case %s: outcome=%s system32=%s syswow64=%s control_ddrawex=%s/%s files_rewritten=%s", \
      cs, outcome(cs), out[cs, "system32"], out[cs, "syswow64"], ctl[cs, "system32"], ctl[cs, "syswow64"], rw[cs]
    printf " wineboot_s=%s wineboot_rc=%s probe_before=%s probe_after=%s reapply=%s/%s probe_reapplied=%s", \
      wbs[cs], wbrc[cs], pb[cs], pa[cs], rea[cs, "system32"], rea[cs, "syswow64"], pr[cs]
    printf " revert=%s/%s setupapi=%s/%s update_timestamp=%s->%s\n", \
      rev[cs, "system32"], rev[cs, "syswow64"], sa[cs, "system32"], sa[cs, "syswow64"], ts0[cs], ts1[cs]
  }
  v  = ("native-ro" in seen)  ? outcome("native-ro")  : "n/a"
  vb = ("builtin-ro" in seen) ? outcome("builtin-ro") : "n/a"
  print "verdict: " v
  print "verdict_builtin: " vb
  pass = ("native-ro" in seen) && v == "kept" && wbrc["native-ro"] == 0 && \
         ctl["native-ro", "system32"] == "restored" && ctl["native-ro", "syswow64"] == "restored" && \
         (pa["native-ro"] == "cnc-ddraw" || pa["native-ro"] == "skipped")
  print "result: " (pass ? "PASS" : "FAIL")
}' "$tsv"
if [ -f "$run/runtime-integrity.txt" ]; then cat "$run/runtime-integrity.txt"; fi
