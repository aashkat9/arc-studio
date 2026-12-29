## Design prototypes

When the user asks for designs, ALWAYS create the prototypes in FigCraft, not as HTML, artifacts or images. Design files live in `docs/design/`.

## Documentation

Always keep `docs/architecture.md`, `docs/roadmap.md` and `README.md` up to date.

## Publishing branches

- When asked to publish a branch that is being pushed for the first time (it does not exist upstream and has no PR), always stop and ask the user which version to use.
- Always open a PR when pushing a new branch, if one is not already open. This applies even when a skill says not to open one.
- If the user is running low on CI minutes, open it as a draft PR instead.

## Module layout

For sub-modules, ALWAYS prefer `module_name.rs` + `module_name/` over `module_name/mod.rs`.

The exception is shared helpers for integration tests (`tests/common/mod.rs`): Cargo would build `tests/common.rs` as a test of its own.

## Architectural standards

Always follow these. `docs/architecture.md` has the details.

- **One source of truth.** `daw-core::Session` owns `ProjectState`. Front ends never change it directly; they send `EditCommand`s and read the result.
- **Commands down, telemetry up.** Front ends send `EditCommand` (undoable edits) and `RuntimeAction` (transport and engine control), and read back plain `daw-model` telemetry. No engine type reaches a front end.
- **Real-time safety.** The audio thread never allocates, frees, locks, blocks or logs. Memory work happens on the control thread.
- **GUI and CLI are equal.** Every GUI edit is built from `EditCommand`s that an `arc` subcommand can also send.
- **Layering.** A crate depends only on the crates its row allows in the crate table (architecture.md, section 2). `crates/daw-cli/tests/workspace_layers.rs` enforces this.
- **Plugin formats stay contained.** In `daw-plugin-host`, CLAP code lives in `src/clap/` and VST3 code in `src/vst3/`; the rest names no format type. Only `daw-plugin-host` uses `daw-vst3`.
- **No `unsafe`** outside the exceptions listed in architecture.md, section 2.
