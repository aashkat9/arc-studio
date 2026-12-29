#!/usr/bin/env fish
# Builds Arc and installs it into /usr/local, which wins over a packaged copy in /usr without
# touching its files.
# Set PREFIX to install somewhere else. Do not use ~/.local: the bundled sounds would land in
# the folder that holds your own library.

set repo (path dirname (path dirname (path resolve (status filename))))
set prefix /usr/local
set -q PREFIX; and set prefix $PREFIX
set release $repo/target/release

# Built as you, before any sudo. The target folder is named so CARGO_TARGET_DIR cannot move it.
cargo build --release -p daw-gui -p daw-cli --manifest-path $repo/Cargo.toml --target-dir $repo/target
or exit 1

# The nearest folder that exists decides whether sudo is needed.
set existing $prefix
while not test -e $existing
    set existing (path dirname $existing)
end
# `env` runs the command as it is: fish rejects an empty command variable.
set as_root env
test -w $existing; or set as_root sudo

function fill_template
    sed -e s/@APP_NAME@/Arc/g -e s/@APP_ID@/arc/g -e s/@GUI_BIN@/arc-studio/g \
        -e s/@PROJECT_EXTENSION@/arc/g $argv[1]
end

set share $prefix/share
$as_root install -Dm755 -t $prefix/bin $release/arc-studio $release/arc
or exit 1
# Replaced whole, so sounds removed from the repo do not linger.
$as_root rm -rf $share/arc/library
and $as_root mkdir -p $share/arc $share/applications $share/mime/packages
and $as_root cp -r $repo/library $share/arc/library
and fill_template $repo/packaging/linux/app.desktop.in | $as_root tee $share/applications/arc.desktop >/dev/null
and fill_template $repo/packaging/linux/mime.xml.in | $as_root tee $share/mime/packages/arc.xml >/dev/null
and $as_root install -Dm644 $repo/packaging/linux/app.png $share/icons/hicolor/256x256/apps/arc.png
or exit 1

# Without these, .arc files may not open with Arc until the next login.
command -q update-mime-database; and $as_root update-mime-database $share/mime
command -q update-desktop-database; and $as_root update-desktop-database $share/applications

echo "Installed Arc into $prefix."
