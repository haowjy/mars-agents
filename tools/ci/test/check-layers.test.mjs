import assert from "node:assert/strict";
import { test } from "node:test";
import {
  checkCrates,
  checkModules,
  checkPurity,
  readDependencies,
  readModuleGraph,
} from "../check-layers.mjs";
import { tempRepo } from "./temp-repo.mjs";

test("dependencies are read from every table form", () => {
  const manifest = `
[package]
name = "x"
[dependencies]
a = "1"
"b" = { version = "1", features = [
  "f",
] }
c.workspace = true
d = { package = "real-d", version = "1" }
[dependencies.e]
version = "1"
package = "real-e"
[target.'cfg(unix)'.dependencies]
f = "1"
[target.'cfg(unix)'.build-dependencies.g]
version = "1"
[dev-dependencies] # tests
h = "1"
[features]
i = []
`;
  assert.deepEqual(
    readDependencies(manifest).map(({ name, kind }) => `${kind}:${name}`),
    [
      "dependencies:a",
      "dependencies:b",
      "dependencies:c",
      "dependencies:real-d",
      "dependencies:real-e",
      "dependencies:f",
      "build-dependencies:g",
      "dev-dependencies:h",
    ],
  );
});

test("a host crate is refused outside dev-dependencies, a workspace crate everywhere", (t) => {
  const { root } = tempRepo(t, {
    "Cargo.toml": `[dependencies]\nclap = "4"\n[dev-dependencies]\ntempfile = "3"\napp = "1"\n`,
  });
  const rule = {
    crate: "core",
    manifest: "Cargo.toml",
    never: ["app"],
    neverShipped: ["clap", "tempfile"],
  };
  assert.deepEqual(checkCrates(root, [rule]), [
    "Cargo.toml: core must not depend on clap ([dependencies])",
    "Cargo.toml: core must not depend on app ([dev-dependencies])",
  ]);
});

test("host access is refused in code a normal build compiles", (t) => {
  const { root } = tempRepo(t, {
    "src/lib.rs": "mod a;\n#[cfg(test)]\nmod tests;\n",
    "src/a.rs":
      "use std::{\n    fmt,\n    fs,\n};\nuse std::net::IpAddr;\n#[cfg(test)]\nmod t { use std::env; }\n",
    "src/tests.rs": "use std::fs;\n",
  });
  const rule = {
    crate: "core",
    root: "src/lib.rs",
    forbidden: ["std::fs", "std::net", "std::env"],
    except: ["std::net::IpAddr"],
  };
  assert.deepEqual(checkPurity(root, [rule]), [
    "src/a.rs:3: core must not use std::fs outside tests (std::fs)",
  ]);
});

test("layers, upward imports and cycles are held, and stale entries fail", (t) => {
  const { root } = tempRepo(t, {
    "src/lib.rs": "mod top; mod low; mod peer; mod other;",
    "src/top.rs": "use crate::low::L;",
    "src/low/mod.rs": "mod deep;\nuse crate::peer::P;",
    "src/low/deep.rs": "fn f() { super::super::top::go() }",
    "src/peer.rs": "use super::low::L;",
    "src/other.rs": "",
  });
  const graph = readModuleGraph(root, "src/lib.rs");
  assert.deepEqual([...graph.edges.keys()].sort(), [
    "low -> peer",
    "low -> top",
    "peer -> low",
    "top -> low",
  ]);

  const layers = [{ modules: ["top"] }, { modules: ["low", "peer", "other"] }];
  const problems = (over) =>
    checkModules(graph, { layers, allowedUpward: {}, allowedCycles: [], ...over }).problems;
  assert.deepEqual(problems({}), [
    "src/low/deep.rs:1: upward import: low (L0) -> top (L1)",
    "module cycle low <-> peer: new here: low, peer",
  ]);
  const allowed = {
    allowedUpward: { "low -> top": ["src/low/deep.rs"] },
    allowedCycles: ["low", "peer"],
  };
  assert.deepEqual(problems(allowed), []);
  assert.deepEqual(
    problems({
      allowedUpward: {
        "low -> top": ["src/low/deep.rs", "src/low/mod.rs"],
        "peer -> top": ["src/peer.rs"],
      },
      allowedCycles: ["low", "peer", "other"],
    }),
    [
      'ALLOWED_UPWARD_IMPORTS["low -> top"]: src/low/mod.rs no longer makes this import: remove it',
      'ALLOWED_UPWARD_IMPORTS["peer -> top"]: src/peer.rs no longer makes this import: remove it',
      "ALLOWED_CYCLE_MEMBERS: `other` is in no cycle now: remove it",
    ],
  );
  assert.deepEqual(
    problems({ ...allowed, layers: [{ modules: ["top", "gone"] }, { modules: ["low", "peer"] }] }),
    [
      "MODULE_LAYERS lists `gone`, which is not a module: remove it",
      "`other` has no layer: add it to MODULE_LAYERS",
    ],
  );
});
