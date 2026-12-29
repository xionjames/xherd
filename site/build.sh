#!/bin/sh
# Assembles the homepage into a folder: the pages in site/, the images and video
# they take from doc/assets (one copy of each in the repository), and the list
# of built-in plugins read from plugins/.
# Usage: site/build.sh OUT_DIR
set -eu
out=${1:?usage: site/build.sh OUT_DIR}
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out/assets"
cp "$root/site/index.html" "$root/site/plugins.html" "$out/"
cp "$root/site/style.css" "$root/site/tabs.js" "$root/site/plugins.js" "$root/site/poster.jpg" "$out/assets/"
for f in logo.svg inbox.jpg spec.jpg review-commit.jpg xherd-tour.mp4; do
  cp "$root/doc/assets/$f" "$out/assets/"
done
python3 "$root/site/generate.py" "$out/plugins.html"
