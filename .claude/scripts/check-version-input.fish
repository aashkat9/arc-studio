# Checks the version a user asked for. Usage, from the repo root:
#   fish .claude/scripts/check-version-input.fish <words the user supplied>
# The one word is a version, or major, feature or minor to raise that number of the current one.
# Exit 0: go ahead. Exit 1: refuse. Exit 2: ask the user to confirm first.
# CURRENT and RELEASED replace what is read from the repo, for check-version-input-test.fish.
set scripts (status dirname)

function refuse
    echo "REFUSE: $argv"
    exit 1
end
function ask
    echo "ASK: $argv"
    exit 2
end
function higher --argument-names this other
    test "$this" != "$other"
    and test (printf '%s\n' $this $other | sort -V)[-1] = "$this"
end

test -n "$argv[1]"; or refuse "no version given. Usage: /bump-version 1.2.3, major, feature or minor"
test (count $argv) -eq 1; or refuse "expected one version, got "(count $argv)": $argv"
set new $argv[1]
if set -q CURRENT
    set current $CURRENT
else
    set current (fish $scripts/cargo-version.fish <Cargo.toml)
end
test -n "$current"; or refuse "no version found in Cargo.toml: run this from the repo root"

set now (string split . -- $current)
switch $argv[1]
    case major
        set new (math $now[1] + 1)".0.0"
    case feature
        set new "$now[1]."(math $now[2] + 1)".0"
    case minor
        set new "$now[1].$now[2]."(math $now[3] + 1)
end

string match -qr '^[vV]' -- $new; and refuse "drop the leading v: "(string sub -s 2 -- $new)
string match -qr '^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\z' -- $new
or refuse "'$new' is not major, feature, minor or three numbers like 1.2.3 (no suffix, spaces or leading zeros)"
set parts (string split . -- $new)
# The limits of a Windows Installer version.
test $parts[1] -le 255 -a $parts[2] -le 255 -a $parts[3] -le 65535
or refuse "the Windows installer allows at most 255.255.65535"

if set -q RELEASED
    set released $RELEASED
else
    set released (git tag -l 'v[0-9]*' | string replace -r '^v' '' | sort -V)[-1]
end

test "$new" != "$released"; or refuse "$new is already released"
if test -n "$released"
    higher $new $released; or refuse "$new is below the released $released"
end
test "$new" != "$current"; or refuse "the repo is already at $current"
higher $new $current; or ask "$new is lower than the unreleased $current in the repo"

# The step is counted from the last release, or from the repo when nothing is released.
set from $released
test -n "$from"; or set from $current
set last (string split . -- $from)
set next_patch "$last[1].$last[2]."(math $last[3] + 1)
set next_minor "$last[1]."(math $last[2] + 1)".0"
set next_major (math $last[1] + 1)".0.0"
if test $new = $next_major
    ask "$new is a new major version, which also archives the changelog"
else if test $new != $next_patch -a $new != $next_minor
    ask "$new skips versions after $from"
end
echo "OK: $current -> $new"
