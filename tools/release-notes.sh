#!/usr/bin/env bash
# Builds the GitHub Release title and notes for a tag.
# Usage: bash tools/release-notes.sh <tag> <dist-dir> <notes-file> <title-file>
set -euo pipefail

tag="${1:?tag required}"
dist="${2:?dist dir required}"
notes_out="${3:?notes file required}"
title_out="${4:?title file required}"

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

title="Lately $tag"
whats_new=""

# Optional short notes file at the repo root. A leading "# Title" line sets
# the release title; the rest goes under "What's New".
if [ -f RELEASE_NOTES.md ]; then
  first=$(head -n 1 RELEASE_NOTES.md | tr -d '\r')
  case "$first" in
    "# "*)
      title="${first:2}"
      whats_new=$(tail -n +2 RELEASE_NOTES.md | tr -d '\r')
      ;;
    *)
      whats_new=$(tr -d '\r' < RELEASE_NOTES.md)
      ;;
  esac
fi

has_text() { [ -n "$(printf '%s' "$1" | tr -d '[:space:]')" ]; }

if ! has_text "$whats_new"; then
  prev=$(git describe --tags --abbrev=0 "${tag}^" 2>/dev/null || true)
  if [ -n "$prev" ]; then
    range="${prev}..${tag}"
  else
    range="${tag}"
  fi
  whats_new=$(git log --no-merges --pretty=format:'- %s' "$range" \
    | grep -v '^- Bump version' \
    | head -n 12 || true)
fi

apk="Lately-${tag}-android.apk"
zip="Lately-${tag}-windows.zip"

sha_of() {
  local f="$1"
  if [ -f "$dist/$f" ]; then
    sha256sum "$dist/$f" | awk '{print $1}'
  else
    echo "(not found)"
  fi
}

{
  echo "## Downloads"
  echo
  echo "| Platform | File | How to install |"
  echo "| --- | --- | --- |"
  echo "| Android | \`${apk}\` | Open the file on your phone. Allow installs from this source if Android asks. |"
  echo "| Windows | \`${zip}\` | Unzip the file and run \`lately.exe\`. Keep the \`assets\` folder next to it. |"
  echo
  echo "## What's New"
  echo
  if has_text "$whats_new"; then
    printf '%s\n' "$whats_new"
  else
    echo "- Small fixes and improvements."
  fi
  echo
  echo "## SHA-256"
  echo
  echo "| File | SHA-256 |"
  echo "| --- | --- |"
  echo "| \`${apk}\` | \`$(sha_of "$apk")\` |"
  echo "| \`${zip}\` | \`$(sha_of "$zip")\` |"
} > "$notes_out"

printf '%s\n' "$title" > "$title_out"
echo "Release title: $title"
