# Prints the workspace version of the Cargo.toml on stdin.
cat | string replace -rf '^version = "(.*)"$' '$1' | head -n 1
