#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

ATLAS_CHECK=""
if [[ -n "${ATLAS_CHECK_MJS:-}" && -f "${ATLAS_CHECK_MJS}" ]]; then
  ATLAS_CHECK="${ATLAS_CHECK_MJS}"
else
  for candidate in \
    ".claude/skills/atlas/scripts/atlas-check.mjs" \
    ".mars/skills/atlas/scripts/atlas-check.mjs" \
    ".agy/skills/atlas/scripts/atlas-check.mjs"; do
    if [[ -f "$candidate" ]]; then
      ATLAS_CHECK="$candidate"
      break
    fi
  done
fi

if command -v node >/dev/null 2>&1 && [[ -n "$ATLAS_CHECK" ]]; then
  printf 'check-atlas: running %s on docs/atlas/*.html\n' "$ATLAS_CHECK" >&2
  node "$ATLAS_CHECK" docs/atlas/*.html
else
  printf 'check-atlas: skipping atlas-check.mjs (node or atlas-check.mjs not installed)\n' >&2
fi

if command -v meridian >/dev/null 2>&1; then
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT

  # Extract every fenced ```mermaid block from docs/atlas/*.html into temporary .md files.
  BLOCK_COUNT=0
  for html in docs/atlas/*.html; do
    base="$(basename "$html" .html)"
    out_md="$TMP_DIR/${base}.md"
    awk '
      /^```mermaid[[:space:]]*$/ { in_block = 1; found = 1; print; next }
      in_block && /^```[[:space:]]*$/ { in_block = 0; print; print ""; next }
      in_block { print }
      END { exit(found ? 0 : 1) }
    ' "$html" > "$out_md" && BLOCK_COUNT=$((BLOCK_COUNT + 1)) || rm -f "$out_md"
  done

  if [[ "$BLOCK_COUNT" -gt 0 ]]; then
    printf 'check-atlas: running meridian mermaid check --strict on %d extracted pages\n' "$BLOCK_COUNT" >&2
    meridian mermaid check "$TMP_DIR" --strict
  fi
else
  printf 'check-atlas: skipping meridian mermaid check (meridian not on PATH)\n' >&2
fi
