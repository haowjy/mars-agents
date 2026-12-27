#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { posix as path, resolve } from "node:path";
import { codeWords, definableNames, extractSymbols } from "./lib/rust-symbols.mjs";

const root = process.cwd();
const git = (args, options) =>
  execFileSync("git", args, {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 128 * 1024 * 1024,
    ...options,
  });
const gitPaths = (...args) => git(args).split("\0").filter(Boolean);
const read = (file) => readFileSync(resolve(root, file), "utf8").replace(/\r\n/g, "\n");

// Package inputs for tests, and folders a sync writes: their Markdown isn't about this repo.
const EXCLUDED = /(?:^|\/)(?:fixtures|vendor|\.(?:claude|codex|opencode|pi|agy|mars))\//;
const isGuide = (file) =>
  file.endsWith(".md") &&
  (file.split("/").includes(".context") || path.basename(file) === "AGENTS.md");
const isSource = (file) =>
  /\.(?:rs|[cm]?[jt]s|py|sh|ps1|toml|ya?ml)$/.test(file) && !EXCLUDED.test(file);

const codeSpan = /(?<![`\\])(`+)(?!`)(.+?)(?<!`)\1(?!`)/g;
const link =
  /(?<!\\)\[[^\]]*\]\(\s*(?:<(.*?)>|((?:[^\s()]|\([^\s()]*\))+))(?:\s+["'][^"']*["'])?\s*\)/g;
const definition = /^ {0,3}\[[^\]\n]+\]:\s*(?:<(.*?)>|(\S+))/gm;
const blank = (text) => text.replace(/[^\n]/g, " ");

/** `text` with fenced code and HTML comments blanked, line numbers kept. */
function prose(text) {
  let fence;
  return text
    .split("\n")
    .map((line) => {
      const marker = /^\s*(?:>\s*)*(`{3,}|~{3,})(.*)$/.exec(line);
      if (fence) {
        if (marker?.[1].startsWith(fence) && !marker[2].trim()) fence = undefined;
        return "";
      }
      if (marker && !(marker[1][0] === "`" && marker[2].includes("`"))) {
        fence = marker[1];
        return "";
      }
      return line;
    })
    .join("\n")
    .replace(/<!--[\s\S]*?-->/g, blank);
}

function* localLinks(file, text) {
  const body = text.replace(codeSpan, blank);
  for (const match of [
    ...body.matchAll(definition),
    ...body.replace(definition, blank).matchAll(link),
  ]) {
    const value = match[1] ?? match[2];
    if (/^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(value)) continue;
    const [name, fragment] = value.split("#", 2);
    try {
      const target = decodeURIComponent(name.split("?")[0]);
      yield {
        index: match.index,
        value,
        file: target ? path.join(target.startsWith("/") ? "." : path.dirname(file), target) : file,
        fragment: fragment && decodeURIComponent(fragment),
      };
    } catch (error) {
      if (!(error instanceof URIError)) throw error;
      yield { index: match.index, value };
    }
  }
}

/** Heading anchors as GitHub makes them, and explicit HTML ids. */
function anchorIds(text) {
  const ids = new Set();
  for (const [, atx, setext] of text.matchAll(
    /^ {0,3}#{1,6} +(.+)$|^([^\s#][^\n]*)\n {0,3}(?:=+|-+) *$/gm,
  )) {
    const base = (atx ?? setext)
      .replace(link, (match) => match.slice(1, match.indexOf("]")))
      // `<name>` in a code span is text; elsewhere it is a tag.
      .replace(/(`+)(?!`).*?(?<!`)\1(?!`)|<[^>]+>/g, (found) => (found[0] === "`" ? found : ""))
      .replace(/ +#+ *$/, "")
      .trim()
      .toLowerCase()
      .replace(/[^\p{L}\p{N}_\s-]/gu, "")
      .replace(/\s/g, "-");
    let id = base;
    for (let n = 1; ids.has(id); n++) id = `${base}-${n}`;
    ids.add(id);
  }
  for (const [, id] of text.matchAll(/<[a-z]+\b[^>]*\b(?:id|name)=["']([^"']+)["']/gi)) ids.add(id);
  return ids;
}

/** The files and folders of one commit, and how a path written in a guide finds one of them. */
function snapshot(files) {
  const paths = new Set(files);
  for (const file of files) {
    for (let dir = path.dirname(file); !paths.has(dir); dir = path.dirname(dir)) paths.add(dir);
  }
  const has = (name) => paths.has(name.replace(/\/$/, ""));
  return {
    has,
    find(guide, value) {
      if (/^[/~]/.test(value)) return;
      let crate = path.dirname(guide);
      while (crate !== "." && !paths.has(path.join(crate, "Cargo.toml")))
        crate = path.dirname(crate);
      return [path.dirname(guide), crate, "."].map((base) => path.join(base, value)).find(has);
    },
  };
}

/** The Rust names a code span refers to: `name()`, `snake_case`, `CamelCase` or `a::path`. */
function rustNames(value) {
  if (!/^[A-Za-z_]\w*(?:::[A-Za-z_]\w*)*(?:\(\))?$/.test(value)) return;
  const names = value.replace(/\(\)$/, "").split("::");
  const isName =
    names.length > 1 ||
    value.endsWith("()") ||
    /[a-z\d]_[a-z\d]|[A-Z]\w*[a-z]|[a-z]\w*[A-Z]|[A-Z]_[A-Z]/.test(value);
  return isName ? names : undefined;
}

/** The commit to compare with, or undefined when this clone doesn't hold it. */
function baseCommit() {
  const at = process.argv.indexOf("--base");
  if (at !== -1) {
    if (!process.argv[at + 1]) throw new Error("--base needs a ref");
    return git(["merge-base", "HEAD", process.argv[at + 1]]).trim();
  }
  try {
    return git(["merge-base", "HEAD", "origin/main"], {
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    console.log(
      "check-context: no merge base with origin/main here: skipping references to removed code",
    );
  }
}

let problems = 0;
const files = gitPaths("ls-files", "-z").filter((file) => existsSync(resolve(root, file)));
const now = snapshot(files);
const pages = files
  .filter((file) => file.endsWith(".md") && !EXCLUDED.test(file))
  .map((file) => {
    const raw = read(file);
    return { file, raw, text: prose(raw) };
  });

/** `index` is where the problem starts in `text`, the page's raw text or its prose. */
function report(file, text, index, message) {
  problems++;
  console.error(`${file}:${text.slice(0, index).split("\n").length}: ${message}`);
}

const anchors = new Map();
for (const page of pages) {
  for (const { index } of page.raw.matchAll(/^(?:<<<<<<< |>>>>>>> )/gm))
    report(page.file, page.raw, index, "merge conflict marker");
  for (const { index, value, file, fragment } of localLinks(page.file, page.text)) {
    if (!file) report(page.file, page.text, index, `invalid link: ${value}`);
    else if (!now.has(file)) report(page.file, page.text, index, `broken link: ${value}`);
    else if (fragment && file.endsWith(".md")) {
      if (!anchors.has(file)) anchors.set(file, anchorIds(prose(read(file))));
      if (!anchors.get(file).has(fragment))
        report(page.file, page.text, index, `missing heading: ${value}`);
    }
  }
}

function checkRemoved(base) {
  const before = snapshot(gitPaths("ls-tree", "-rz", "--name-only", base));
  // Without rename detection the old path of a moved file is listed too.
  const changed = gitPaths("diff", "--name-only", "--no-renames", "-z", base, "--", "*.rs").filter(
    (file) => before.has(file) && isSource(file),
  );
  const oldNames = new Set();
  const oldSymbols = new Set();
  for (const file of changed) {
    const source = git(["show", `${base}:${file}`]);
    for (const name of definableNames(source)) oldNames.add(name);
    for (const symbol of extractSymbols(source).keys()) oldSymbols.add(symbol);
  }

  const mentions = [];
  for (const page of pages.filter(({ file }) => isGuide(file))) {
    for (const match of page.text.matchAll(codeSpan)) {
      const value = match[2].trim();
      const previous = before.find(page.file, value);
      if (previous && !now.find(page.file, value)) {
        report(
          page.file,
          page.text,
          match.index,
          `reference to removed path: ${value}${value === previous ? "" : ` (was ${previous})`}`,
        );
      }
      const names = rustNames(value);
      if (!names) continue;
      const member = names.length > 1 ? names.slice(-2).join("::") : undefined;
      mentions.push({
        page,
        index: match.index,
        value,
        words: names.filter((name) => oldNames.has(name)),
        symbol: oldSymbols.has(member) ? member : undefined,
      });
    }
  }
  const candidates = mentions.filter(({ words, symbol }) => words.length > 0 || symbol);
  if (candidates.length === 0) return;

  const words = new Set();
  const symbols = new Set();
  for (const file of files.filter(isSource)) {
    const source = read(file);
    if (file.endsWith(".rs")) {
      for (const word of codeWords(source)) words.add(word);
      for (const symbol of extractSymbols(source).keys()) symbols.add(symbol);
    } else for (const [word] of source.matchAll(/\w+/g)) words.add(word);
  }
  for (const { page, index, value, words: used, symbol } of candidates) {
    if (used.some((word) => !words.has(word)) || (symbol && !symbols.has(symbol))) {
      report(page.file, page.text, index, `reference to removed Rust name: ${value}`);
    }
  }
}

const base = baseCommit();
if (base) checkRemoved(base);

if (problems > 0) {
  console.error(`check-context: ${problems} problem(s)`);
  process.exitCode = 1;
} else
  console.log(
    `check-context: ok: ${pages.length} pages${base ? `, compared with ${base.slice(0, 12)}` : ""}`,
  );
