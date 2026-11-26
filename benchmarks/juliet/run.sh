#!/usr/bin/env bash
#
# Score QED against the Juliet C test suite.
#
#   ./benchmarks/juliet/run.sh              # all classes, diff against the baseline
#   ./benchmarks/juliet/run.sh CWE416       # one class
#   ./benchmarks/juliet/run.sh --bless      # rewrite the baseline, then read the diff
#
# Juliet plants a bug in a function called `*_bad` and offers fixed variants
# called `*good*`, one test case per control-flow pattern. So two numbers can be
# read off, which the real-code corpora in ../run.sh cannot give:
#
#   recall      cases whose bad function drew a finding of the right kind
#   false pos.  cases whose good function drew one
#
# A finding counts only if its issue type is the one that class is about
# (cwes.tsv). Juliet's good functions often leak on purpose ("POTENTIAL
# INCIDENTAL"), and a leak in a use-after-free test is not a use-after-free.
#
# The baseline is a ratchet, as for the other corpora. It is a measuring stick
# for recall; precision on real code is still read off ../run.sh, because
# Juliet's patterns are formulaic and a tool can be tuned to them.
#
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suite="$here/../vendor/juliet/C"
baseline="$here/baselines/juliet.txt"
# Set WORK to keep the lowered IR, findings and per-class miss lists for reading.
work="${WORK:-${TMPDIR:-/tmp}/qed-juliet.$$}"
jobs="${JOBS:-8}"

bless=0
want=()
for arg in "$@"; do
  case "$arg" in
    -h | --help) sed -n '2,22p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    --bless) bless=1 ;;
    -*) echo "unknown flag: $arg" >&2; exit 2 ;;
    *) want+=("$arg") ;;
  esac
done

[ -d "$suite/testcases" ] || { echo "no Juliet yet — run ./benchmarks/juliet/fetch.sh" >&2; exit 1; }
command -v jq >/dev/null || { echo "jq is required" >&2; exit 1; }

mkdir -p "$work" "$here/baselines"
[ -n "${WORK:-}" ] || trap 'rm -rf "$work"' EXIT
( cd "$root" && cargo build -q --release --bin qed )
qed="$root/target/release/qed"

# Lowering one file. Failure is expected and counted, not fatal: a case that
# cannot be lowered is a miss, and the count of them is part of the result.
export root suite
lower_one() {
  local src="$1" out="$2"
  if ! "$root/scripts/lower.sh" "$src" -- -I"$suite/testcasesupport" >"$out" 2>/dev/null; then
    rm -f "$out"
  fi
}
export -f lower_one

# `file -> case id`: strip the extension and a trailing part letter, so the
# files of one multi-file test case (…_54a.c … …_54e.c) are one case.
case_of() { sed -E 's/\.c$//; s/([0-9]{2})[a-z]?$/\1/'; }

report="$work/report.txt"
{
  echo "suite:  NIST Juliet C/C++ 1.3, C files only"
  echo "checks: heap, uninitialized"
  echo
  printf '%-8s %6s %8s %8s %8s %8s\n' class cases lowered detected missed false-pos
} >"$report"

tot_cases=0; tot_hit=0; tot_fp=0

while IFS=$'\t' read -r cwe dir types; do
  case "$cwe" in '' | \#*) continue ;; esac
  if [ ${#want[@]} -gt 0 ]; then
    m=0; for w in "${want[@]}"; do [ "$w" = "$cwe" ] && m=1; done
    [ $m -eq 1 ] || continue
  fi

  src="$suite/testcases/$dir"
  out="$work/$cwe"
  mkdir -p "$out"
  find "$src" -name '*.c' | LC_ALL=C sort >"$out/files"
  cases=$(sed 's|.*/||' "$out/files" | case_of | sort -u | wc -l | tr -d ' ')

  # Lowered in parallel. Names are flattened; the case id is recovered from them.
  while IFS= read -r f; do printf '%s\0%s\0' "$f" "$out/$(basename "$f" .c).qed"; done <"$out/files" |
    xargs -0 -n 2 -P "$jobs" bash -c 'lower_one "$0" "$1"'

  lowered=$(grep -l -E '^define [A-Za-z0-9_]*_bad\(' "$out"/*.qed 2>/dev/null |
    sed 's|.*/||' | case_of | sort -u | wc -l | tr -d ' ')

  json="$out/findings.json"
  "$qed" analyze --format json --checkers heap,uninitialized \
    --whole-program --models "$here/models" "$out"/*.qed >"$json" 2>"$out/err" || true
  if [ ! -s "$json" ]; then
    echo "  $cwe: ANALYSIS FAILED"; tail -3 "$out/err" | sed 's/^/    /'
    exit 1
  fi

  # case <TAB> bad|good|other, for findings of the types this class is about.
  jq -r --arg types "$types" '
    ($types | split(",")) as $want
    | .results[]
    | select(.issue_type.id as $t | $want | index($t))
    | [ ((.loc.file // "?") | sub(".*/"; "") | sub("\\.c$"; "")),
        ((.procedure | sub("@.*"; "")) as $p
          | if ($p | test("bad"; "i")) then "bad"
            elif ($p | test("good"; "i")) then "good" else "other" end) ]
    | @tsv' "$json" |
    awk -F'\t' '{ c=$1; sub(/([0-9][0-9])[a-z]$/, substr(c, length(c)-2, 2), c); print c "\t" $2 }' >"$out/hits"

  hit=$(awk -F'\t' '$2 == "bad" { print $1 }' "$out/hits" | sort -u | wc -l | tr -d ' ')
  fp=$(awk -F'\t' '$2 == "good" { print $1 }' "$out/hits" | sort -u | wc -l | tr -d ' ')
  printf '%-8s %6d %8d %8d %8d %8d\n' "$cwe" "$cases" "$lowered" "$hit" $((cases - hit)) "$fp" >>"$report"
  # What was missed, for the worklist: the case ids, one per line.
  sed 's|.*/||' "$out/files" | case_of | sort -u >"$out/all"
  awk -F'\t' '$2 == "bad" { print $1 }' "$out/hits" | sort -u >"$out/found"
  comm -23 "$out/all" "$out/found" >"$out/missed"
  cp "$out/missed" "$work/$cwe.missed"
  cp "$out/hits" "$work/$cwe.hits"

  tot_cases=$((tot_cases + cases)); tot_hit=$((tot_hit + hit)); tot_fp=$((tot_fp + fp))
done <"$here/cwes.tsv"

{
  echo
  awk -v c="$tot_cases" -v h="$tot_hit" -v f="$tot_fp" \
    'BEGIN { printf "overall: %d of %d cases detected (%.1f%%), %d with a finding in a good function\n", h, c, (c ? 100*h/c : 0), f }'
} >>"$report"

cat "$report"

if [ "$bless" -eq 1 ]; then
  cp "$report" "$baseline"
  echo "baseline rewritten"
elif [ -f "$baseline" ]; then
  if ! diff -u "$baseline" "$report" >"$work/diff"; then
    echo; echo "CHANGED against baseline:"; sed 's/^/  /' "$work/diff"; exit 1
  fi
else
  echo "(no baseline yet — run with --bless)"
fi
