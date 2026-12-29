# Testing

While working, run `scripts/test-changed.sh` instead of `cargo test --workspace`. It tests the crates changed since `origin/main`, plus the crates that depend on them.

- `scripts/test-changed.sh HEAD` covers only uncommitted changes.
- It only looks at `crates/`, the root Cargo files, `.cargo/` and `rust-toolchain`. If a change elsewhere can affect a test, run that test yourself.
- Before opening a PR, run the full suite: `cargo test --workspace`.
