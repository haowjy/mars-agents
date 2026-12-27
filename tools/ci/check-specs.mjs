#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { discoverSpecs } from "./lib/spec-manifests.mjs";
import { computeSpecFingerprints, runSpecChecks } from "./lib/specs.mjs";

const runAll = process.argv.includes("--all");
const root = process.cwd();

const git = (...args) =>
  execFileSync("git", args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });

/** Files changed on this branch or in the working tree; undefined when `origin/main` isn't here. */
function changedFiles() {
  try {
    const base = git("merge-base", "HEAD", "origin/main").trim();
    const listed =
      git("diff", "--name-only", "-z", base) +
      git("ls-files", "-z", "--others", "--exclude-standard");
    return new Set(listed.split("\0").filter(Boolean));
  } catch {
    return undefined;
  }
}

/** What `files` changed since the manifest's last commit, which recorded the approval. */
function diffSinceApproval(manifestPath, files) {
  try {
    const commit = git("log", "-1", "--format=%H", "--", manifestPath).trim();
    if (!commit) return;
    const diff = git("diff", commit, "--", ...files).trimEnd();
    if (!diff) return;
    const lines = diff.split("\n");
    const cut = lines.length > 80 ? [`... (${lines.length - 80} more lines)`] : [];
    return { commit, lines: [...lines.slice(0, 80), ...cut] };
  } catch {
    // The approving commit is outside a shallow clone.
  }
}

function report(spec, lines) {
  process.exitCode = 1;
  console.error(`check:specs: FAIL ${spec.name} (${spec.manifestPath})`);
  for (const line of lines) console.error(`  ${line}`);
}

const specs = discoverSpecs(root);
if (specs.length === 0) console.log("check:specs: no *.spec.json files found.");
const changed = specs.length > 0 ? changedFiles() : undefined;

for (const spec of specs) {
  const approve = `node tools/ci/spec-approve.mjs ${spec.name}`;
  const current = computeSpecFingerprints(spec, root);
  if (current.errors.length > 0) {
    report(spec, [...current.errors, `Fix the code or ${spec.manifestPath}, then run: ${approve}`]);
    continue;
  }

  if (!spec.approval) {
    report(spec, [`never approved: run ${approve}`]);
    continue;
  }
  const { approval } = spec;
  const recorded = approval.symbols ?? {};
  const drifted = [...new Set([...Object.keys(recorded), ...Object.keys(current.symbols)])]
    .filter((key) => recorded[key] !== current.symbols[key])
    .sort();
  const codeDrifted = approval.fingerprint !== current.fingerprint;
  const specDrifted = approval.specFingerprint !== current.specFingerprint;
  if (codeDrifted || specDrifted) {
    const lines = [];
    if (codeDrifted) {
      lines.push("code changed since the approval:");
      for (const key of drifted) lines.push(`  - ${key}`);
      const files = [...new Set(drifted.map((key) => key.split("#")[0]))];
      const since = files.length > 0 && diffSinceApproval(spec.manifestPath, files);
      if (since)
        lines.push(`diff since ${since.commit}:`, ...since.lines.map((line) => `  ${line}`));
    }
    if (specDrifted) lines.push(`spec changed since the approval: ${spec.specPath}`);
    report(spec, [...lines, `Check that the spec still describes the code, then run: ${approve}`]);
    continue;
  }

  const touched =
    runAll ||
    changed === undefined ||
    [spec.specPath, spec.manifestPath, ...spec.targets.map(({ file }) => file)].some((file) =>
      changed.has(file),
    );
  if (!touched) {
    console.log(`check:specs: ok ${spec.name} (fingerprints)`);
    continue;
  }
  try {
    const { durationMs } = runSpecChecks(spec, { root });
    console.log(
      `check:specs: ok ${spec.name} (fingerprints, simulation, mutants; ${durationMs}ms)`,
    );
  } catch (error) {
    report(spec, error.message.split("\n"));
  }
}
