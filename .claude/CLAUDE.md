Rules live in `.claude/rules/`. Always read them before executing the task for a prompt.

## CI failures

A CI failure is fixed only when the same mistake cannot slip through again.

1. Read the failed log and find the root cause. A rerun that passes is not a fix.
2. With the fix, add a permanent check for that kind of mistake, one that fails as early as possible: a test, a lint, a script or a line in this file.
3. If you cannot find the cause, make the next failure explain itself (which assertion, which events) and tell the user it is not fixed.

## Before pushing Rust changes

CI also builds on Windows. Run this for every changed crate, and for every crate that uses something `cfg`-gated that changed:

```sh
cargo clippy --target x86_64-pc-windows-msvc -p <crate> --all-targets --locked -- -D warnings
```

`daw-core`, `daw-cli` and `daw-gui` cannot be checked this way, because SQLite does not cross-compile here. In those, check every `#[cfg]` you touch by reading both sides, and tell the user Windows was not checked. Tests only run on Windows in CI: a test must not depend on timing, path separators or file locking behaving as on Linux.

A test that checks something did not wait for a timeout sets its limit close under that timeout, not at how fast it runs here, and prints the time it measured.
