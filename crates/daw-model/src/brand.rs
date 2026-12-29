// The product's names. Change them here: `packaging/brand.sh` and `daw-gui/build.rs` read this
// file as text, so keep it to these three one-line string constants and no inner doc comment.
// The binary names in `daw-cli/Cargo.toml` and `daw-gui/Cargo.toml` are literals; tests check
// they match.

/// The DAW's name, shown in window titles, dialogs and installers.
pub const APP_NAME: &str = "Arc";
/// The project file extension, without the dot.
pub const PROJECT_EXTENSION: &str = "arc";
/// The command-line tool's name. The GUI binary is this name plus `-studio`.
pub const CLI_NAME: &str = "arc";
