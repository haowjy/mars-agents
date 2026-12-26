/**
 * A Rust tokenizer and the readings the checks in `tools/ci/` take from it. It parses item
 * boundaries only, so it never needs to follow new expression syntax.
 */

const IDENT = /[\p{XID_Start}_]\p{XID_Continue}*/uy;
const RAW_IDENT = /r#[\p{XID_Start}_]\p{XID_Continue}*/uy;
const RAW_STRING = /[bc]?r(#*)"/y;
const STRING = /[bc]?"(?:[^"\\]|\\[\s\S])*"/y;
// A quote opens a char literal only when an escape, or exactly one character and a quote, follow.
const CHAR = /b?'(?:\\(?:u\{[^}]*\}|x[\da-fA-F]{2}|[\s\S])|[^\\'])'/uy;
const LIFETIME = /'(?:r#)?[\p{XID_Start}_]\p{XID_Continue}*/uy;
const NUMBER =
  /0[xob][\da-fA-F_]+\w*|\d[\d_]*(?:\.(?![.\p{XID_Start}_])[\d_]*)?(?:[eE][+-]?[\d_]+)?\w*/uy;
// Only operators whose parts could also be valid apart (`a && b`, `a & &b`), or that readers match.
const OPERATOR = /::|->|=>|&&|\|\||\.\.[.=]?/y;
const SPACE = /\s+/y;

const CLOSER = { "(": ")", "[": "]", "{": "}" };

/** Tokens of `source` in order, without whitespace and comments. */
export function tokenize(source) {
  const tokens = [];
  let at = 0;
  const match = (pattern) => {
    pattern.lastIndex = at;
    return pattern.exec(source);
  };
  const push = (kind, end) => {
    if (end === -1) throw new SyntaxError(`unterminated ${kind} at offset ${at}`);
    tokens.push({ kind, text: source.slice(at, end), start: at });
    at = end;
  };
  if (source.startsWith("#!") && !/^#!\s*\[/.test(source))
    at = source.indexOf("\n") + 1 || source.length;

  while (at < source.length) {
    const space = match(SPACE);
    if (space) {
      at += space[0].length;
      continue;
    }
    if (source.startsWith("//", at)) {
      const end = source.indexOf("\n", at);
      at = end === -1 ? source.length : end;
      continue;
    }
    if (source.startsWith("/*", at)) {
      at = blockCommentEnd(source, at);
      continue;
    }
    const raw = match(RAW_STRING);
    if (raw) {
      const close = `"${raw[1]}`;
      const end = source.indexOf(close, at + raw[0].length);
      push("string", end === -1 ? -1 : end + close.length);
      continue;
    }
    let found;
    if ((found = match(STRING))) push("string", at + found[0].length);
    else if ((found = match(CHAR))) push("char", at + found[0].length);
    else if ((found = match(LIFETIME))) push("lifetime", at + found[0].length);
    else if ((found = match(RAW_IDENT) ?? match(IDENT))) push("ident", at + found[0].length);
    else if ((found = match(NUMBER))) push("number", at + found[0].length);
    else if (source[at] === '"') push("string", -1);
    else if ((found = match(OPERATOR))) push("punct", at + found[0].length);
    else push("punct", at + String.fromCodePoint(source.codePointAt(at)).length);
  }
  return tokens;
}

function blockCommentEnd(source, start) {
  const edge = /\/\*|\*\//g;
  edge.lastIndex = start;
  let depth = 0;
  for (let found = edge.exec(source); found; found = edge.exec(source)) {
    depth += found[0] === "/*" ? 1 : -1;
    if (depth === 0) return edge.lastIndex;
  }
  throw new SyntaxError(`unterminated block comment at offset ${start}`);
}

const is = (token, text) => token?.text === text && token.kind !== "string";

/** Index just past the bracket group opening at `open`. */
function groupEnd(tokens, open) {
  let depth = 0;
  for (let i = open; i < tokens.length; i++) {
    if (tokens[i].kind !== "punct") continue;
    if (tokens[i].text in CLOSER) depth++;
    else if (")]}".includes(tokens[i].text) && --depth === 0) return i + 1;
  }
  throw new SyntaxError(`unclosed ${tokens[open].text} at offset ${tokens[open].start}`);
}

/** Index just past the `<...>` opening at `open`, or `open` when there is none. */
function anglesEnd(tokens, open) {
  if (!is(tokens[open], "<")) return open;
  let depth = 0;
  for (let i = open; i < tokens.length; i++) {
    if (is(tokens[i], "<")) depth++;
    else if (is(tokens[i], ">") && --depth === 0) return i + 1;
    else if (tokens[i].kind === "punct" && tokens[i].text in CLOSER) i = groupEnd(tokens, i) - 1;
  }
  throw new SyntaxError(`unclosed < at offset ${tokens[open].start}`);
}

const BLOCK_ITEMS = new Set([
  "fn",
  "mod",
  "impl",
  "struct",
  "enum",
  "union",
  "trait",
  "macro_rules",
  "extern",
]);
const LINE_ITEMS = new Set(["use", "const", "static", "type", "let"]);
const QUALIFIERS = new Set(["default", "async", "unsafe", "safe", "auto", "const", "extern"]);

/**
 * The attributed thing starting at `start`: an item, statement, field, variant or arm.
 * `keyword` is undefined for all but items and `let`; `at` is the keyword's index.
 */
function readItem(tokens, start) {
  let i = start;
  const attributes = [];
  while (is(tokens[i], "#") && is(tokens[i + 1], "[")) {
    const end = groupEnd(tokens, i + 1);
    attributes.push(tokens.slice(i + 2, end - 1));
    i = end;
  }
  if (is(tokens[i], "pub")) {
    i++;
    if (is(tokens[i], "(")) i = groupEnd(tokens, i);
  }
  let at = i;
  for (let j = i; QUALIFIERS.has(tokens[j]?.text) || tokens[j]?.kind === "string"; j++) {
    const next = tokens[j + 1]?.text;
    if (QUALIFIERS.has(next) || BLOCK_ITEMS.has(next) || tokens[j + 1]?.kind === "string")
      at = j + 1;
  }
  let keyword = tokens[at]?.kind === "ident" ? tokens[at].text : undefined;
  if (keyword === "union" && tokens[at + 1]?.kind !== "ident") keyword = undefined;
  if (tokens[at]?.kind === "string") keyword = "extern";
  if (!BLOCK_ITEMS.has(keyword) && !LINE_ITEMS.has(keyword)) keyword = undefined;

  let end = i;
  while (end < tokens.length) {
    const { kind, text } = tokens[end];
    if (kind !== "punct") end++;
    else if (text in CLOSER) {
      end = groupEnd(tokens, end);
      if (text === "{" && BLOCK_ITEMS.has(keyword)) break;
      // A block-like statement or arm without a keyword ends here; `x {}.y()` and `a {},` go on.
      if (text === "{" && !keyword && !/^(?:[.,;?]|else|as)$/.test(tokens[end]?.text)) break;
    } else if (text === ";") {
      end++;
      break;
    } else if (")]}".includes(text)) break;
    else if (text === "," && !keyword) {
      end++;
      break;
    } else if (
      text === "<" &&
      !keyword &&
      tokens[end - 1]?.kind === "ident" &&
      /^\p{Lu}/u.test(tokens[end - 1].text)
    ) {
      end = anglesEnd(tokens, end);
    } else end++;
  }
  return { attributes, keyword, at, end: Math.max(end, i, start + 1) };
}

/** Whether a `cfg` predicate can equal `wanted` in a build without `test`. */
function cfgCanBe(tokens, wanted) {
  const [head, open] = tokens;
  if (tokens.length === 1) return head.text === "test" ? !wanted : true;
  if (!is(open, "(")) return true;
  const parts = [[]];
  for (let i = 2; i < tokens.length - 1; i++) {
    if (is(tokens[i], ",")) parts.push([]);
    else {
      const end = is(tokens[i], "(") ? groupEnd(tokens, i) : i + 1;
      parts.at(-1).push(...tokens.slice(i, end));
      i = end - 1;
    }
  }
  const terms = parts.filter((part) => part.length > 0);
  if (head.text === "not") return cfgCanBe(terms[0], !wanted);
  const every = (head.text === "all") === wanted;
  return terms[every ? "every" : "some"]((term) => cfgCanBe(term, wanted));
}

const isTestOnly = (attribute) =>
  (attribute.length === 1 && is(attribute[0], "test")) ||
  (is(attribute[0], "cfg") && !cfgCanBe(attribute.slice(2, -1), true));

/** `tokens` without anything that only a test build compiles. */
function withoutTests(tokens) {
  const kept = [];
  const blocks = [];
  for (let i = 0; i < tokens.length; ) {
    if (is(tokens[i], "#") && is(tokens[i + 1], "!") && is(tokens[i + 2], "[")) {
      const end = groupEnd(tokens, i + 2);
      if (isTestOnly(tokens.slice(i + 3, end - 1))) {
        if (blocks.length === 0) return [];
        const { open, keptStart } = blocks.pop();
        kept.length = keptStart;
        const close = groupEnd(tokens, open);
        kept.push(tokens[close - 1]);
        i = close;
        continue;
      }
    }
    if (is(tokens[i], "#") && is(tokens[i + 1], "[")) {
      const item = readItem(tokens, i);
      if (item.attributes.some(isTestOnly)) {
        i = item.end;
        continue;
      }
    }
    const token = tokens[i++];
    if (token.kind === "punct" && token.text === "{") {
      kept.push(token);
      blocks.push({ open: i - 1, keptStart: kept.length });
    } else {
      if (token.kind === "punct" && token.text === "}" && blocks.length > 0) blocks.pop();
      kept.push(token);
    }
  }
  return kept;
}

/** Tokens a non-test build compiles, without comments and string literals. */
export function runtimeTokens(source) {
  return withoutTests(tokenize(source)).filter((token) => token.kind !== "string");
}

/** Every word in the code and string literals of `source`: comments don't count as a use. */
export function codeWords(source) {
  const words = new Set();
  for (const { kind, text } of tokenize(source)) {
    if (kind === "ident") words.add(text.replace(/^r#/, ""));
    else if (kind === "string") for (const [word] of text.matchAll(/\w+/g)) words.add(word);
  }
  return words;
}

/**
 * Names `source` may define: every identifier but the ones after a `.`, since a method call such
 * as `path.with_extension()` names something of another type.
 */
export function definableNames(source) {
  const tokens = tokenize(source);
  const names = new Set();
  tokens.forEach(({ kind, text }, i) => {
    if (kind === "ident" && !is(tokens[i - 1], ".")) names.add(text.replace(/^r#/, ""));
  });
  return names;
}

/**
 * Paths written in `tokens`, `use` trees expanded, each with the inline modules around it.
 * `mods` lists the out-of-line `mod name;` declarations the same way.
 */
export function readPaths(tokens) {
  const paths = [];
  const mods = [];

  function useTree(i, prefix, scope) {
    const segments = [...prefix];
    for (;;) {
      if (is(tokens[i], "::")) i++;
      if (is(tokens[i], "{")) {
        const end = groupEnd(tokens, i);
        i++;
        while (i < end - 1) {
          i = useTree(i, segments, scope);
          if (is(tokens[i], ",")) i++;
        }
        return end;
      }
      if (is(tokens[i], "$")) {
        if (segments.length > 1) {
          paths.push({
            segments: segments.map((token) => token.text),
            scope,
            start: segments.at(-1).start,
          });
        }
        while (i < tokens.length && !is(tokens[i], ";") && !is(tokens[i], ",") && !is(tokens[i], "}"))
          i = tokens[i].kind === "punct" && tokens[i].text in CLOSER ? groupEnd(tokens, i) : i + 1;
        return i;
      }
      if (tokens[i]?.kind !== "ident" && !is(tokens[i], "*")) {
        throw new SyntaxError(`unreadable use at offset ${tokens[i]?.start}`);
      }
      segments.push(tokens[i]);
      i++;
      if (is(tokens[i], "::")) continue;
      paths.push({
        segments: segments.map((token) => token.text),
        scope,
        start: segments.at(-1).start,
      });
      return is(tokens[i], "as") ? i + 2 : i;
    }
  }

  function walk(start, end, scope) {
    for (let i = start; i < end; ) {
      // `impl Trait + use<'a>` and a macro's `use $path` name nothing to read.
      if (is(tokens[i], "use") && !/^[<$]$/.test(tokens[i + 1]?.text)) {
        i = useTree(i + 1, [], scope);
      } else if (is(tokens[i], "mod") && tokens[i + 1]?.kind === "ident") {
        const name = tokens[i + 1].text.replace(/^r#/, "");
        if (is(tokens[i + 2], "{")) {
          const close = groupEnd(tokens, i + 2);
          walk(i + 3, close - 1, [...scope, name]);
          i = close;
        } else {
          mods.push({ name, scope });
          i += 2;
        }
      } else if (tokens[i].kind === "ident") {
        const segments = [tokens[i].text];
        const at = tokens[i].start;
        while (is(tokens[i + 1], "::") && tokens[i + 2]?.kind === "ident") {
          segments.push(tokens[i + 2].text);
          i += 2;
        }
        if (segments.length > 1) paths.push({ segments, scope, start: at });
        i++;
      } else i++;
    }
  }

  walk(0, tokens.length, []);
  return { paths, mods };
}

const JUMPS = new Set(["return", "break", "continue"]);
const NOT_CALLED = new Set([
  "return",
  "in",
  "if",
  "match",
  "while",
  "break",
  "else",
  "let",
  "mut",
  "ref",
  "as",
  "move",
  "yield",
]);

/**
 * `tokens` as text, with what `cargo fmt` may add or remove settled one way: trailing commas,
 * the `;` after a block's last `return`, `break` or `continue`, and braces around a match arm or
 * closure body that is one expression.
 */
function normalize(tokens) {
  const out = [];

  function group(open, close) {
    const text = tokens[open].text;
    const before = tokens[open - 1];
    const called =
      before !== undefined &&
      ((before.kind === "ident" && !NOT_CALLED.has(before.text)) || /^[)\]>!?]$/.test(before.text));
    const isTuple = text === "(" && !called;
    out.push(text);
    const commas = walk(open + 1, text === "{" ? bodyEnd(open + 1, close) : close);
    if (out.at(-1) === "," && !(isTuple && commas === 1)) out.pop();
    out.push(CLOSER[text]);
  }

  // Returns the commas between `start` and `end` outside any nested group.
  function walk(start, end) {
    let commas = 0;
    for (let i = start; i < end; ) {
      const { kind, text } = tokens[i];
      if (kind === "punct" && text in CLOSER) {
        const after = groupEnd(tokens, i);
        const before = i > 0 && tokens[i - 1].kind === "punct" ? tokens[i - 1].text : "";
        const isArm = before === "=>";
        const isBody = text === "{" && (isArm || before === "|" || before === "||");
        const end = isBody ? bodyEnd(i + 1, after - 1) : after;
        if (isBody && end > i + 1 && !hasStatement(i + 1, end)) {
          walk(i + 1, end);
          if (isArm && !is(tokens[after], ",")) out.push(",");
          i = after;
        } else {
          group(i, after - 1);
          i = isArm && text === "{" && is(tokens[after], ",") ? after + 1 : after;
        }
        continue;
      }
      if (kind === "punct" && text === ",") commas++;
      if (kind === "punct" && text === ">" && out.at(-1) === ",") out.pop();
      // A `\` at a line's end skips the next line's indentation.
      out.push(
        kind === "string" && !/^[bc]?r/.test(text)
          ? text.replace(/\\(?:\r?\n\s*|([\s\S]))/g, (all, escaped) => (escaped ? all : ""))
          : text,
      );
      i++;
    }
    return commas;
  }

  /** `end` of a block's tokens, before the `;` of a last statement that jumps. */
  function bodyEnd(start, end) {
    if (!is(tokens[end - 1], ";")) return end;
    let statement = start;
    for (let i = start; i < end - 1; i++) {
      if (tokens[i].kind !== "punct") continue;
      if (tokens[i].text in CLOSER) {
        const block = tokens[i].text === "{";
        i = groupEnd(tokens, i) - 1;
        if (block && JUMPS.has(tokens[i + 1].text)) statement = i + 1;
      } else if (tokens[i].text === ";") statement = i + 1;
    }
    return JUMPS.has(tokens[statement].text) ? end - 1 : end;
  }

  function hasStatement(start, end) {
    for (let i = start; i < end; i++) {
      if (tokens[i].kind !== "punct") continue;
      if (tokens[i].text === ";") return true;
      if (tokens[i].text in CLOSER) i = groupEnd(tokens, i) - 1;
    }
    return false;
  }

  walk(0, tokens.length);
  return out.join(" ");
}

const NAMED_ITEMS = new Set(["fn", "struct", "enum", "union", "const", "static", "type", "trait"]);

function itemName(tokens, { keyword, at }) {
  if (!NAMED_ITEMS.has(keyword)) return;
  const name = is(tokens[at + 1], "mut") ? tokens[at + 2] : tokens[at + 1];
  return name?.kind === "ident" ? name.text.replace(/^r#/, "") : undefined;
}

/** The type an `impl` header is for: `Foo` in `impl<T> fmt::Display for a::Foo<T> where ...`. */
function implType(tokens, at, open) {
  let name;
  for (let i = anglesEnd(tokens, at + 1); i < open; i++) {
    if (is(tokens[i], "where")) break;
    if (is(tokens[i], "for") && !is(tokens[i + 1], "<")) name = undefined;
    else if (is(tokens[i], "<")) i = anglesEnd(tokens, i) - 1;
    else if (tokens[i].kind === "ident") name = tokens[i].text;
  }
  return name?.replace(/^r#/, "");
}

/**
 * Normalized text of each top-level item and each `Type::member` of an `impl` or `trait`, test
 * code left out. A name declared more than once (per `cfg`, or by several trait impls) holds all
 * its declarations, so a change to any of them shows.
 */
export function extractSymbols(source) {
  const tokens = withoutTests(tokenize(source));
  const symbols = new Map();
  const add = (name, text) =>
    symbols.set(name, symbols.has(name) ? `${symbols.get(name)}\n${text}` : text);

  function items(start, end, visit) {
    for (let i = start; i < end; ) {
      if (is(tokens[i], "#") && is(tokens[i + 1], "!")) {
        i = groupEnd(tokens, i + 2);
        continue;
      }
      const item = readItem(tokens, i);
      visit(item, i);
      i = item.end;
    }
  }

  items(0, tokens.length, (item, start) => {
    const name = itemName(tokens, item);
    if (name) add(name, normalize(tokens.slice(start, item.end)));
    if (item.keyword !== "impl" && item.keyword !== "trait") return;
    let open = item.at;
    while (!is(tokens[open], "{") && open < item.end) open++;
    const owner = name ?? implType(tokens, item.at, open);
    if (!owner || open === item.end) return;
    const header = normalize(tokens.slice(start, open));
    items(open + 1, item.end - 1, (member, memberStart) => {
      const memberName = itemName(tokens, member);
      if (memberName)
        add(
          `${owner}::${memberName}`,
          `${header} ${normalize(tokens.slice(memberStart, member.end))}`,
        );
    });
  });
  return symbols;
}
