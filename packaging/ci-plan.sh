# Decides what a CI run has to do and writes it to $GITHUB_OUTPUT.
#
# Each commit gets a fingerprint of its code files. A run that passes stores an artifact named
# after the fingerprint, so a later run on the same code finds it and skips the work.
# Needs the full git history, plus:
#   EVENT        pull_request, push (to main) or workflow_dispatch (always runs everything)
#   BASE_BRANCH  the branch a pull request merges into
#   DRAFT        "true" for a draft pull request
#   BEFORE       the commit main was at before a push
#   REPO, GH_TOKEN
set -euo pipefail

# Changes to these never need checks, packages or a version.
non_code=$'\t''(docs/|\.claude/|open_issues/|[^/]+\.md$|\.gitignore$)'
# Changes to these are checked, but the app stays the same: no packages and no version.
ci_only=$'\t''(\.github/|deny\.toml$|packaging/(ci-plan|ci-plan-test|check-version|release-notes)\.sh$)'

code_files() { git -c core.quotePath=false ls-tree -r "$1" | grep -vE "$non_code"; }
hash_input() { sha256sum | cut -c1-20; }
version_of() { git show "$1:Cargo.toml" | sed -n 's/^version = "\(.*\)"/\1/p' | head -1; }

app_fingerprint() { code_files "$1" | grep -vE "$ci_only" | hash_input; }
# Includes the CI files, so a change to how packages are built also builds them again.
packages_fingerprint() { code_files "$1" | hash_input; }

# Leaves out the app's own version number, so choosing a version does not repeat the checks.
checks_fingerprint() {
  {
    code_files "$1" | grep -vE $'\t''(Cargo\.toml|Cargo\.lock|packaging/arch/PKGBUILD)$'
    git show "$1:Cargo.toml" | sed '/^version = /d'
    git show "$1:Cargo.lock" | sed '/^name = "daw-/{n;d}'
    git show "$1:packaging/arch/PKGBUILD" | sed '/^pkgver=/d'
  } | hash_input
}

# Prints the run that stored an artifact, or nothing. A failed lookup only means more work.
run_with_artifact() {
  gh api "repos/$REPO/actions/artifacts?name=$1&per_page=100" --jq '
    [.artifacts[]
      | select(.expired | not)
      | select(.workflow_run.head_repository_id == .workflow_run.repository_id)
      | .workflow_run.id][0] // empty' \
    || echo "::warning::could not look up $1, so its jobs run again" >&2
}

into_main=false
case "$EVENT" in
  pull_request)
    # GitHub checks out the merge of the pull request into its base, so the first parent is the base.
    base="HEAD^1"
    if [[ "$BASE_BRANCH" == main ]]; then into_main=true; fi
    ;;
  push)
    base="$BEFORE"
    into_main=true
    ;;
  workflow_dispatch) base="HEAD" ;;
  *)
    echo "ci-plan.sh: unexpected event $EVENT" >&2
    exit 1
    ;;
esac

checks="$(checks_fingerprint HEAD)"
packages="$(packages_fingerprint HEAD)"
base_packages="$(packages_fingerprint "$base")"
app="$(app_fingerprint HEAD)"
base_app="$(app_fingerprint "$base")"

needs_version=false
run_checks=false
build_packages=false
release=false
checks_run=""
packages_run=""

if [[ "$EVENT" == workflow_dispatch ]]; then
  run_checks=true
  build_packages=true
elif [[ "$packages" != "$base_packages" ]]; then
  checks_run="$(run_with_artifact "checks-$checks")"
  if [[ -z "$checks_run" ]]; then run_checks=true; fi

  if [[ "$into_main" == true && "$app" != "$base_app" ]]; then
    needs_version=true
    packages_run="$(run_with_artifact "packages-$packages")"
    if [[ -z "$packages_run" && "${DRAFT:-false}" != true ]]; then build_packages=true; fi
    if [[ "$EVENT" == push ]]; then release=true; fi
  fi
fi

{
  echo "checks_fingerprint=$checks"
  echo "packages_fingerprint=$packages"
  echo "version=$(version_of HEAD)"
  echo "base_version=$(version_of "$base")"
  echo "needs_version=$needs_version"
  echo "run_checks=$run_checks"
  echo "checks_run=$checks_run"
  echo "build_packages=$build_packages"
  echo "packages_run=$packages_run"
  echo "release=$release"
} | tee -a "$GITHUB_OUTPUT"
