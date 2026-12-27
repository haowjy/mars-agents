import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

// A git hook exports GIT_DIR, which would point the commands below at this checkout.
const env = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
);

/** A git repository in a temporary folder that goes when test `t` ends. */
export function tempRepo(t, files) {
  const root = mkdtempSync(path.join(tmpdir(), "mars-ci-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd: root, env, encoding: "utf8" });
  const write = (contents) => {
    for (const [name, text] of Object.entries(contents)) {
      mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
      writeFileSync(path.join(root, name), text);
    }
  };
  const commit = () => {
    git("add", "-A");
    git(
      "-c",
      "user.name=t",
      "-c",
      "user.email=t@t",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-qm",
      "c",
      "--no-verify",
    );
    return git("rev-parse", "HEAD").trim();
  };
  const run = (script, args = [], extra = {}) => {
    const file = fileURLToPath(new URL(`../${script}`, import.meta.url));
    const { status, stdout, stderr } = spawnSync(process.execPath, [file, ...args], {
      cwd: root,
      env: { ...env, ...extra },
      encoding: "utf8",
    });
    return { status, output: stdout + stderr };
  };
  git("init", "-q");
  write(files);
  return { root, git, write, commit, run };
}
