# Usage: fish .claude/scripts/check-version-input-test.fish
set script (status dirname)/check-version-input.fish
set -g failed 0

# expect <exit code> <in the repo> <released> <words>...
function expect --inherit-variable script --argument-names want current released
    CURRENT=$current RELEASED=$released fish $script $argv[4..] >/dev/null 2>&1
    set got $status
    if test $got != $want
        echo "FAIL: '$argv[4..]' with $current in the repo and $released released gave $got, expected $want"
        set -g failed 1
    end
end

expect 0 0.1.1 0.1.0 0.2.0
# The ordinary case: the version in the repo has been released.
for good in 0.1.2 0.2.0
    expect 0 0.1.1 0.1.1 $good
end
for bad in "" v0.2.0 0.2 1 0.2.0.1 0.2.0-beta latest 00.2.0 0.02.0 "0.2.0 " 0.2.0\n "0.2.0;ls" -0.2.0 256.0.0 0.256.0 0.2.65536 0.1.1 0.1.0 0.0.9
    expect 1 0.1.1 0.1.0 $bad
end
expect 1 0.1.1 0.1.0
expect 1 0.1.1 0.1.0 0.2.0 0.3.0
for unusual in 0.1.2 0.1.3 0.3.0 0.2.1 1.0.0 2.0.0
    expect 2 0.1.1 0.1.0 $unusual
end
# A keyword raises one number of the version in the repo and zeroes those after it.
for case in minor:1.2.4 feature:1.3.0 major:2.0.0
    set pair (string split : $case)
    set output (CURRENT=1.2.3 RELEASED=1.2.3 fish $script $pair[1])
    string match -q "*$pair[2]*" -- $output
    or begin
        echo "FAIL: $pair[1] gave '$output', expected $pair[2]"
        set -g failed 1
    end
end
expect 0 0.1.1 0.1.1 minor
expect 0 0.1.1 0.1.1 feature
expect 2 0.1.1 0.1.1 major
# The repo's version is not released yet, so raising it skips it.
expect 2 0.1.1 0.1.0 minor
for bad in Minor patch majorr "minor "
    expect 1 0.1.1 0.1.1 $bad
end
# Lowering a version that was never released.
expect 2 0.2.0 0.1.0 0.1.1

test $failed = 0; and echo "ok: all inputs"
exit $failed
