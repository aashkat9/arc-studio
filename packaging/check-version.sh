# Fails unless a version is higher than the one it replaces.
# Usage: bash packaging/check-version.sh <version on main> <new version>
set -euo pipefail
old="${1:?usage: check-version.sh <old> <new>}"
new="${2:?usage: check-version.sh <old> <new>}"

if [[ ! "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "::error::version $new in Cargo.toml is not in the form 1.2.3" >&2
  exit 1
fi
highest="$(printf '%s\n' "$old" "$new" | sort -V | tail -1)"
if [[ "$new" == "$old" || "$highest" != "$new" ]]; then
  IFS=. read -r major minor patch <<< "$old"
  echo "::error::this changes the app, so it needs a version above $old in Cargo.toml:" \
    "$major.$minor.$((patch + 1)) (minor), $major.$((minor + 1)).0 (feature) or $((major + 1)).0.0 (major)" >&2
  exit 1
fi
