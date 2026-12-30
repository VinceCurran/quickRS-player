#!/usr/bin/env bash
# Copies the licences that go with a download (quickRS's, and the compiled-in fonts' and code's) into a folder:
#   bash tools/licences.sh DIR
# The Linux packages (tools/linux/bundle.sh) and the Android app (.github/workflows/builds.yml) use it. The names are
# those in the Windows zip (share/package.ps1) and the Mac app (tools/mac/bundle.sh).
set -euo pipefail
[ $# = 1 ] || { echo "usage: licences.sh DIR" >&2; exit 2; }
mkdir -p "$1"
dir="$(cd "$1" && pwd)"
cd "$(dirname "$0")/.."
cp LICENSE "$dir/quickRS.txt"
cp assets/fonts/OFL.txt "$dir/Manrope-OFL.txt"
cp assets/fonts/Bravura-OFL.txt "$dir/Bravura-OFL.txt"
cp assets/fonts/pedal-fonts-OFL.txt "$dir/pedal-fonts-OFL.txt"
cp assets/wem/LICENSE-ww2ogg.txt "$dir/ww2ogg.txt"
cp vendor/nam-rs/LICENSE "$dir/nam-rs.txt"
