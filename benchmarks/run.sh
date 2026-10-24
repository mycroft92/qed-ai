#!/usr/bin/env bash
#
# Lower every benchmark corpus and report how much of it the frontend can see.
#
#   ./benchmarks/run.sh              # report to stdout, diff against baselines
#   ./benchmarks/run.sh cjson        # one corpus
#   ./benchmarks/run.sh --bless      # rewrite the baselines, then read the diff
#   ./benchmarks/run.sh --analyze    # also run the checkers over what lowered
#
# Two numbers are baselined, and they answer different questions.
#
# **Coverage** — procedures with a body, over procedures the frontend was asked
# to lower. Lowering is all-or-nothing per procedure, so a construct it cannot
# model does not degrade a body, it removes the function from every analysis,
# quietly. Coverage is the only measurement that makes that visible.
#
# **Findings** (`--analyze`) — what the checkers report over what lowered. A
# precision change that nobody measured is an argument, not a result: the
# interval-set work changed no finding on any corpus here, and that was only
# knowable because this existed. It is also how a checker earns `default_on`.
#
# Baselines are checked in so a change shows up as a diff rather than as a
# number nobody was watching. They are a ratchet, not a target.
#
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
vendor="$here/vendor"
baselines="$here/baselines"
work="${TMPDIR:-/tmp}/qed-bench.$$"

bless=0
analyze=0
want=()
for arg in "$@"; do
  case "$arg" in
    -h | --help)
      sed -n '2,18p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --bless) bless=1 ;;
    --analyze) analyze=1 ;;
    -*) echo "unknown flag: $arg" >&2; exit 2 ;;
    *) want+=("$arg") ;;
  esac
done

mkdir -p "$work" "$baselines"
trap 'rm -rf "$work"' EXIT

# Every checker, named explicitly rather than taking the defaults.
#
# A baseline is an instrument, not a report: an issue type that is off by
# default is exactly the one worth watching, because the evidence for turning
# it on is how it behaves on real code. Reading the list from the binary rather
# than hardcoding it means a new checker joins the baselines the day it is
# registered, which is the only way the ratchet notices one.
all_checkers=""
findings=0
if [ "$analyze" -eq 1 ]; then
  if command -v jq >/dev/null 2>&1; then
    findings=1
    all_checkers=$(
      cd "$root" && cargo run -q --bin qed -- checkers list |
        awk 'NF { printf "%s%s", sep, $1; sep="," }'
    )
  else
    echo "note: jq not found, so findings baselines are skipped" >&2
  fi
fi

# The findings baseline for one corpus.
#
# Two things in the JSON are machine-specific and must not reach a checked-in
# file. Locations are absolute paths, and an internal-linkage procedure carries
# a translation-unit tag hashed from its absolute path — so `fac@tinyexpr_c_...`
# names a different-looking procedure in every checkout. Both are normalized
# away here rather than in the tool: absolute paths are right for a report a
# person reads on the machine that produced it.
findings_report() {
  local name="$1" units="$2" out="$3"
  local json="$work/$name.json"

  # The units are passed *separately*, not as the concatenated file coverage
  # counts from. Loose files synthesize one artifact with one unit each, which
  # is what a real build looks like — and concatenating them does not: two
  # translation units that both declare `SDS_NOINIT` become one module
  # declaring it twice, which is ill-formed IR. That is how the `sds` corpus
  # went unanalyzed without anyone noticing.
  # `--release`, because the heap checker explores paths and a debug build is
  # an order of magnitude slower — cJSON alone takes minutes. Findings do not
  # depend on the profile (rule 4: every budget counts steps, never time).
  ( cd "$root" && cargo run -q --release --bin qed -- analyze --format json \
      --checkers "$all_checkers" "$units"/*.qed ) >"$json" 2>"$work/$name.err" || true
  if [ ! -s "$json" ]; then
    # A corpus that could not be analyzed is not a corpus with no findings. Say
    # so, fail, and write no baseline — a file recording the failure would make
    # the next run "match" it.
    echo
    echo "  ANALYSIS FAILED — no findings baseline written:"
    sed 's/^/    /' "$work/$name.err" | tail -5
    status=1
    return 1
  fi

  local rows="$work/$name.rows"
  jq -r --arg corpus "$name" '
    .results[]
    | [ ((.loc.file // "?") | sub(".*/" + $corpus + "/"; ""))
      , (.loc.line | tostring)
      , (.loc.column | tostring)
      , .issue_type.id
      , (.procedure | sub("@.*"; ""))
      , (if .issue_type.default_on then "" else " (off by default)" end)
      ] | @tsv
  ' "$json" | LC_ALL=C sort -t"$(printf '\t')" -k1,1 -k2,2n -k3,3n -k4,4 >"$rows"

  local total by_default
  total=$(wc -l <"$rows" | tr -d ' ')
  by_default=$(awk -F'\t' '$6 == ""' "$rows" | wc -l | tr -d ' ')

  {
    echo "corpus:      $name"
    echo "findings:    $total"
    echo "by default:  $by_default"
    if [ "$total" -gt 0 ]; then
      echo
      echo "by issue type:"
      awk -F'\t' '{ print $4 $6 }' "$rows" | LC_ALL=C sort | uniq -c |
        LC_ALL=C sort -rn |
        awk '{ n=$1; $1=""; sub(/^ /,""); printf "  %4d  %s\n", n, $0 }'
      echo
      awk -F'\t' '{ printf "  %-28s %-24s %s\n", $1 ":" $2 ":" $3, $4, $5 }' "$rows"
    fi
  } >"$out"
}

if [ ! -d "$vendor" ]; then
  echo "no corpora yet — run ./benchmarks/fetch.sh first" >&2
  exit 1
fi

total_defined=0
total_refused=0
status=0

while IFS=$'\t' read -r name repo commit files flags; do
  case "$name" in ''|\#*) continue ;; esac
  if [ ${#want[@]} -gt 0 ]; then
    match=0
    for w in "${want[@]}"; do [ "$w" = "$name" ] && match=1; done
    [ $match -eq 1 ] || continue
  fi

  dir="$vendor/$name"
  if [ ! -d "$dir" ]; then
    echo "$name: not fetched, skipping" >&2
    continue
  fi

  merged="$work/$name.qed"
  units="$work/$name.units"
  : >"$merged"
  mkdir -p "$units"
  # Every `.c` in the corpus is its own translation unit, lowered separately.
  # Kept both ways on purpose: the concatenation is what the coverage counts
  # below grep, and the per-unit files are what the analysis is given, because
  # a unit is the thing the driver schedules and two of them may legitimately
  # declare the same global.
  unit_index=0
  while IFS= read -r src; do
    unit_index=$((unit_index + 1))
    unit=$(printf '%s/%03d.qed' "$units" "$unit_index")
    ( cd "$dir" && "$root/scripts/lower.sh" "$src" -- $flags 2>/dev/null ) >"$unit" || true
    cat "$unit" >>"$merged"
  done < <(cd "$dir" && find . \( -name '*.c' -o -name '*.cpp' \) | sort)

  defined=$(grep -c '^define ' "$merged" || true)
  refused=$(grep -c '^// ' "$merged" || true)
  attempted=$((defined + refused))
  total_defined=$((total_defined + defined))
  total_refused=$((total_refused + refused))

  pct="n/a"
  [ "$attempted" -gt 0 ] && pct=$(awk "BEGIN{printf \"%.1f\", 100*$defined/$attempted}")

  report="$work/$name.txt"
  {
    echo "corpus:    $name"
    if [ "$repo" = "-" ]; then
      echo "source:    benchmarks/local/$name"
    else
      echo "source:    $repo @ ${commit:0:12}"
    fi
    echo "lowered:   $defined / $attempted procedures (${pct}%)"
    echo "types:     $(grep -c '^type ' "$merged" || true)"
    echo "globals:   $(grep -c '^global ' "$merged" || true)"
    if [ "$refused" -gt 0 ]; then
      echo
      echo "refused, by reason:"
      # The reason, not the function name: which *construct* is missing is the
      # actionable half, and it is stable across upstream renames.
      grep '^// ' "$merged" \
        | sed 's|^// [^:]*: ||' \
        | sort | uniq -c | sort -rn \
        | awk '{ n=$1; $1=""; sub(/^ /,""); printf "  %4d  %s\n", n, $0 }'
    fi
  } >"$report"

  cat "$report"

  base="$baselines/$name.txt"
  if [ "$bless" -eq 1 ]; then
    cp "$report" "$base"
  elif [ -f "$base" ]; then
    if ! diff -u "$base" "$report" >"$work/$name.diff"; then
      echo
      echo "  CHANGED against baseline:"
      sed 's/^/  /' "$work/$name.diff"
      status=1
    fi
  else
    echo "  (no baseline yet — run with --bless)"
  fi

  if [ "$findings" -eq 1 ]; then
    report="$work/$name.findings.txt"
    if findings_report "$name" "$units" "$report"; then
      echo
      # The counts, not the findings. With a baseline the list itself is only
      # worth reading when it changes, and then the diff says it better.
      sed -n '2,3p;/^by issue type:/,/^$/p' "$report" | sed 's/^/  /'

      base="$baselines/$name.findings.txt"
      if [ "$bless" -eq 1 ]; then
        cp "$report" "$base"
      elif [ -f "$base" ]; then
        if ! diff -u "$base" "$report" >"$work/$name.findings.diff"; then
          echo
          echo "  FINDINGS CHANGED against baseline:"
          sed 's/^/  /' "$work/$name.findings.diff"
          status=1
        fi
      else
        echo "  (no findings baseline yet — run with --bless)"
      fi
    fi
  fi
  echo
done <"$here/corpora.tsv"

attempted=$((total_defined + total_refused))
if [ "$attempted" -gt 0 ]; then
  pct=$(awk "BEGIN{printf \"%.1f\", 100*$total_defined/$attempted}")
  echo "overall: $total_defined / $attempted procedures lowered (${pct}%)"
fi

[ "$bless" -eq 1 ] && echo "baselines rewritten"
exit $status
