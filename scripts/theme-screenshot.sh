#!/bin/sh
# Makes themes/twentytwentysix/screenshot.png without a browser (macOS only).
#
# 1. A Rust test renders the theme's home page (on a scratch SQLite database) to an HTML file.
# 2. `qlmanage` (Quick Look, WebKit) draws the file as a PNG.
# 3. `sips` cuts it to WordPress's screenshot size: 1200 x 900 (4:3), from the top of the page.
#
# Run it from the repository root: scripts/theme-screenshot.sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
html="$work/page.html"

MC_SCREENSHOT_HTML="$html" cargo test -p mission-control-app --test theme_screenshot \
  -- --ignored --nocapture
qlmanage -t -s 1200 -o "$work" "$html" >/dev/null 2>&1
raw="$work/page.html.png"
[ -f "$raw" ] || { echo "qlmanage did not make a PNG" >&2; exit 1; }
out="$root/themes/twentytwentysix/screenshot.png"
# Quick Look draws a square thumbnail of the page's top: keep the 4:3 part.
sips -s format png --cropToHeightWidth 900 1200 "$raw" --out "$out" >/dev/null
sips -g pixelWidth -g pixelHeight "$out"
