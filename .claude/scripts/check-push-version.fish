# Is this branch's version bumped properly? Run from the root of the repo being pushed.
# Exit 0: push. Exit 1: stop, and show the reasons.
set scripts (status dirname)

if not test -f Cargo.toml -a -f packaging/check-version.sh
    echo "OK: this repo has no version"
    exit 0
end
if not git fetch --quiet --tags origin main
    echo "STOP: cannot fetch origin/main"
    exit 1
end

# The same two patterns as packaging/ci-plan.sh: changes to these need no new version.
set no_version '^(docs/|\.claude/|open_issues/|[^/]+\.md$|\.gitignore$|\.github/|deny\.toml$|packaging/(ci-plan|ci-plan-test|check-version|release-notes)\.sh$)'
set base (git merge-base origin/main HEAD)
or begin
    echo "STOP: no common history with origin/main"
    exit 1
end
set app_changes (begin
    git diff --name-only $base
    git ls-files --others --exclude-standard
end | grep -vE $no_version)
if not set -q app_changes[1]
    echo "OK: the app is unchanged, so no new version is needed"
    exit 0
end

set old (git show origin/main:Cargo.toml | fish $scripts/cargo-version.fish)
set new (fish $scripts/cargo-version.fish <Cargo.toml)
set failed 0
if not bash packaging/check-version.sh "$old" "$new" >/dev/null 2>&1
    echo "STOP: version $new is not above $old on main"
    set failed 1
end
if git rev-parse -q --verify "refs/tags/v$new" >/dev/null
    echo "STOP: v$new is already released"
    set failed 1
end
fish $scripts/check-version-files.fish "$new"; or set failed 1

test $failed = 0; and echo "OK: $old -> $new"
exit $failed
