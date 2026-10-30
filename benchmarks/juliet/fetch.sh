#!/usr/bin/env bash
#
# Fetch the NIST Juliet C/C++ test suite into `benchmarks/vendor/juliet/`, which
# is gitignored.
#
# Juliet is public domain (NIST SARD), about 150 MB, and not vendored: a pinned
# URL plus a checksum says as much as a copy would. The checksum is the pin. If
# NIST ever replaces the file, this fails rather than quietly moving the
# baseline.
#
#   ./benchmarks/juliet/fetch.sh
#
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dest="$here/../vendor/juliet"
url="https://samate.nist.gov/SARD/downloads/test-suites/2017-10-01-juliet-test-suite-for-c-cplusplus-v1-3.zip"
sha256="ada9d7e1c323d283446df3f55bdee0d00bda1fed786785fe98764d58688f38eb"

if [ -f "$dest/.fetched" ] && [ "$(cat "$dest/.fetched")" = "$sha256" ] && [ -d "$dest/C/testcases" ]; then
  echo "juliet: already at ${sha256:0:12}"
  exit 0
fi

mkdir -p "$dest"
zip="$dest/juliet.zip"
if [ ! -f "$zip" ]; then
  echo "juliet: downloading (about 150 MB)"
  curl -fL --max-time 900 -o "$zip" "$url"
fi

got="$(shasum -a 256 "$zip" | awk '{ print $1 }')"
if [ "$got" != "$sha256" ]; then
  echo "juliet: checksum mismatch" >&2
  echo "  expected $sha256" >&2
  echo "  got      $got" >&2
  rm -f "$zip"
  exit 1
fi

rm -rf "$dest/C"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
unzip -q "$zip" -d "$tmp"
mv "$tmp/C" "$dest/C"
echo "$sha256" >"$dest/.fetched"
echo "juliet: $(find "$dest/C/testcases" -name '*.c' | wc -l | tr -d ' ') C files in $dest/C"
