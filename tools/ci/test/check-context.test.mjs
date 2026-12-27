import assert from "node:assert/strict";
import { test } from "node:test";
import { tempRepo } from "./temp-repo.mjs";

const lines = (output) => output.trim().split("\n");

test("links, anchors and conflict markers are checked", (t) => {
  const { commit, run } = tempRepo(t, {
    "README.md": [
      "[ok](docs/a.md#agentsname-overlay) [dir](docs) [web](https://example.com/x) `[code](gone.md)`",
      "[gone](docs/gone.md)",
      "[heading](docs/a.md#nope)",
      "```",
      "[fenced](gone.md)",
      "```",
      "```inline``` then [after-span](docs/gone2.md)",
      "<<<<<<< HEAD",
      "[bad](%zz.md)",
    ].join("\n"),
    "docs/a.md": "# `[agents.<name>]` overlay\r\n",
    "tests/fixtures/x.md": "[gone](gone.md)\n",
  });
  commit();
  const { status, output } = run("check-context.mjs", ["--base", "HEAD"]);
  assert.equal(status, 1);
  assert.deepEqual(lines(output), [
    "README.md:8: merge conflict marker",
    "README.md:2: broken link: docs/gone.md",
    "README.md:3: missing heading: docs/a.md#nope",
    "README.md:7: broken link: docs/gone2.md",
    "README.md:9: invalid link: %zz.md",
    "check-context: 5 problem(s)",
  ]);
});

test("guides may not name code the branch removed", (t) => {
  const { commit, write, git, run } = tempRepo(t, {
    "AGENTS.md": [
      "`src/old.rs` `src/kept.rs` `never/existed.rs`",
      "`old_name` `old_call()` `OldType` `Kept::gone` `Kept::stays` `with_extension` `never_there`",
    ].join("\n"),
    "crates/core/Cargo.toml": "",
    "crates/core/.context/notes.md": "`src/old.rs`\n",
    "crates/core/src/old.rs": "",
    "README.md": "`old_name` is history here\n",
    "src/old.rs": "struct OldType;",
    "src/kept.rs":
      "fn old_name() {} fn old_call() {} struct Kept; impl Kept { fn gone() {} fn stays() { p.with_extension() } }",
    "src/other.rs": "fn gone() {}",
  });
  const base = commit();
  git("rm", "-q", "src/old.rs", "crates/core/src/old.rs");
  write({ "src/kept.rs": "// old_name moved\nstruct Kept; impl Kept { fn stays() {} }" });
  commit();

  const { status, output } = run("check-context.mjs", ["--base", base]);
  assert.equal(status, 1);
  assert.deepEqual(lines(output).sort(), [
    "AGENTS.md:1: reference to removed path: src/old.rs",
    "AGENTS.md:2: reference to removed Rust name: Kept::gone",
    "AGENTS.md:2: reference to removed Rust name: OldType",
    "AGENTS.md:2: reference to removed Rust name: old_call()",
    "AGENTS.md:2: reference to removed Rust name: old_name",
    "check-context: 6 problem(s)",
    "crates/core/.context/notes.md:1: reference to removed path: src/old.rs (was crates/core/src/old.rs)",
  ]);

  const shallow = run("check-context.mjs");
  assert.equal(shallow.status, 0);
  assert.match(shallow.output, /no merge base with origin\/main/);
  assert.notEqual(run("check-context.mjs", ["--base", "nope"]).status, 0);
});
