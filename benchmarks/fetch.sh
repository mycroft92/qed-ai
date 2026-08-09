#!/usr/bin/env bash
#
# Fetch the benchmark corpora into `benchmarks/vendor/`, which is gitignored.
#
# Nothing here is vendored into the repository: the corpora are other people's
# code under their own licences, and a pinned commit plus a fetch script says
# exactly as much as a copy would. Run this once; `run.sh` needs no network.
#
#   ./benchmarks/fetch.sh            # everything
#   ./benchmarks/fetch.sh cjson sds  # just these
#
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
vendor="$here/vendor"
manifest="$here/corpora.tsv"

want=("$@")
mkdir -p "$vendor"

fetched=0
while IFS=$'\t' read -r name repo commit files flags; do
  case "$name" in ''|\#*) continue ;; esac
  if [ ${#want[@]} -gt 0 ]; then
    match=0
    for w in "${want[@]}"; do [ "$w" = "$name" ] && match=1; done
    [ $match -eq 1 ] || continue
  fi

  dest="$vendor/$name"
  if [ -f "$dest/.fetched" ] && [ "$(cat "$dest/.fetched")" = "$commit" ]; then
    echo "  $name: already at ${commit:0:12}"
    fetched=$((fetched + 1))
    continue
  fi

  # A corpus that ships with the repository is copied, not downloaded.
  if [ "$repo" = "-" ]; then
    echo "  $name: local"
    rm -rf "$dest"
    mkdir -p "$dest"
    cp -R "$here/local/$name/." "$dest/"
    echo "$commit" >"$dest/.fetched"
    fetched=$((fetched + 1))
    continue
  fi

  echo "  $name: fetching $repo at ${commit:0:12}"
  rm -rf "$dest"
  mkdir -p "$dest"
  ok=1
  IFS=',' read -ra paths <<<"$files"
  for path in "${paths[@]}"; do
    url="https://raw.githubusercontent.com/$repo/$commit/$path"
    mkdir -p "$dest/$(dirname "$path")"
    if ! curl -sfL --max-time 60 -o "$dest/$path" "$url"; then
      echo "    failed: $url" >&2
      ok=0
      break
    fi
  done

  if [ $ok -eq 0 ]; then
    rm -rf "$dest"
    continue
  fi

  # A header-only library needs a translation unit that asks for the
  # implementation; `drivers/` holds those.
  if [ -f "$here/drivers/$name.c" ]; then
    cp "$here/drivers/$name.c" "$dest/"
  fi

  echo "$commit" >"$dest/.fetched"
  fetched=$((fetched + 1))
done <"$manifest"

echo
echo "$fetched corpora in $vendor"
