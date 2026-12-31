#!/usr/bin/env bash
# Puts the wild linker, which .cargo/config.toml asks for, on an Ubuntu CI runner.
set -euo pipefail
# Change the two together: the hash is that of the version's download.
version=0.11.0
sha256=25012a78de164686f552b7703b5d0223adab4829c79cd1fb351108221d61c7d8
download=$(mktemp -d)
trap 'rm -rf "$download"' EXIT
curl -fsSL --retry 5 --retry-all-errors -o "$download/wild.tar.gz" \
  "https://github.com/wild-linker/wild/releases/download/$version/wild-linker-$version-x86_64-unknown-linux-gnu.tar.gz"
echo "$sha256  $download/wild.tar.gz" | sha256sum --check
sudo tar -xzf "$download/wild.tar.gz" -C /usr/local/bin --strip-components=1 --wildcards '*/wild'
wild --version
