#!/usr/bin/env bash
#
# Lower C or C++ and analyze it, in one step. The common case.
#
#   ./scripts/run.sh path/to/file.c           # any file, anywhere
#   ./scripts/run.sh aliasing                 # or a name from tests/
#   ./scripts/run.sh file.c --show-ir         # print the IR first
#   ./scripts/run.sh file.c --keep-ir         # leave file.qed beside the source
#   ./scripts/run.sh file.c --keep /tmp/x.qed # ...or somewhere specific
#   ./scripts/run.sh aliasing --checkers liveness
#   ./scripts/run.sh --list
#
# Flags other than --show-ir, --keep-ir and --keep go to `qed analyze`.
#
# Exit codes: 0 clean, 1 findings, 2 the tool could not finish.

. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

show_ir=0
keep=""
keep_beside=0
source_arg=""
analyze_args=()

while [ $# -gt 0 ]; do
  case "$1" in
    -h | --help)
      sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --list)
      qed_list_sources
      exit 0
      ;;
    --show-ir)
      show_ir=1
      shift
      ;;
    --keep-ir)
      keep_beside=1
      shift
      ;;
    --keep)
      [ $# -ge 2 ] || die "\`--keep\` needs a path for the IR"
      keep="$2"
      shift 2
      ;;
    -*)
      analyze_args+=("$1")
      shift
      ;;
    *)
      if [ -z "$source_arg" ]; then
        source_arg="$1"
      else
        # A second bare word is a value for the preceding flag, e.g.
        # `--checkers liveness`.
        analyze_args+=("$1")
      fi
      shift
      ;;
  esac
done

[ -n "$source_arg" ] || die "nothing to run. Try: ./scripts/run.sh --list"

src="$(qed_resolve_source "$source_arg")"

if [ "$keep_beside" -eq 1 ] && [ -n "$keep" ]; then
  die "pass either --keep-ir or --keep <path>, not both"
fi

if [ -n "$keep" ]; then
  ir="$keep"
elif [ "$keep_beside" -eq 1 ]; then
  # Next to the source, named after it: `src/foo.c` becomes `src/foo.qed`.
  ir="${src%.*}.qed"
else
  ir="$(mktemp -t qed-ir).qed"
  trap 'rm -f "$ir"' EXIT
fi

"$ROOT/scripts/lower.sh" "$src" -o "$ir"

if [ "$show_ir" -eq 1 ]; then
  echo "===== $(basename "$src") lowered ====="
  cat "$ir"
  echo "===== findings ====="
fi

"$ROOT/scripts/analyze.sh" "$ir" ${analyze_args[@]+"${analyze_args[@]}"}
