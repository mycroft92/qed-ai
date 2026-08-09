#!/usr/bin/env bash
#
# Demonstrate incremental analysis over three files, one of which changes.
#
#   ./scripts/incremental.sh
#
#   tests/incremental/config_v1.c   get_config() returns null       <- the bug
#   tests/incremental/config_v2.c   ...and the fixed version
#   tests/incremental/reader.c      dereferences what it returns    <- the finding
#   tests/incremental/util.c        unrelated                       <- must not be redone
#
# Run 1 is a full analysis with a cold cache: the null dereference is reported
# in reader.c. Run 2 swaps in the fixed config.c and nothing else. The finding
# disappears even though reader.c did not change a character — because the
# callee's summary changed and propagated to its caller — and util.c is reused
# from the cache rather than analyzed again.

. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

case "${1:-}" in
  -h | --help)
    sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
esac

fixtures="$ROOT/tests/incremental"
[ -d "$fixtures" ] || die "missing $fixtures"

work="$(mktemp -d -t qed-incremental)"
trap 'rm -rf "$work"' EXIT
cache="$work/qed.cache"

lower_all() {
  local config="$1"
  "$ROOT/scripts/lower.sh" "$fixtures/$config" -o "$work/config.qed" 2>/dev/null
  "$ROOT/scripts/lower.sh" "$fixtures/reader.c" -o "$work/reader.qed" 2>/dev/null
  "$ROOT/scripts/lower.sh" "$fixtures/util.c" -o "$work/util.qed" 2>/dev/null
}

qed="$(qed_bin)"
run() {
  # No `set +e` in here: `set` is not function-scoped in bash, so toggling
  # errexit inside a function silently changes it for the caller too — which
  # ended this script after the first run, since a finding exits 1. The call
  # sites use `|| status=$?`, which errexit leaves alone.
  "$qed" analyze --cache "$cache" "$work/config.qed" "$work/reader.qed" "$work/util.qed"
}

echo "===== run 1: full analysis, cold cache, config_v1.c (buggy) ====="
lower_all config_v1.c
first=0
run || first=$?
echo
echo "  exit=$first  (1 means findings, which is what we expect here)"

echo
echo "===== run 2: config.c fixed; reader.c and util.c untouched ====="
lower_all config_v2.c
second=0
run || second=$?
echo
echo "  exit=$second  (0 means the finding is gone)"

echo
if [ "$first" -eq 1 ] && [ "$second" -eq 0 ]; then
  echo "As expected: the finding in reader.c cleared because get_config()'s"
  echo "summary changed, and util.c was reused rather than re-analyzed."
else
  echo "Unexpected: run 1 exited $first (wanted 1), run 2 exited $second (wanted 0)."
  exit 1
fi
