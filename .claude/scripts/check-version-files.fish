# Does every file that states the version agree? Usage, from the repo root:
#   fish .claude/scripts/check-version-files.fish <version>
# Exit 0: they do. Exit 1: each one that does not is printed.
set new $argv[1]
set failed 0
function stop
    echo "STOP: $argv"
    set -g failed 1
end

grep -qx "pkgver=$new" packaging/arch/PKGBUILD; or stop "packaging/arch/PKGBUILD is not at $new"
grep -F '**Status:**' README.md | grep -qF "($new)"; or stop "the README status line is not at $new"
bash packaging/release-notes.sh "v$new" >/dev/null 2>&1; or stop "Cargo.toml is not at $new, or CHANGELOG.md has nothing under ## $new"
cargo metadata --locked --offline --format-version 1 >/dev/null 2>&1; or stop "Cargo.lock does not match Cargo.toml"
exit $failed
