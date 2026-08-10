#!/usr/bin/env bash
#
# Lower every benchmark corpus and report how much of it the frontend can see.
#
#   ./benchmarks/run.sh              # report to stdout, diff against baselines
#   ./benchmarks/run.sh cjson        # one corpus
#   ./benchmarks/run.sh --bless      # rewrite the baselines, then read the diff
#   ./benchmarks/run.sh --analyze    # also run the checkers over what lowered
#
# The number that matters is **coverage**: procedures with a body, over
# procedures the frontend was asked to lower. Lowering is all-or-nothing per
# procedure, so a construct it cannot model does not degrade a body — it
# removes the function from every analysis, quietly. Coverage is the only
# measurement that makes that visible.
#
# Baselines are checked in so a regression shows up as a diff rather than as a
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
  : >"$merged"
  # Every `.c` in the corpus is its own translation unit, lowered separately
  # and concatenated. That is what the driver will do with a real spec file.
  while IFS= read -r src; do
    ( cd "$dir" && "$root/scripts/lower.sh" "$src" -- $flags 2>/dev/null ) >>"$merged" || true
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

  if [ "$analyze" -eq 1 ]; then
    echo
    echo "  checkers:"
    ( cd "$root" && cargo run -q --bin qed -- analyze "$merged" 2>/dev/null | sed 's/^/  /' ) || true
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
