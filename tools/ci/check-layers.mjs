#!/usr/bin/env node
import { existsSync, readFileSync } from "node:fs";
import { posix as path, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as rules from "./layers.mjs";
import { readPaths, runtimeTokens } from "./lib/rust-symbols.mjs";

/** Packages a `Cargo.toml` depends on, renames undone, with the kind of table each is in. */
export function readDependencies(manifest) {
  const found = [];
  let kind;
  let inOwnTable = false;
  for (const line of manifest.split(/\r?\n/)) {
    const table = /^\s*\[+\s*(.+?)\s*\]+\s*(?:#.*)?$/.exec(line);
    if (table) {
      const match = /(?:^|\.)((?:dev-|build-)?dependencies)(?:\.["']?([\w-]+)["']?)?$/.exec(
        table[1],
      );
      kind = match?.[1];
      inOwnTable = match?.[2] !== undefined;
      if (inOwnTable) found.push({ name: match[2], kind });
      continue;
    }
    if (!kind) continue;
    const renamed = /(?:^|[{,\s.])package\s*=\s*["']([\w-]+)["']/.exec(line)?.[1];
    if (inOwnTable) {
      if (renamed) found.at(-1).name = renamed;
      continue;
    }
    const key = /^\s*["']?([\w-]+)["']?\s*[.=]/.exec(line)?.[1];
    if (key) found.push({ name: renamed ?? key, kind });
  }
  return found;
}

export function checkCrates(root, crateRules) {
  const problems = [];
  for (const { crate, manifest, never, neverShipped } of crateRules) {
    for (const { name, kind } of readDependencies(readFileSync(resolve(root, manifest), "utf8"))) {
      if (never.includes(name) || (kind !== "dev-dependencies" && neverShipped.includes(name))) {
        problems.push(`${manifest}: ${crate} must not depend on ${name} ([${kind}])`);
      }
    }
  }
  return problems;
}

/** Every file a non-test build of the crate at `rootFile` compiles, with its module and paths. */
export function readCrate(root, rootFile) {
  const files = [];
  function visit(file, dir, module) {
    const source = readFileSync(resolve(root, file), "utf8");
    const { paths, mods } = readPaths(runtimeTokens(source));
    const lineOf = (start) => source.slice(0, start).split("\n").length;
    files.push({
      file,
      module,
      paths: paths.map(({ segments, scope, start }) => ({
        segments: absolute(segments, [...module, ...scope]),
        line: () => lineOf(start),
      })),
    });
    for (const { name, scope } of mods) {
      const base = path.join(dir, ...scope, name);
      const target = [`${base}.rs`, `${base}/mod.rs`].find((f) => existsSync(resolve(root, f)));
      if (!target) throw new Error(`${file}: no file for \`mod ${name}\``);
      visit(target, base, [...module, ...scope, name]);
    }
  }
  visit(rootFile, path.dirname(rootFile), []);
  return files;
}

/** `segments` from the crate root when they start at `self` or `super`, else as written. */
function absolute(segments, module) {
  if (segments[0] !== "self" && segments[0] !== "super") return segments;
  const from = [...module];
  let i = 0;
  for (; segments[i] === "self" || segments[i] === "super"; i++)
    if (segments[i] === "super") from.pop();
  return ["crate", ...from, ...segments.slice(i)];
}

export function checkPurity(root, purityRules) {
  const problems = [];
  for (const { crate, root: rootFile, forbidden, except } of purityRules) {
    for (const { file, paths } of readCrate(root, rootFile)) {
      for (const { segments, line } of paths) {
        const written = `${segments.join("::")}::`;
        const under = (prefix) => written.startsWith(`${prefix}::`);
        const hit = forbidden.find(under);
        if (hit && !except.some(under)) {
          problems.push(
            `${file}:${line()}: ${crate} must not use ${hit} outside tests (${segments.join("::")})`,
          );
        }
      }
    }
  }
  return problems;
}

/** Top-level modules of a crate, and for each `"from -> to"` the files that import it. */
export function readModuleGraph(root, rootFile) {
  const modules = new Set();
  const edges = new Map();
  const files = readCrate(root, rootFile);
  for (const { module } of files) if (module.length > 0) modules.add(module[0]);
  for (const { file, module, paths } of files) {
    for (const { segments, line } of paths) {
      const [head, to] = segments;
      if (head !== "crate" || !modules.has(to) || module.length === 0 || to === module[0]) continue;
      const key = `${module[0]} -> ${to}`;
      if (!edges.has(key)) edges.set(key, { from: module[0], to, files: new Map() });
      const importers = edges.get(key).files;
      if (!importers.has(file)) importers.set(file, line());
    }
  }
  return { modules, edges };
}

/** Groups of nodes that reach each other. `next` maps a node to a set of nodes. */
function cycles(next) {
  const reach = new Map();
  for (const node of next.keys()) {
    const seen = new Set();
    const queue = [node];
    while (queue.length > 0) {
      for (const to of next.get(queue.pop()) ?? []) {
        if (!seen.has(to)) {
          seen.add(to);
          queue.push(to);
        }
      }
    }
    reach.set(node, seen);
  }
  const grouped = new Set();
  const found = [];
  for (const node of [...next.keys()].sort()) {
    if (grouped.has(node) || !reach.get(node).has(node)) continue;
    const group = [...reach.get(node)].filter((other) => reach.get(other)?.has(node)).sort();
    for (const member of group) grouped.add(member);
    found.push(group);
  }
  return found;
}

export function checkModules({ modules, edges }, { layers, allowedUpward, allowedCycles }) {
  const problems = [];
  const layerOf = new Map();
  layers.forEach(({ modules: listed }, index) => {
    for (const module of listed) {
      if (layerOf.has(module)) problems.push(`MODULE_LAYERS lists \`${module}\` twice`);
      if (!modules.has(module))
        problems.push(`MODULE_LAYERS lists \`${module}\`, which is not a module: remove it`);
      layerOf.set(module, layers.length - 1 - index);
    }
  });
  for (const module of modules) {
    if (!layerOf.has(module)) problems.push(`\`${module}\` has no layer: add it to MODULE_LAYERS`);
  }

  const label = (module) => `${module} (L${layerOf.get(module)})`;
  const upward = new Map();
  const sameLayer = new Map();
  for (const [key, { from, to, files }] of edges) {
    const rise = layerOf.get(to) - layerOf.get(from);
    if (rise > 0) {
      upward.set(key, files);
      for (const [file, line] of files) {
        if (!allowedUpward[key]?.includes(file))
          problems.push(`${file}:${line}: upward import: ${label(from)} -> ${label(to)}`);
      }
    } else if (rise === 0) {
      if (!sameLayer.has(from)) sameLayer.set(from, new Set());
      sameLayer.get(from).add(to);
    }
  }
  for (const [key, files] of Object.entries(allowedUpward)) {
    if (files.length === 0) problems.push(`ALLOWED_UPWARD_IMPORTS["${key}"] is empty: remove it`);
    for (const file of files) {
      if (!upward.get(key)?.has(file)) {
        problems.push(
          `ALLOWED_UPWARD_IMPORTS["${key}"]: ${file} no longer makes this import: remove it`,
        );
      }
    }
  }

  const found = cycles(sameLayer);
  for (const group of found) {
    const added = group.filter((module) => !allowedCycles.includes(module));
    if (added.length > 0)
      problems.push(`module cycle ${group.join(" <-> ")}: new here: ${added.join(", ")}`);
  }
  const live = new Set(found.flat());
  for (const module of allowedCycles) {
    if (!live.has(module))
      problems.push(`ALLOWED_CYCLE_MEMBERS: \`${module}\` is in no cycle now: remove it`);
  }
  return { problems, upward, cycles: found };
}

function main() {
  const root = fileURLToPath(new URL("../../", import.meta.url));
  const graph = readModuleGraph(root, rules.MODULE_ROOT);
  const modules = checkModules(graph, {
    layers: rules.MODULE_LAYERS,
    allowedUpward: rules.ALLOWED_UPWARD_IMPORTS,
    allowedCycles: rules.ALLOWED_CYCLE_MEMBERS,
  });
  const problems = [
    ...checkCrates(root, rules.CRATE_RULES),
    ...checkPurity(root, rules.PURITY_RULES),
    ...modules.problems,
  ];
  if (problems.length > 0) {
    for (const problem of problems) console.error(`check-layers: ${problem}`);
    console.error(
      `check-layers: ${problems.length} problem(s). The rules are in tools/ci/layers.mjs.`,
    );
    process.exitCode = 1;
    return;
  }
  const files = [...modules.upward.values()].reduce((sum, importers) => sum + importers.size, 0);
  console.log(
    `check-layers: ok: ${graph.modules.size} modules in ${rules.MODULE_LAYERS.length} layers, ${graph.edges.size} imports between them; ` +
      `ratchet: ${modules.upward.size} upward imports in ${files} files, ${modules.cycles.flat().length} modules in ${modules.cycles.length} same-layer cycles`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
