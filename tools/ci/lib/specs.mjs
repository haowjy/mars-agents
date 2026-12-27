import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { resolve } from "node:path";
import { extractSymbols } from "./rust-symbols.mjs";

// npx fetches it on first use, so a checkout without specs installs nothing.
const QUINT = "@informalsystems/quint@0.35.1";

const sha256 = (text) => createHash("sha256").update(text, "utf8").digest("hex");

/** A Quint spec's text without comments and layout. */
export function normalizeQuintSpec(text) {
  return text
    .replace(/"(?:[^"\\]|\\[\s\S])*"|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (found) =>
      found[0] === '"' ? found : " ",
    )
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * Fingerprints of the Rust items a spec's `targets` name (`item` or `Type::method`) and of the
 * spec itself. `errors` lists what a target or `spec` names that isn't there.
 */
export function computeSpecFingerprints(spec, root) {
  const errors = [];
  const symbols = {};
  const read = (file) => {
    const full = resolve(root, file);
    return existsSync(full) ? readFileSync(full, "utf8") : undefined;
  };

  for (const { file, symbols: names } of spec.targets) {
    const source = read(file);
    if (source === undefined) {
      errors.push(`missing target file: ${file}`);
      continue;
    }
    const found = extractSymbols(source);
    for (const name of names) {
      if (found.has(name)) symbols[`${file}#${name}`] = sha256(found.get(name));
      else errors.push(`missing target symbol: ${file}#${name}`);
    }
  }

  const specSource = read(spec.specPath);
  if (specSource === undefined) errors.push(`missing spec file: ${spec.specPath}`);

  const combined = Object.keys(symbols)
    .sort()
    .map((key) => `${key}=${symbols[key]}`)
    .join("\n");
  return {
    errors,
    symbols,
    fingerprint: sha256(combined),
    specFingerprint: specSource === undefined ? undefined : sha256(normalizeQuintSpec(specSource)),
  };
}

function runQuint(args, root, { mustViolate = false } = {}) {
  try {
    execFileSync("npx", ["--yes", QUINT, ...args], {
      cwd: root,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      shell: process.platform === "win32",
    });
  } catch (error) {
    const output = `${error.stdout ?? ""}${error.stderr ?? ""}`;
    // A mutant must fail by violating the invariant; a type error also exits non-zero.
    if (mustViolate && /Invariant violated/i.test(output)) return;
    throw new Error(`quint ${args.join(" ")} failed:\n${output || error.message}`);
  }
  if (mustViolate) {
    throw new Error(`quint ${args.join(" ")} passed, but this mutant must violate the invariant`);
  }
}

/**
 * Typechecks and simulates a spec and checks that each mutant breaks its invariant. `verify`
 * also model-checks it with Apalache, which needs Java, when the manifest sets `verify.maxSteps`.
 */
export function runSpecChecks(spec, { root, verify = false }) {
  const started = Date.now();
  const simulation = { maxSamples: 10000, maxSteps: 15, ...spec.simulation };
  const simulate = (over) => [
    "run",
    `--main=${over.main}`,
    `--invariant=${over.invariant ?? spec.invariant}`,
    `--max-samples=${over.maxSamples ?? simulation.maxSamples}`,
    `--max-steps=${over.maxSteps ?? simulation.maxSteps}`,
    "--verbosity=1",
    spec.specPath,
  ];

  runQuint(["typecheck", spec.specPath], root);
  runQuint(simulate({ main: spec.main }), root);
  for (const mutant of spec.mutants ?? []) runQuint(simulate(mutant), root, { mustViolate: true });

  const verified = verify && spec.verify?.maxSteps !== undefined;
  if (verified) {
    try {
      runQuint(
        [
          "verify",
          `--main=${spec.main}`,
          `--invariant=${spec.invariant}`,
          `--max-steps=${spec.verify.maxSteps}`,
          "--verbosity=1",
          spec.specPath,
        ],
        root,
      );
    } finally {
      rmSync(resolve(root, "_apalache-out"), { recursive: true, force: true });
    }
  }
  return { durationMs: Date.now() - started, verified };
}
