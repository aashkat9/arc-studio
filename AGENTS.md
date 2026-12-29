# Working on Arc

Arc is a digital audio workstation for Linux and Windows, written in Rust. It ships as two programs on one engine: `arc-studio`, the desktop app (iced), and `arc`, the command-line tool.

## Read first

- [docs/architecture.md](docs/architecture.md): the map of the code. Find the part you are changing before you edit. Section 2 lists the crates and what each may depend on.
- [.claude/rules/](.claude/rules/): the full coding, testing and project rules. They apply to every agent, not only Claude.
- [README.md](README.md): build requirements, CLI examples and the list of crates.
- [docs/windows.md](docs/windows.md): building and testing on Windows.

## Commands

```sh
cargo run -p daw-gui              # the app
cargo run -p daw-cli -- --help    # the CLI
scripts/test-changed.sh           # while working: the crates changed since origin/main, and their dependents
```

Before you open a pull request, run what CI runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

CI also runs clippy and the tests on Windows, and `cargo deny check`. On Linux the plugin window tests need `Xvfb`.

## Rules that must not break

- **One source of truth.** `daw-core::Session` owns `ProjectState`. The GUI and the CLI send `EditCommand`s and read the result; they never change the state directly.
- **The audio thread never allocates, frees, locks, blocks or logs.** Memory work happens on the control thread. `crates/daw-audio/tests/rt_safety.rs` checks this.
- **The GUI and the CLI are equal.** Every GUI edit is made of `EditCommand`s that an `arc` subcommand can also send.
- **Crates stay in their layers.** `crates/daw-cli/tests/workspace_layers.rs` enforces the dependency table in the architecture document.
- **Plugin formats stay contained.** In `daw-plugin-host`, CLAP code lives in `src/clap/` and VST3 code in `src/vst3/`.
- **No new `unsafe`** outside the exceptions listed in section 2 of the architecture document.

If a change needs one of these to bend, stop and raise it instead of working around the test.

## Conventions

- Write simple, explicit code. Comments say why, not what.
- Use `module_name.rs` with a `module_name/` folder, not `module_name/mod.rs`. The exception is `tests/common/mod.rs`.
- The product's names live in `crates/daw-model/src/brand.rs`. Use those constants in code. The packaging scripts read that file.
- New behaviour and bug fixes come with a test. Do not regenerate the files in `crates/daw-core/tests/golden/` to make a test pass, unless the sound was meant to change.
- Do not edit the audio in `library/`. Each kit has its own licence file.

## Pull requests

- Work on a branch. Never push to `main`.
- A change to the app needs a higher `version` in the root `Cargo.toml`, an updated `Cargo.lock`, and a section for that version in `CHANGELOG.md`. Merging it publishes a release, so ask the maintainer which version to use.
- Write changelog lines for people who use the app.
- Update `docs/architecture.md`, `docs/roadmap.md` and `README.md` when the change makes them out of date.
- Never commit secrets, build output or personal files.
