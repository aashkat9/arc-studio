# Prints LICENSE as RTF, the only format the installer's license page can show.
# Usage: bash installer/license-rtf.sh > license.rtf
set -euo pipefail
cd "$(dirname "$0")/.."

# A fixed-width font, small enough that the license's own line breaks fit the page.
printf '%s' '{\rtf1\ansi\deff0{\fonttbl{\f0\fmodern Consolas;}}\f0\fs14'
sed -e 's/[\\{}]/\\&/g' -e 's/^/\\pard /' -e 's/$/\\par\r/' LICENSE
printf '}\n'
