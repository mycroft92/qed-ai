#!/usr/bin/env bash
#
# Lower C or C++ to QED's textual IR.
#
#   ./scripts/lower.sh aliasing               # a name from tests/, IR to stdout
#   ./scripts/lower.sh path/to/file.c
#   ./scripts/lower.sh aliasing -o out.qed    # write to a file instead
#   ./scripts/lower.sh --list                 # what is in tests/
#
# Extra Clang flags after `--` are passed through:
#
#   ./scripts/lower.sh foo.c -- -I include -DNDEBUG
#
# This is step one of two. `analyze.sh` is step two; `run.sh` does both.

. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

out="-"
source_arg=""
passthrough=0
extra=()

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
    -o | --out)
      [ $# -ge 2 ] || die "\`$1\` needs a path"
      out="$2"
      shift 2
      ;;
    --)
      passthrough=1
      shift
      ;;
    *)
      if [ "$passthrough" -eq 1 ]; then
        extra+=("$1")
      elif [ -z "$source_arg" ]; then
        source_arg="$1"
      else
        die "unexpected argument \`$1\` (Clang flags go after \`--\`)"
      fi
      shift
      ;;
  esac
done

[ -n "$source_arg" ] || die "nothing to lower. Try: ./scripts/lower.sh --list"

src="$(qed_resolve_source "$source_arg")"
clang="$(qed_clang)"
plugin="$(qed_plugin)"

lang=()
while IFS= read -r flag; do
  [ -n "$flag" ] && lang+=("$flag")
done <<EOF
$(qed_lang_flags "$src")
EOF

# `-w`: several fixtures are deliberately wrong, and Clang's own warnings are
# not what we are here to read.
# `-fsyntax-only`: the plugin runs off the AST; no code generation is wanted.
"$clang" \
  ${lang[@]+"${lang[@]}"} \
  -w \
  "-fplugin=$plugin" \
  -Xclang -plugin-arg-qed-emit-ir -Xclang "out=$out" \
  ${extra[@]+"${extra[@]}"} \
  -fsyntax-only \
  "$src"

if [ "$out" != "-" ]; then
  note "wrote $out"
fi
