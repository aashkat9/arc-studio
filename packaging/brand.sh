# The product's names, read from crates/daw-model/src/brand.rs so that file stays the single
# source. Source this from bash: `source packaging/brand.sh`.
brand_file="$(dirname "${BASH_SOURCE[0]}")/../crates/daw-model/src/brand.rs"
read_const() { sed -n "s/^pub const $1: &str = \"\(.*\)\";/\1/p" "$brand_file"; }
APP_NAME="$(read_const APP_NAME)"
PROJECT_EXTENSION="$(read_const PROJECT_EXTENSION)"
CLI_NAME="$(read_const CLI_NAME)"
# The lowercase name for packages, folders, icons and the MIME type, such as `arc`.
APP_ID="${APP_NAME,,}"
# Must match the [[bin]] name in crates/daw-gui/Cargo.toml; a test there checks it.
GUI_BIN="${CLI_NAME}-studio"
if [[ -z "$APP_NAME" || -z "$PROJECT_EXTENSION" || -z "$CLI_NAME" ]]; then
  echo "brand.sh: could not read the names from $brand_file" >&2
  return 1 2>/dev/null || exit 1
fi
export APP_NAME PROJECT_EXTENSION CLI_NAME APP_ID GUI_BIN
