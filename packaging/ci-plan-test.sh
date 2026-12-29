# Tests ci-plan.sh and check-version.sh in a throwaway repo, with a fake `gh`.
# Usage: bash packaging/ci-plan-test.sh
set -euo pipefail
scripts="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# The fake `gh` finds an artifact when $work/artifacts has a line "<name> <run id>".
mkdir "$work/bin" "$work/repo"
cat > "$work/bin/gh" <<'GH'
#!/usr/bin/env bash
if [[ -e "$ARTIFACTS.offline" ]]; then exit 1; fi
name="${2#*name=}"
awk -v name="${name%%&*}" '$1 == name { print $2 }' "$ARTIFACTS"
GH
chmod +x "$work/bin/gh"
export PATH="$work/bin:$PATH" ARTIFACTS="$work/artifacts" REPO=owner/repo GITHUB_OUTPUT=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com
touch "$ARTIFACTS"

cd "$work/repo"
git init -q -b main

commit() { git add -A && git commit -qm "$1"; }
set_version() {
  printf '[workspace.package]\nversion = "%s"\n' "$1" > Cargo.toml
  printf 'name = "daw-core"\nversion = "%s"\n\nname = "other"\nversion = "9.0.0"\n' "$1" > Cargo.lock
  printf 'pkgver=%s\npkgrel=1\n' "$1" > packaging/arch/PKGBUILD
}
# Checks out what GitHub would test for a pull request: a merge of <branch> into <base>.
test_merge() {
  git checkout -q --detach "$2"
  git merge -q --no-ff -m "test merge" "$1"
}
plan() { env "$@" bash "$scripts/ci-plan.sh" > "$work/plan"; }
value() { sed -n "s/^$1=//p" "$work/plan"; }
expect() {
  local label="$1" pair
  shift
  for pair in "$@"; do
    if ! grep -qxF "$pair" "$work/plan"; then
      echo "FAILED: $label: expected $pair, got:" >&2
      cat "$work/plan" >&2
      exit 1
    fi
  done
  echo "ok: $label"
}

mkdir -p crates docs packaging/arch
set_version 0.1.0
echo one > crates/a.rs
commit "start"

git checkout -q -b docs-only
mkdir -p .claude open_issues
for file in "docs/a.md" "docs/café.txt" ".claude/a" "open_issues/a" README.md .gitignore; do echo x > "$file"; done
commit "docs"
test_merge docs-only main
plan EVENT=pull_request BASE_BRANCH=main
expect "docs need nothing" needs_version=false run_checks=false build_packages=false release=false
git checkout -q main
git merge -q --no-ff -m "merge docs" docs-only
plan EVENT=push BEFORE="$(git rev-parse HEAD^1)"
expect "merged docs need nothing" needs_version=false run_checks=false build_packages=false release=false

git checkout -q -b readme-in-crates main
echo x > crates/notes.md
commit "a file inside a crate"
test_merge readme-in-crates main
plan EVENT=pull_request BASE_BRANCH=main
expect "any file inside a crate is code" needs_version=true run_checks=true

git checkout -q -b feature main
git checkout -q -b part feature
echo two > crates/a.rs
commit "code"
test_merge part feature
plan EVENT=pull_request BASE_BRANCH=feature
expect "a PR into another branch is checked only" needs_version=false run_checks=true build_packages=false release=false
echo "checks-$(value checks_fingerprint) 11" >> "$ARTIFACTS"

git checkout -q feature
git merge -q --no-ff -m "merge part" part
set_version 0.1.1
commit "choose a version"
test_merge feature main
plan EVENT=pull_request BASE_BRANCH=main DRAFT=true
expect "a draft carries the checks over" needs_version=true run_checks=false checks_run=11 build_packages=false
plan EVENT=pull_request BASE_BRANCH=main DRAFT=false
expect "a PR into main builds packages" run_checks=false build_packages=true release=false version=0.1.1 base_version=0.1.0
echo "packages-$(value packages_fingerprint) 12" >> "$ARTIFACTS"

git checkout -q main
git merge -q --squash feature
commit "squash feature"
plan EVENT=push BEFORE="$(git rev-parse HEAD^1)"
expect "the merge only releases" run_checks=false build_packages=false packages_run=12 release=true
plan EVENT=workflow_dispatch
expect "a run by hand repeats everything" run_checks=true build_packages=true release=false

touch "$ARTIFACTS.offline"
plan EVENT=push BEFORE="$(git rev-parse HEAD^1)" 2> /dev/null
expect "a failed lookup runs the jobs" run_checks=true build_packages=true release=true
rm "$ARTIFACTS.offline"

git checkout -q -b ci-only main
mkdir -p .github/workflows
echo x | tee .github/workflows/ci.yml deny.toml packaging/ci-plan.sh > /dev/null
commit "change the CI"
test_merge ci-only main
plan EVENT=pull_request BASE_BRANCH=main
expect "a CI change is checked but not released" needs_version=false run_checks=true build_packages=false release=false
echo "checks-$(value checks_fingerprint) 13" >> "$ARTIFACTS"
git checkout -q main
git merge -q --no-ff -m "merge ci-only" ci-only
plan EVENT=push BEFORE="$(git rev-parse HEAD^1)"
expect "a merged CI change does nothing more" needs_version=false run_checks=false checks_run=13 build_packages=false release=false

git checkout -q -b installer main
echo x > packaging/brand.sh
commit "change the packaging"
test_merge installer main
plan EVENT=pull_request BASE_BRANCH=main
expect "a packaging change needs a version" needs_version=true run_checks=true build_packages=true

git checkout -q -b dependency main
sed -i 's/9\.0\.0/9.0.1/' Cargo.lock
commit "update a dependency"
test_merge dependency main
plan EVENT=pull_request BASE_BRANCH=main
expect "a dependency update is checked" needs_version=true run_checks=true build_packages=true

for new in 0.1.10 0.2.0 1.0.0; do bash "$scripts/check-version.sh" 0.1.9 "$new"; done
for new in 0.1.9 0.1.8 0.0.10 0.2 0.2.0-rc1; do
  if bash "$scripts/check-version.sh" 0.1.9 "$new" 2> /dev/null; then
    echo "FAILED: check-version.sh accepted $new after 0.1.9" >&2
    exit 1
  fi
done
echo "ok: versions"
