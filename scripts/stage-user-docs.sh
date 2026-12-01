#!/usr/bin/env bash
# Copies the user docs (docs/ without dev/, internals/ and .context/) to DEST for a package to ship beside
# the binary: the wheel's data directory and each npm platform package.
set -euo pipefail

dest=${1:?usage: stage-user-docs.sh DEST}
root=$(cd "$(dirname "$0")/.." && pwd)

rm -rf "$dest"
mkdir -p "$dest"
cp -R "$root/docs/." "$dest/"
rm -rf "$dest/dev" "$dest/internals" "$dest/.context"
