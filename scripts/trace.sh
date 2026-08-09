#!/usr/bin/env bash
#
# Show the abstract state before and after every instruction — the tool for
# "why did it conclude *that*".
#
#   ./scripts/trace.sh aliasing read_through_alias
#   ./scripts/trace.sh aliasing read_through_alias --checkers null-deref
#   ./scripts/trace.sh out.qed some_proc            # already-lowered IR works too
#
# Output is one line per step, in the order the analysis visits them. For a
# backward analysis such as liveness that is bottom-to-top, so read upward from
# the procedure's exit.
#
# The run is forced sequential: with several procedures in flight the trace
# interleaves and is unreadable.

. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

raw=0
source_arg=""
procedure=""
extra=()

while [ $# -gt 0 ]; do
  case "$1" in
    -h | --help)
      sed -n '2,16p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --raw)
      raw=1
      shift
      ;;
    -*)
      extra+=("$1")
      shift
      ;;
    *)
      if [ -z "$source_arg" ]; then
        source_arg="$1"
      elif [ -z "$procedure" ]; then
        procedure="$1"
      else
        extra+=("$1")
      fi
      shift
      ;;
  esac
done

[ -n "$source_arg" ] || die "usage: ./scripts/trace.sh <source-or-ir> <procedure> [qed flags]"
[ -n "$procedure" ] || die "name the procedure to trace, e.g. read_through_alias"

case "$source_arg" in
  *.qed)
    ir="$source_arg"
    [ -f "$ir" ] || die "no such IR file: $ir"
    ;;
  *)
    src="$(qed_resolve_source "$source_arg")"
    ir="$(mktemp -t qed-ir).qed"
    trap 'rm -f "$ir"' EXIT
    "$ROOT/scripts/lower.sh" "$src" -o "$ir"
    ;;
esac

qed="$(qed_bin)"

# `--trace` scopes the engine's per-instruction dump to one procedure — via a
# span-field filter, so nothing has to be grepped out afterwards — and implies
# --sequential. All this script adds on top is trimming the span fields that
# repeat identically on every line.
set +e
"$qed" --log-format=compact --no-color --trace "$procedure" analyze \
  ${extra[@]+"${extra[@]}"} "$ir" >/dev/null 2>"$ir.trace"
set -e

if ! grep -q "procedure=$procedure" "$ir.trace"; then
  echo "no trace for \`$procedure\`. Procedures in this IR:" >&2
  "$qed" check --print "$ir" 2>/dev/null \
    | grep -oE '^define [A-Za-z0-9_:<>]+' | sed 's/define /  /' | sort -u >&2
  rm -f "$ir.trace"
  exit 1
fi

if [ "$raw" -eq 1 ]; then
  cat "$ir.trace"
else
  sed 's/^[0-9TZ:.-]* *//' "$ir.trace" \
    | sed 's/ *procedure=.*$//' \
    | sed 's/fixpoint:node: //' \
    | sed 's/fixpoint:component: //' \
    | sed 's/fixpoint: //'
fi

rm -f "$ir.trace"
