#!/usr/bin/env bash
# Tests only the crates changed since a base branch, plus the crates that depend on them.
# Usage: scripts/test-changed.sh [base] [extra cargo test args]
set -euo pipefail
base=${1:-origin/main}
shift || true

changed=$(git diff --name-only --merge-base "$base"; git ls-files --others --exclude-standard)

# These can affect every crate.
if grep -qE '^(Cargo\.(toml|lock)$|\.cargo/|rust-toolchain)' <<<"$changed"; then
  exec cargo test --workspace --locked "$@"
fi

crates=$(sed -nE 's#^crates/([^/]+)/.*#\1#p' <<<"$changed" | sort -u)
if [[ -z $crates ]]; then
  echo "No crate changed since $base."
  exit 0
fi

affected=$(for crate in $crates; do
  cargo tree --locked --workspace -i "$crate" -e normal,build,dev --target all --prefix none
done | grep -oE '^daw-[a-z0-9-]+' | sort -u)

echo "Testing:" $affected
exec cargo test --locked $(printf -- '-p %s ' $affected) "$@"
