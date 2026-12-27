#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { discoverSpecs } from "./lib/spec-manifests.mjs";
import { computeSpecFingerprints, runSpecChecks } from "./lib/specs.mjs";

const args = process.argv.slice(2);
const name = args.find((arg) => !arg.startsWith("-"));
const root = process.cwd();

function fail(...lines) {
  for (const line of lines) console.error(`spec:approve: ${line}`);
  process.exit(1);
}

const specs = discoverSpecs(root);
const spec = specs.find((candidate) => candidate.name === name);
if (!spec) {
  fail(
    name
      ? `no spec named ${name}`
      : "usage: node tools/ci/spec-approve.mjs <spec-name> [--no-verify]",
    `specs: ${specs.map((candidate) => candidate.name).join(", ") || "(none)"}`,
  );
}

const { errors, ...approval } = computeSpecFingerprints(spec, root);
if (errors.length > 0) fail(...errors);

try {
  const { durationMs, verified } = runSpecChecks(spec, {
    root,
    verify: !args.includes("--no-verify"),
  });
  const file = resolve(root, spec.manifestPath);
  const manifest = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, `${JSON.stringify({ ...manifest, approval }, null, 2)}\n`);
  console.log(
    `spec:approve: approved ${name} in ${spec.manifestPath} (simulation, mutants${verified ? ", Apalache" : ""}; ${durationMs}ms)`,
  );
} catch (error) {
  fail(error.message);
}
