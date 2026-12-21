# Mars Architecture Atlas

Interactive multi-page HTML Atlas (v2) for the `mars-agents` codebase, rendered via the Atlas CDN runtime (`@v0.29.1`).

## Pages

- `index.html` — Hub, system overview, subsystem map, and design invariants
- `sync-pipeline.html` — 7-phase typed sync pipeline, diff matrix, crash journals, and `mars upgrade`
- `resolve-and-sources.html` — Pure `mars_schema::resolve`, engine fallback, version ladder, and Git/tarball caches
- `schema-and-compile.html` — `mars-schema` & WASM, compiler, target specs (`.claude`, `.codex`, `.opencode`, `.pi`, `.agy`), and `mars build`
- `models-and-routing.html` — Model catalog cache, probe caches, auth evidence, harness routing, launch policy, and curation
- `state-machines.html` — The 6 recurring patterns and complete index of all 54 state machines

## Viewing Locally

Serve over HTTP (not `file://`) so ES modules load cleanly:

```sh
python3 -m http.server -d docs/atlas 8080
```

Then open `http://localhost:8080/index.html`.

## Validating

Run the fail-closed Atlas validator across all pages (using `/atlas`'s `atlas-check.mjs`):

```sh
node /path/to/skills/atlas/scripts/atlas-check.mjs docs/atlas/*.html
```
