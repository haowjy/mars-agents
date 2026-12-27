import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { posix as path, resolve } from "node:path";

/** Every `*.spec.json` git tracks or would track under `root`, by name. */
export function discoverSpecs(root) {
  return execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.spec.json"],
    { cwd: root, encoding: "utf8" },
  )
    .split("\0")
    .filter((file) => file && existsSync(resolve(root, file)))
    .map((manifestPath) => {
      const manifest = JSON.parse(readFileSync(resolve(root, manifestPath), "utf8"));
      return {
        ...manifest,
        manifestPath,
        specPath: path.join(path.dirname(manifestPath), manifest.spec),
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}
