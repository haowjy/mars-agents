import assert from "node:assert/strict";
import { chmodSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { tempRepo } from "./temp-repo.mjs";

const manifest = {
  name: "lease",
  spec: "lease.qnt",
  main: "lease",
  invariant: "one",
  mutants: [{ main: "lease_bad" }],
  targets: [{ file: "src/lease.rs", symbols: ["Lease", "Lease::take"] }],
};

/** A repository with one spec, and an `npx` that breaks the invariant only for the mutant. */
function specRepo(t) {
  const repo = tempRepo(t, {
    "src/lease.rs":
      "struct Lease { held: bool }\nimpl Lease { fn take(&mut self) { self.held = true } }\n",
    "spec/lease.qnt": "module lease { }\n",
    "spec/lease.spec.json": JSON.stringify({ ...manifest, spec: "lease.qnt" }),
    "bin/npx": `#!/bin/sh
case "$*" in *--main=lease_bad*) echo "error: $MUTANT_ERROR" >&2; exit 1;; esac
`,
  });
  chmodSync(path.join(repo.root, "bin/npx"), 0o755);
  const env = {
    PATH: `${path.join(repo.root, "bin")}${path.delimiter}${process.env.PATH}`,
    MUTANT_ERROR: "Invariant violated",
  };
  return {
    ...repo,
    check: (over) => repo.run("check-specs.mjs", [], { ...env, ...over }),
    approve: (over) => repo.run("spec-approve.mjs", ["lease"], { ...env, ...over }),
  };
}

test("no specs passes", (t) => {
  const { status, output } = tempRepo(t, {}).run("check-specs.mjs");
  assert.equal(output, "check:specs: no *.spec.json files found.\n");
  assert.equal(status, 0);
});

test("an approval holds through formatting and fails on a code or spec change", (t) => {
  const { check, approve, write, commit } = specRepo(t);
  assert.match(check().output, /never approved/);
  assert.equal(approve().status, 0);
  commit();
  assert.equal(check().status, 0);

  write({
    "src/lease.rs":
      "/// Docs.\nstruct Lease {\n    held: bool,\n}\nimpl Lease {\n    fn take(&mut self) {\n        self.held = true\n    }\n}\n",
    "spec/lease.qnt": "// A note.\nmodule lease {\n}\n",
  });
  assert.equal(check().status, 0);

  // Escaped quotes inside a Quint string must not end the string early and treat `//` as a comment.
  write({ "spec/lease.qnt": 'module lease { val s = "a \\" // b" }\n' });
  assert.equal(approve().status, 0);
  write({ "spec/lease.qnt": 'module lease { val s = "a \\" // c" }\n' });
  assert.equal(check().status, 1);
  write({ "spec/lease.qnt": "module lease { }\n" });
  assert.equal(approve().status, 0);
  commit();

  write({
    "src/lease.rs":
      "struct Lease { held: bool }\nimpl Lease { fn take(&mut self) { self.held = false } }\n",
  });
  const drift = check();
  assert.equal(drift.status, 1);
  assert.match(drift.output, /code changed[^]*- src\/lease\.rs#Lease::take\n[^]*held = false/);
  assert.doesNotMatch(drift.output, /#Lease\n/);

  write({ "src/lease.rs": "struct Lease;\n", "spec/lease.qnt": "module lease { val x = 1 }\n" });
  assert.match(check().output, /missing target symbol: src\/lease\.rs#Lease::take/);
});

test("a mutant that fails for another reason than the invariant is refused", (t) => {
  const { approve } = specRepo(t);
  const { status, output } = approve({ MUTANT_ERROR: "Main module not found" });
  assert.equal(status, 1);
  assert.match(output, /Main module not found/);
});
