# The contract as data

The reader is exercised by a fixture corpus (`crates/mars-schema/fixtures/`), one directory of
cases per suite. Mars's tests (`cargo test -p mars-schema`), the npm package
(`node crates/mars-schema-wasm/run-fixtures.mjs`) and Meridian Flow, against the version of
`@meridian-flow/mars-schema` it pins, all run it. A change to a pinned reader that changes a
fixture's reading is a change to the contract, which is why the key tables, the tool vocabulary and
the fixtures are published together.

| Suite | Pins |
|---|---|
| `read` | the reading of one Agent, skill or `mars.toml`: typed fields, ordered frontmatter pairs, body, diagnostics with codes and paths |
| `emit` | how a value is written as YAML for a splice, including quoting and refusals |
| `prepare` | classifying and reading one package root |
| `normalize` | reading a foreign repository as schema v1 packages |
| `match-mcp-call` | the calls a rule on an MCP parameter matches, each answer checked on Claude Code |
| `vocabulary` | the capabilities, aliases and per-host native tools |

The vocabulary is authoritative in `crates/mars-schema/src/tool_natives.rs`; the table in
`docs/config/agent-compilation.md` is a reading copy of `fixtures/vocabulary/expected.json`. The
MCP grammar is `src/mcp.rs`, its per-host projection `project_mcp` in `src/tool_project.rs`,
and foreign spellings are lifted in `src/lift.rs`.
