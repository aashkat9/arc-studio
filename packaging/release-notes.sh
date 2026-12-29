# Prints the changelog section for a release tag such as v0.2.0. Fails when the tag does not
# match the version in Cargo.toml or the changelog has nothing under that version.
# Usage: bash packaging/release-notes.sh <tag>
set -euo pipefail
cd "$(dirname "$0")/.."

tag="${1:?usage: release-notes.sh <tag>}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
if [[ "$tag" != "v$version" ]]; then
  echo "tag $tag does not match version $version in Cargo.toml" >&2
  exit 1
fi

notes="$(awk -v heading="## $version" '/^## / { found = ($0 == heading); next } found' CHANGELOG.md)"
if [[ -z "${notes//[[:space:]]/}" ]]; then
  echo "CHANGELOG.md has nothing under \"## $version\"" >&2
  exit 1
fi
printf '%s\n' "$notes"
