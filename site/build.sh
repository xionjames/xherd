#!/bin/sh
# Assembles the homepage into a folder: the page plus the images and video it
# takes from doc/assets, so there is one copy of each in the repository.
# Usage: site/build.sh OUT_DIR
set -eu
out=${1:?usage: site/build.sh OUT_DIR}
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out/assets"
cp "$root/site/index.html" "$out/"
cp "$root/site/poster.jpg" "$out/assets/"
for f in logo.svg inbox.jpg spec.jpg review-commit.jpg xherd-tour.mp4; do
  cp "$root/doc/assets/$f" "$out/assets/"
done
