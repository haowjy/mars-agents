# `@meridian-flow/mars-schema`

WebAssembly build of [Mars schema v1](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md): the one reader of agent definitions (`agents/<slug>.md`), skills (`skills/<slug>/SKILL.md`) and `mars.toml` (`[package]`, the dependency tables and every consumer table: `[settings]`, `[models]`, `[agents]`, `[skills]`, `[plugin]`), the YAML emitter that lossless editors splice with, the tool vocabulary, and the code that reads a whole repository as Mars packages. The Mars CLI uses the same code, so a file means the same thing to an editor and to `mars sync`.

Types are in `index.d.ts`; the shapes are pinned by the shipped `fixtures/`.

```ts
import { read } from "@meridian-flow/mars-schema";

const reading = read("agents/coder.md", text);
reading.fields?.effort;            // "high" | ... | "auto" | null
reading.diagnostics;               // [{ code, severity, path, message }]
```

The package selects the Node, browser or Cloudflare Workers build through conditional exports. The Node build is synchronous. The web build is an ES module and must be instantiated first:

```ts
import init, { read } from "@meridian-flow/mars-schema"; // browser condition
await init();
```

`init` is typed only under the `browser` export condition (`index.web.d.ts`); with TypeScript's `bundler` resolution, set `customConditions: ["browser"]` for the web build.

In a Cloudflare Worker, import it as in Node, with no `init`. Wrangler resolves the `workerd` condition, whose entry imports the `.wasm` as a module and instantiates it when the Worker loads:

```ts
import { inspect } from "@meridian-flow/mars-schema"; // workerd condition

export default {
  async fetch() {
    const tree = new Map([["mars.toml", new TextEncoder().encode('[package]\nname = "p"\nversion = "0.1.0"\nschema = 1\n')]]);
    return Response.json(inspect({ tree }));
  },
};
```

The types are Node's (`index.d.ts`). The `.wasm` adds about 2.4 MB to the Worker, 0.9 MB gzipped, which counts against Cloudflare's compressed Worker size limit.

If your bundler sets `workerd` but cannot import a `.wasm` as a `WebAssembly.Module`, import the web build from `@meridian-flow/mars-schema/web` and pass its `init` the `.wasm` from `@meridian-flow/mars-schema/mars_schema_bg.wasm`, loaded the way your bundler loads `.wasm`.

## API

| Function | Does |
|---|---|
| `read(path, text)` | Reads one file. The package-relative `path` picks the reader: `mars.toml`, `agents/<slug>.md` or `skills/<slug>/SKILL.md`. Any other path throws `read.unrecognized-path`. |
| `fieldCatalog(kind)` | The frontmatter keys Mars reads for an `"agent"` or `"skill"`: preferred value shapes, defaults, status and author help. |
| `toolCatalog(host)` | Known keys for the `tools` map: capability names and aliases, scoped-key syntax, and what Mars can lower for this host. |
| `effortOptions(host)` | The authored effort choices for this host before applying model constraints. |
| `narrowRows(rows, providers?)` | The rows of a project's `catalog_providers`, which `mars models resolve` resolves over. |
| `resolveAlias(rows, alias)`, `aliasCandidates(rows, alias)`, `resolveAliases(manifest, rows)` | Resolve a `[models.<alias>]` over models.dev rows, as `mars models resolve` does. See Effort and aliases. |
| `composeAgent(base, overlays)` | An Agent with the packages' and config files' tables applied: its models, effort, skills, subagents, `append-instructions`, description, invocability and tool rules. See An Agent with its layers. |
| `composeSkills(base, layers)` | An Agent's skills with the packages' and config files' `skills` tables applied. See Skills packages and config files add. |
| `resolveAppendInstructions(rows, launch)` | The extra prompt text a launch gets from the config files, in order. See Append instructions. |
| `matchDisabledModels(model, entries, aliases?)` | The `[settings] disabled-models` entries that disable a model. See Disabled models. |
| `emitValue(value, indent)` | YAML for one value, to splice after a key. |
| `rewriteBlock(frontmatter)` | The whole frontmatter block between the `---` fences for ordered `[key, value]` pairs. |
| `vocabulary()` | The tool capabilities, their aliases, and the native tools of each host. |
| `project(rules, host)` | Lowers an Agent's tool rules (a `capability` may be a whole key such as `bash(git *)`) onto a host with the code `mars sync` uses: the native names each action ends with, each rule's gap or stricter rule, and how the host handles `ask`. |
| `matchMcpCall(rule, tool, input)` | Whether one MCP call matches a rule on its parameter, from `project`'s `deny_calls` or `ask_calls`. |
| `matchToolPattern(capability, pattern, subject)` | Matches a simple shell command, literal skill name, or concrete MCP key against a Mars tool pattern. |
| `prepare({files, context?, declaredDialect?})` | Reads one root held in memory: classifies it, translates it if it is foreign, and returns each definition's normalized bytes, typed reading and change record. Each Agent's `fields.tools` also holds the package's `[package.tools]` rules for keys the Agent does not name, with `origin: "package"`, as `mars sync` writes them. |
| `check({files, context?, declaredDialect?, dependencies?})` | What is wrong with a package, per file: what `prepare` returns for each file plus the check's own findings (names, duplicates, skill refs, a skill folder with no `SKILL.md`, requirement syntax), each with a level. See [`check`](#check). |
| `inspect({tree, hint?})` | Reports what a repository is: a marketplace's plugins, a plugin's or skill tree's items, the dialect and the evidence for it. |
| `normalize({tree, source?, hint?, selection?})` | Turns a selection into schema v1 packages with a generated `mars.toml` and provenance. |
| `satisfies(constraint, version)` | Whether a version meets a dependency entry's `version` (`^1.2`, `v2`, a bare `0.20` as `^0.20`, `latest`; a branch or commit pin is met by none). |
| `satisfiesRequirement(requirement, version)` | Whether a version meets a package's `requires-mars` or `requires-meridian`, where a bare `0.20` means `>=0.20.0`. |
| `selectVersion({available, constraints, locked?})` | Which ref a package ends at, from every `[requester, version \| null]` on it and the repository's tags: `{pin}` (a branch or commit), `{locked: true}` (the locked version still meets every semver range, whether or not the repository still has its tag), `{tag}` (the newest that meets every semver range) or `{untagged: true}` (no version tags). Throws when none qualifies. |
| `renderHooks(hookToml, targets, tokens?)` | A `hook.toml`'s `[hooks]` table as each target (`.claude`, `.codex`, …) takes it: finished entries or generated files, what the target leaves out, and the reader's diagnostics. |
| `selectItems({packages, root?, requests?})` | Which Agents, skills and bootstrap documents an install of `root` and its dependencies yields, and why. Takes each package's `prepare` result. |
| `resolve({root, locked?, refresh?, engine, bounds?, answers})` | Which version of which source, for a whole dependency graph: the rules of `mars sync` without the fetching. Returns the fetches it still needs, or the resolved lock rows, or the first failure. See [`resolve`](#resolve). |
| `version()` | The version of the schema crate this build was made from. |

A tree is a `Map<string, Uint8Array>` from `/`-separated relative paths to bytes. `prepare`, `inspect` and `normalize` read manifests, definitions and directory listings, never the bytes of a skill's other files.

### `read`

Every result is a plain object or array: absent values are `null`, bytes are `Uint8Array`.

```ts
interface DefinitionRead<Fields> {
  frontmatter: [string, JsonValue][];  // every top-level key in file order, unknown keys included
  fields: Fields | null;               // typed fields in file spellings; null if the file cannot be read at all
  body: string | null;                 // every byte after the closing fence; null for mars.toml
  diagnostics: Diagnostic[];
}
```

- `fields` has the kebab-case spellings the file uses (`"model-invocable"`, `"harness-overrides"`), `xhigh` and `read-only` as written, and `null` or `[]` where the file sets nothing. `AgentFields`, `SkillFields` and `ManifestFields` are in `index.d.ts`; for `mars.toml`, `frontmatter` holds the pairs of the `[package]` table.
- `diagnostics` carry a stable `code` (`field.removed`, `field.unknown`, `yaml.anchor`, ...), a `severity` of `error`, `warning` or `info`, and a `path` of keys and indexes into the file (`["model-policies", 0, "when"]`). Locate the diagnostic in the text with your own parser: `range` is for fence and YAML-syntax errors only, and no reader sets it yet. Errors do not stop the reading, so an editor can show the form and the problem together.
- `frontmatter` omits a key whose value has no JSON form (a YAML tag, a non-string key, an integer beyond ±(2^53 − 1), a `__proto__` key) and reports it as `yaml.non-json-value` (`toml.non-json-value` for `mars.toml`). Mapping keys keep file order at every depth; JavaScript objects list integer-like keys such as `"1"` first.
- An Agent whose first line is not `---` has no frontmatter, so every field takes its default and the file reads as the widest Agent. `read("agents/<slug>.md", text)` reports it as the error `frontmatter.missing`, with the defaults in `fields` and the whole file in `body`; `prepare` reports it the same way for a schema 1 package. A foreign package's body-only Agent is not an error, and a skill with no frontmatter keeps its `skill.no-frontmatter` warning.
- Frontmatter has two limits, because the YAML scanners take time that grows with the square of the nesting depth and a server that reads untrusted files must not stall: a block over 64 KiB is `frontmatter.too-large`, and one that opens `[` or `{` more than 64 deep (counted over the raw text) is `frontmatter.too-deep`. Either gives `fields: null` and no other diagnostic. Real frontmatter is under 2 KiB and nests a few levels; the limits apply to `read`, `prepare` and `normalize` alike.
- A skill's `fields.skills` and `fields.subagents` have an Agent's shapes: the companion skills that load with it (`load`) or can be loaded once it is (`available`), and the Agents it offers to start. Nothing here expands them: `selectItems` installs what they name, and a host that loads a skill follows `load` itself.

### `fieldCatalog`

Use the catalog to choose an editor control for a key and show its default without
writing the key. Use `read` to validate what the author actually writes.

```ts
import { fieldCatalog } from "@meridian-flow/mars-schema";

const fields = fieldCatalog("agent");
fields.find(({ key }) => key === "user-invocable");
// { key: "user-invocable", shape: { type: "bool" }, default: true,
//   status: "current", summary: "Whether users can invoke this agent directly." }
```

The shape describes the preferred **authored** value, not every shortcut the parser
accepts or how it normalizes the result. For example, `tools` is an action map in
frontmatter and a rule list under `read(...).fields`. The default is the reader's
value when the key is absent; `null` also represents omitted fields, such as a
skill's `harness-overrides`. The catalog lists deprecated keys that Mars still
reads, such as `model`, but not retired keys. Use the reading's diagnostics to mark
unknown and retired keys. Enum choices include a one-line summary, including those
inside maps and nested fields.

To suggest tool keys and effort values for a particular host:

```ts
import { effortOptions, toolCatalog } from "@meridian-flow/mars-schema";

const flow = toolCatalog("meridian-flow");
flow.capabilities.filter(({ takesPattern }) => takesPattern).map(({ name }) => name);
// ["bash"]: for example, bash(git status *)
effortOptions("meridian-flow").map(({ value }) => value);
// ["auto", "none", "low", "medium", "high", "max"]
```

Keep `fieldCatalog("agent")` for the actions and the full list of authored effort
values. The two host lookups report what Mars can lower without repeating those
field shapes or removing valid values from portable profiles. Both take a harness
ID or `meridian-flow`.

Each tool capability lists its aliases and native mapping. `absent` means Mars
has no native tool to write for this capability; `no-switch` means the host can do the work
but offers no separate switch. A `null` mapping means Mars has no row. The
catalog also supplies the `*` key for the default action, the scoped-key syntax,
and the MCP reference syntax. MCP rules can lower per reference, have no native
name, or be ungated. Use `project(rules, host)` to explain what an actual rule
does: the action and other rules can affect the outcome, and a host may enforce
less than Mars can name.
The catalog is a suggestion list, not a validator for unfamiliar keys.

`effortOptions` always includes `auto`, which leaves reasoning effort to the
host. For a specific model, use `resolveEffort` to account for its own choices.
Get model, skill and Agent names from your host.

### Editing without losing the rest of the file

`emitValue` and `rewriteBlock` write the values; your editor decides where the bytes go. For a surgical edit, read the file to learn its structure, find the value's range with a YAML library that has a CST (`yaml`'s `parseDocument` gives byte ranges), and splice:

```ts
import { emitValue } from "@meridian-flow/mars-schema";

// Replace the value of a top-level key; `key:` starts at column 0, so indent is 0.
const next = text.slice(0, valueStart) + emitValue("xhigh", 0) + text.slice(valueEnd);
```

The rules of `emitValue(value, indent)`, where `indent` is the column of the key that owns the value:

- A scalar is one line with no leading newline. Splice it after `key: `.
- A non-empty list or mapping starts with `\n`, and its children sit at column `indent + 2`. Splice it right after `key:`. An empty one is the one-line `[]` or `{}`.
- The output never ends in a newline.
- A string is plain only when it is a safe word (`[A-Za-z_][A-Za-z0-9_./-]*` that is not a YAML boolean, null, number or infinity word). Every other string, a multi-line one included, is JSON double-quoted, and so is every key that is not a safe word. `emitValue("012", 0)` is `"012"` with its quotes, so every YAML parser reads the string.
- A float of any finite magnitude is written so that both Rust's and JavaScript's YAML parsers read the same number.
- It throws for an integer beyond ±(2^53 − 1), `NaN` and `Infinity`, a string with a lone surrogate, and a mapping key written as more than 1024 characters.

`rewriteBlock(pairs)` is the whole-file form: it writes the block between the fences, keys in the order given, ending in exactly one newline (`""` for no keys), and throws for a duplicate key. It re-emits everything, so comments and quoting in the original are gone. Do not call it on a reading that has a `yaml.non-json-value` diagnostic: the left-out keys would vanish from the file.

After you splice, read the result again and check that each key's value equals the old reading with your change applied, and that no byte outside your edit moved. The fixtures include cases where two YAML libraries read a scalar differently (`012` is a string to Rust and the number 12 to JavaScript's `yaml`); this check is what keeps such a difference from reaching a saved file.

### `vocabulary`

```ts
const { capabilities, natives } = vocabulary();
capabilities;                      // [{ name: "bash", aliases: ["shell", ...] }, ...]
natives.claude.edit;               // { kind: "scoped-tools", unscoped: [...], scoped: [...], note }
natives["meridian-flow"].work;                 // { kind: "tools", tools: ["work"] }
```

`natives` has one table for each of `claude`, `codex`, `opencode`, `pi`, `agy` and `meridian-flow` (Meridian Flow's own tools, which is not a harness). An entry is the host's tool names (`tools`), file tools scoped through a permission category (`scoped-tools`), `absent` (the host has no such tool) or `no-switch` (the host can do it but has no tool to turn off). The capability table is explained in [Tool capabilities](https://github.com/haowjy/mars-agents/blob/main/docs/config/schema-v1.md#tool-capabilities).

### `project`

```ts
const { tools } = read("agents/a.md", text).fields;      // [{ capability, pattern, action }, ...]
const p = project(tools, "meridian-flow");
p.allow; p.load; p.defer; p.deny; p.ask;  // native tool names after stricter rules win shared names
p.default;                  // "deny" for `{"*": deny}`: what a tool no rule names gets; null without a `*` rule
p.rules[0].status;          // "known" | "absent" | "unknown" | "unscopable" | null (for `*`)
```

`host` is `claude`, `codex`, `pi`, `opencode`, `agy` or `meridian-flow`. A rule with a gap has `status` other than `known`, no `native` names and the reason in `note`; a rule a stricter rule beats keeps its place in `rules` with `covered_by` set or the shared name missing from `native`. The result decides nothing: whether a gap is a warning or an error is the caller's policy. Meridian Flow projects `bash(...)` and `skill(...)` scopes; builtin patterns without host support are `unscopable`.

On `meridian-flow`, `skill(name): deny` is `known` and projects as `skill(name)`. Flow removes only the named skill from the Agent’s catalog, including from the profile’s preloads, using the same literal, case-sensitive name matching as `matchToolPattern`. Flow interprets the native `skill` deny as profile-only: explicitly listed skills are still preloaded or available as declared. A nonliteral skill deny has no native names and a note. A scoped allow or ask is `known` but does not grant access under an allow-list that omits `skill`; use the unscoped `skill: allow` to grant the tool. A scoped allow changes nothing if the tool is already available. Flow does not ask before loading a skill.

On `meridian-flow`, an `mcp(...)` rule or an MCP wire token (`mcp__server__tool`, `mcp__server`, `mcp__server__*`) is named `mcp(server/tool)`, with any `*` kept where it was written (`mcp(github/delete_*)`) and any character of a name other than an ASCII letter, a digit, `_` or `-` as `_` (`mcp(claude.ai Gmail)` is `mcp(claude_ai_Gmail/*)`). The name is in the rule's `native` and in the list for its action:

```js
const p = project([
  { capability: "*", action: "deny" },
  { capability: "mcp(github)", action: "allow" },
  { capability: "mcp(github/create_issue)", action: "load" },
  { capability: "mcp(github/delete_*)", action: "deny" },
  { capability: "mcp(pubmed)", action: "defer" },
], "meridian-flow");
p.allow;   // ["mcp(github/*)"]
p.load;    // ["mcp(github/create_issue)"]
p.defer;   // ["mcp(pubmed/*)"]
p.deny;    // ["mcp(github/delete_*)"]
p.default; // "deny"
```

Apply the names to each call, and to each tool when you decide which definitions to send. One tool can match names in several lists, so check them in this order. `matchToolPattern` takes the part inside the parentheses:

```js
const names = (list, call) => list.some((name) =>
  name.startsWith("mcp(") && matchToolPattern("mcp", name.slice(4, -1), call));
const action = (call) =>
  ["deny", "ask", "defer", "load", "allow"].find((action) => names(p[action], call)) ?? p.default;
action("github/list_issues");  // "allow": permitted, and you decide whether to send the definition
action("github/create_issue"); // "load": permitted, send the definition up front
action("pubmed/search");       // "defer": permitted, send the definition only when the Agent asks
action("github/delete_repo");  // "deny"
action("slack/post");          // "deny", from `default`
```

Code that skips the `mcp(...)` names ignores every MCP deny. A rule Mars cannot name for Flow is in none of the lists, a deny included, so read `rules[].status` too. It is `unknown`, with the reason in `note`, for an empty server or tool (`mcp__server__`).

A rule on one parameter of a tool's calls, `mcp(github/create_issue(repo:acme*))`, is in `deny_calls` or `ask_calls` and in no other list. `deny`, `ask` and `available` hold whole tools only, so code that decides which tools to show never meets one: some calls of the tool are still allowed. Decide the tool as above, then refuse a call that matches an entry:

```js
const p = project([
  { capability: "mcp(github)", action: "allow" },
  { capability: "mcp(github/create_issue(repo:acme*))", action: "deny" },
  { capability: "mcp(github/merge(repo:*))", action: "ask" },
], "meridian-flow");
p.deny;       // []
p.deny_calls; // ["mcp(github/create_issue(repo:acme*))"]
p.ask_calls;  // ["mcp(github/merge(repo:*))"]

const decide = (tool, input) => {
  const whole = action(tool); // as above
  if (whole === "deny" || p.deny_calls.some((rule) => matchMcpCall(rule, tool, input))) return "deny";
  if (whole === "ask" || p.ask_calls.some((rule) => matchMcpCall(rule, tool, input))) return "ask";
  return whole;
};
decide("github/create_issue", { repo: "acme/site" }); // "deny"
decide("github/create_issue", { repo: "other" });     // "allow"
```

On `claude` these rules are in `deny` and `ask`, as Claude Code's own `mcp__github__create_issue(repo:acme*)`; on any other host they are `unknown`. Both new lists are empty except on `meridian-flow`.

`allow`, `load` and `defer` all permit a tool, and differ in when its definition is sent:

- **`allow`:** you decide. Apply your app's own default for that tool, not the `*` rule's action: under `{"*": defer, read: allow}` a tool no rule names is deferred, and `read` is not.
- **`load`:** send the definition up front. If it doesn't fit your size limit, leave it out and say so.
- **`defer`:** never send it up front; send it when the Agent asks.

A name in `load` or `defer` is a grant even though it is not in `allow`, so code that reads only `allow` refuses tools the Agent may use. `default` is `"load"` or `"defer"` for `{"*": load}` or `{"*": defer}`, and neither is an allow-list. Only `meridian-flow` keeps the two actions: every other host is given `allow` instead, with a `note` on the rule. A tool Mars has no name for on `meridian-flow` is `unknown` whatever its action, so read a rule for one of Flow's own tools from `rules`, where `rule.capability` is the name as written.

### `matchMcpCall`

Pass an entry of `deny_calls` or `ask_calls`, the call's real `server/tool`, and its input. It answers as Claude Code
does for the same rule:

```js
const rule = "mcp(github/create_issue(repo:acme*))";
matchMcpCall(rule, "github/create_issue", { repo: "ACME/site" });          // true: letter case is ignored
matchMcpCall(rule, "github/create_issue", { repo: ["other", "acme/x"] });  // true: any element
matchMcpCall(rule, "github/create_issue", { repo: { name: "other" } });    // true: an object always matches
matchMcpCall(rule, "github/create_issue", { repo: "other" });              // false
matchMcpCall(rule, "github/create_issue", {});                             // false: not given, or null
matchMcpCall(rule, "github/list_issues", { repo: "acme/x" });              // false: another tool
```

It throws `input.invalid` for a rule with no parameter, a tool that isn't `server/tool`, and an input that isn't an
object (pass `{}` for a call with none). Refuse the call then: `false` would let it through.

### `matchToolPattern`

Pass a Mars capability name or alias, its pattern, and one concrete subject.
The result distinguishes a match (`true`), a non-match (`false`), and a meaning
Mars cannot determine (`undefined`). Treat the last as unsupported, not as a
pattern that never matches.

```js
matchToolPattern("shell", "git clean:*", "git clean -fd"); // true
matchToolPattern("bash", "git clean *", "git clean");      // true
matchToolPattern("bash", "git clean *", "git status");     // false
matchToolPattern("skill", "review", "review");            // true
matchToolPattern("mcp", "github", "github/list_issues");   // true
matchToolPattern("mcp", "*/List", "github/list");          // false
matchToolPattern("mcp", "github/delete_*", "github/delete_repo"); // true
matchToolPattern("mcp", "github/delete_*", "github/list_repos");  // false
matchToolPattern("mcp", "github/*", "github/repo/delete"); // true
matchToolPattern("mcp", "*/*", "github/repo/delete");      // true
matchToolPattern("mcp", "github/repo_delete", "github/repo/delete"); // true
matchToolPattern("mcp", "claude_ai_Gmail", "claude.ai Gmail/send"); // true
matchToolPattern("read", "src/**", "src/chapter.md");      // undefined
```

- **Bash:** Match one simple command, not a script. Only `*` is a wildcard and
  it matches spaces and slashes. `:*` normalizes to ` *`, which also matches
  the command without trailing arguments.
- **Skill:** Match a literal, case-sensitive skill name. Mars does not define
  portable skill wildcard or escape syntax.
- **MCP:** Match a concrete, case-sensitive `server/tool` key. The server is
  everything before the first `/` and the tool is everything after it, so a
  tool name may contain `/`. Pass the call's real names: both sides are compared with
  `_` for each character other than an ASCII letter, a digit, `_` or `-`. In a pattern, `*` matches any characters, or none,
  anywhere in the server or the tool name (`github/delete_*`, `git*/search`); a
  pattern with only a server covers all its tools. The result is `undefined` for
  a pattern with a parameter (`github/delete_repo(repo:x)`), which
  [`matchMcpCall`](#matchmcpcall) takes, and for a subject whose
  server or tool is empty or holds a `*`.
- **Other capabilities:** Mars leaves their scope meaning undefined. In
  particular, harnesses disagree about path roots and whether a wildcard
  crosses `/`. Callers can report the gap without silently using another
  harness's path rules.

### `prepare`, `inspect`, `normalize`

`prepare` is the single-root core. It classifies the root (`schema-1`, `schema-newer`, a foreign dialect, `marketplace`, `invalid` or `empty`), selects definitions, translates a foreign package, and reads each result. For each definition it returns the source and output paths, the normalized bytes, the typed reading, and a change record (`none`, `generated` or `fully-rewritten`); payload files come back as source-to-output paths without bytes. Findings are keyed by source path in `diagnostics`; what preparing dropped, moved or repaired in each file (a foreign translation's moves) is keyed the same way in `changes`, and a file counts as changed when its change record is not `none` or `generated`. `context` is `"package"` (the default), `"authored-local"` (a consumer project's `.mars-src`) or `"project"` (a project directory: a `mars.toml` with no `[package]` is consumer configuration, and the tree is read as authored content). A tree with no manifest is read as one dialect, Claude unless an Agent has a `permission` map or a `tools` map of booleans (OpenCode). A translated definition is never refused: what schema v1 does not accept is moved under `harness-overrides.<dialect>` or dropped, except a key Mars lowers itself (`model`, `effort`, `tools`, `disallowed-tools`, `skills`, `mode`), which is never moved: a mapping loses only its invalid entries and a scalar is dropped. Losing a restriction is a change coded `field.restriction-lost` that names the agent; report these every time, since each leaves an agent less restricted than its file says. `fields.tools` of an Agent in `prepare`'s result is what `mars sync` installs: the package's `[package.tools]` rules for each key the Agent's own `tools:` does not name (two spellings of one key are one key) follow its own rules, marked `origin: "package"`; `normalized_bytes` stay the authored file's. `read` sees one file, so it never adds them. When the package's `mars.toml` has any error (an invalid `[package.tools]` entry included), each Agent's reading carries a `package-tools.unreadable` error: `mars sync` refuses that package and installs no Agent, so a consumer must not install it either. The findings that cost the author nothing are `info`: `manifest.version-missing`, `skill.name-invalid`, `skill.description-too-long` and `frontmatter.repaired`. The warning `skill.name-mismatch` no longer exists: a name that differs from the file or folder is `definition.name-mismatch` (`info`) in `check`, for every dialect. `prepare` is supported on its own, for reading one root without choosing items; `normalize` is `prepare` plus a selection, a generated `mars.toml` and provenance.

`inspect` reports what is in a repository before anything is chosen, and `normalize` builds the packages for a selection. A remote marketplace plugin is fetched by the caller: `inspect` the marketplace, fetch the entry's repository, then `inspect` or `normalize` the fetched tree with `hint.plugin` set to the entry. For a root whose `kind` is `invalid`, `inspect` puts the manifest's findings under `diagnostics["mars.toml"]` (`manifest.schema-missing` for a package with no `schema`).

Marketplace fields are untrusted input: a marketplace is third-party text, and an entry's repository and ref reach `git` as arguments. The crate checks them when it reads the entry, and an entry that fails comes back as `source.kind === "unsupported"` with a `reason` (and `refused` on the plugin), never as `remote`. A repository must be an `https://` or `ssh://` URL or a `user@host:path` address; a local repository (`file://`, an absolute path), `ext::`, `git://`, `http://` and the like are refused. A repository or ref that is empty, starts with `-` or holds whitespace or a control character is refused, and so is a `sha` that is not a full 40-character commit (it is never read as an unpinned checkout). A plugin name must be letters, digits, `-`, `_` and `.`, starting with a letter or digit (`is_plugin_name`); an entry that fails it is left out with `marketplace.plugin-name-invalid`, and a `plugin.json` name that fails it is ignored with `plugin.name-invalid`. The crate does not check that a repository exists, is reachable, or is on a host you allow: restricting hosts (GitHub only, say) is the caller's policy. The Claude rules (a plugin's `skills` list adds to the default folder, its `agents` list replaces it, commands are reported and not imported) are applied here; see [Dialect](https://github.com/haowjy/mars-agents/blob/main/docs/config/mars-toml.md#dialect).

### `check`

`check` is what `mars check` reports about a package's own files, from the files and its dependencies. It prepares the root as `prepare` does, so it takes `prepare`'s input and returns a `Check`: `diagnostics` (by source path, `mars.toml` first, then lexical), `dependency_diagnostics`, `missing_dependencies` and `unreadable_dependencies`.

A level says what the author loses. **Error**: the file or package won't load or install (a duplicate `name`, a skill ref no package ships, skills that load each other in a circle, a requirement that isn't one). **Warning**: something written won't take effect (a skill folder with no `SKILL.md`, a restriction translation dropped, a skill ref to a package the file doesn't declare). **Info**: nothing written is lost (an Agent with no `description`, a `name` that differs from the file name, a repaired value). Show errors and warnings by default and info on request. A file with an error is unusable; an error on `mars.toml` makes the whole package unusable.

Per path, `diagnostics` lists what `prepare` returns for the file and then the check's own findings, errors first, so the two never disagree: dropping the check's codes leaves `prepare`'s list. The check's own codes are `package.requirement`, `package.primary-agent`, `agent.description-missing`, `agent.name-missing`, `definition.name-mismatch`, `definition.duplicate-name`, `selection.duplicate-slug`, `skill-ref.missing`, `skill-ref.provider`, `skill-ref.self`, `skill-ref.load-cycle`, `package-agent.missing`, `skill.no-definition`, `skill.variant-invalid`, and from a translated package `field.restriction-lost`, `field.execution-ignored` and `frontmatter.repaired`.

`dependencies` is the whole closure: every package reachable from the root through any `[dependencies]` entry, filtered or not, one entry per source, keyed by the name the declaring table gives it, each as `{ prepared: prepare(...) }` (the shape of `selectItems`' `packages`, `extra_items` included though `check` ignores it), as a plain object or a `Map`; an unknown key in an entry throws `input.invalid` either way. A dependency's own Agent or skill that names a skill no package ships is `skill-ref.dependency` in `dependency_diagnostics`, by dependency and then the item's output path: it is not the root's to fix, so a Save that fails on errors in `diagnostics` leaves it out.

**`missing_dependencies` and `unreadable_dependencies` are not a verdict.** `missing_dependencies` lists the dependencies the call left out, with `declared_in` naming the package whose `mars.toml` declares each (`null` for the root). `unreadable_dependencies` has the same shape and lists the dependencies you passed that could not be read (their `prepared.selection.unreadable` is `true`: an invalid or newer-schema manifest); their own errors are in `prepare`'s result for them. While either is not empty no skill ref was judged, so a clean `diagnostics` does not mean the package passes: a missing dependency may be the one that ships the skill, and so may an unreadable one. Fetch or fix them and call again. A `prepare` result stored before 0.34.0 has no `unreadable` flag, so re-prepare stored dependencies.

`mars check` can fail a package this accepts: it also reports the `requires-mars` floor, hooks, plugin output, model names, what a harness target loses from an Agent, and a package with nothing consumers can receive (no agents, skills, exported hooks, MCP servers, bootstrap docs, model aliases, or dependencies), none of which depends on the files alone. See [`mars check`](https://github.com/haowjy/mars-agents/blob/main/docs/cli/commands.md#mars-check).

### `resolve`

`resolve` is the part of `mars sync` that decides: one version per name, every requester's constraint combined, restarts, `requires-*` exclusion, source identity, conflicts. It never fetches. It asks for what it needs, and you answer from wherever you fetch. It is stateless: keep the list of answers, and each call replays the resolution from all of them.

```ts
const answers: Answer[] = [];
for (;;) {
  const out = resolve({ root: { manifest }, locked, engine: { mars: version() }, answers });
  if (!("needs" in out)) return out;          // { resolved } or { failed }
  answers.push(...(await Promise.all(out.needs.map(fetchAnswer))));
}
```

| `Need` | You | Answer |
|---|---|---|
| `{kind: "tags", url}` | list the tags | `{need, tags: [{tag, commit}]}` |
| `{kind: "ref", url, ref}` | resolve a branch, `HEAD` or a commit to a commit | `{need, commit}` |
| `{kind: "tree", url, commit, path}` | fetch the files under `path` at `commit` (`null`: the whole repository) | `{url, commit, path, files}` |

- **Needs** are every open need on the frontier (one with no answer yet), sorted (tags, then refs, then trees, each by its fields), so fetch them in parallel. A later need can depend on an earlier answer, so a call can return needs more than once. While one is open the result is `needs`, even if a failure is already certain: it waits for the needs before it.
- **Commits are peeled.** A tag's `commit` is the commit an annotated tag points at, never the tag object. Tags need no order, and tags that are not versions are ignored.
- **A tree need's `commit` can be a tag object's id.** Locks written by Mars 0.34 and earlier name annotated tags that way. Peel it (`GET /git/tags/{sha}`), or fetch through `tarball`, and answer with the id from the need.
- **Answers are keyed, and the later one wins.** A tags answer is keyed by `url`, a ref answer by `(url, ref)`, a tree answer by `(url, commit, path)`. Two answers with one key: the later one in the list is the answer, found, `missing` or `failed`, so a retry is appended. The result depends on which answer is last for each key, never on the order of the list.
- **Tree answers** also cover the folders below their `path`, so a whole-repository answer cached by commit serves every later need at that `url` and `commit`. A need takes the answer for its own key, else the one for the nearest folder above it, else the whole repository's. A found answer for the need, or for a nearer folder, beats a broader one that `failed` or is `missing`, and the reverse: a `failed` answer for the need itself is that need's answer even when a whole-repository answer was found. `files` paths are repository-relative. A package with a `subpath` asks for that folder; a package with none asks for the root. Finding a plugin in a marketplace also needs the root, but a kept named plugin can read its content tree directly (see below). Send files only (a symlink as its target's content; one that points outside the repository is an error to report as `failed`). Binary files may be left out.
- **`{need, missing: true}`** says the commit or ref does not exist. For a commit from `locked` it drops that row with the `locked-commit-unreachable` warning, and resolution picks again from the tags, as `mars sync` does; anywhere else it is an `unavailable` failure. **`{need, failed: reason}`** is any other error, always `unavailable`, and never drops a lock, so a transient error cannot move one.
- **Path dependencies** (`path = …`) are never a need: a fetched package's path names its author's disk, so it is the `path` failure. `[local-dependencies]` are never followed.

`locked` is mars.lock's `[dependencies.*]` rows. A row is kept while it meets every constraint and its source matches the declared one. `refresh` ignores it for the names listed (`mars upgrade <name>`) or for all (`"all"`). `engine.mars` judges `requires-mars`; `engine.meridian`, when given, judges `requires-meridian`; a version whose requirement is unmet is skipped for an older one, with a `requires-mars-fallback` advisory. `bounds.packages` caps the dependencies in the closure. `bounds.bytes` caps the bytes of the files Mars reads: it counts afresh at each restart and is checked at the end of each pass, so a whole-repository answer costs only the files Mars opens. A `bounds` failure's `at` is the package where the limit was crossed.

The result is one of:

- `{ needs }`
- `{ resolved: { lock, dependencies }, diagnostics }`: `lock` is exactly the `[dependencies.<name>]` rows of `mars.lock`, to store verbatim (urls in the lock's canonical spelling). `dependencies` has, per name, what to vendor and to give `check` and `selectItems`: `url`, `commit`, `subpath`, the `version` tag (`null` when untagged or pinned to a ref), `content` for a marketplace plugin (where its files are, in another repository or in the marketplace's own tree) and `required_by`, each requester (`"root"` for the root) with the constraint it asked for.
- `{ failed, diagnostics }`: the first failure, with `kind`, `message` (the text `mars sync` prints for it) and the fields of its kind (see `ResolveFailure` in `index.d.ts`). A failure of the resolution is data; only an argument that is not the shape above throws `input.invalid`.

`diagnostics` are the notes of the final pass, plus the notes of choices kept across restarts (an engine fallback, a stale lock row).

**Keep both locations for a named marketplace plugin.** In its lock row, `url`, `version` and
`commit` name the marketplace; `content.url`, `content.commit` and `content.subpath` locate the
plugin. When the lock is kept and has the content URL and commit, `resolve` asks for that content
tree, not the marketplace listing. Answer from the plugin's kept baseline: only its `mars.toml`,
if present, is read for dependencies and engine requirements. If there is no `mars.toml`, an
empty `files` map at the requested key is enough. If the lock lacks the content location, or
the plugin is refreshed, answer with the marketplace tree so Mars can find the plugin. Also
answer with the listing if the plugin's separate content commit is missing: Mars keeps the
marketplace commit and uses the entry to resolve a new content commit.

A package cycle resolves when its constraints agree, as in `mars sync`; each package is in the other's `required_by`. The edge that closes a cycle is held to its constraint like any other: `a ^1` that needs `b`, which needs `a ^2`, is a `conflict`. `supplied` (an edited manifest over a fetched tree) is reserved and throws for now.

### Effort and aliases

`resolveEffort(requested, model, host)` is the effort rule `mars build launch-bundle` and `mars sync` apply, so a gateway and Mars agree on what is sent. The ladder is `none < minimal < low < medium < high < xhigh < max` (`effortLevels()`); `"auto"` and `null` both mean "send no effort". `model` is the models.dev row's `reasoning` and `reasoning_options`, or `null` for an unknown model; `host` is a harness or `meridian-flow`. A level that is on neither the model's list nor the host's moves to the nearest level on the ladder that both take, below or above (a tie goes up), and never lands on `none` unless `none` was asked (off is not less thinking); the result is `{ level, moved }`, with `moved.why` one of `model_does_not_reason`, `model_levels`, `harness_levels`, `no_common_level`. A model that reasons but lists no effort values (toggle only, budget only, no control) takes every level, less `none` unless it has a toggle, so `none` moves up to the lowest level the host takes; an unknown model (`null`) takes any level; a model that does not reason gets none. Each host's levels are recorded, with the version they were checked against, on `harness_levels` in the crate.

`read('mars.toml', text)` returns every table Mars reads, so a caller needs no second reader: beside `fields` (`[package]`) and `dependencies` / `local-dependencies` it has `models`, `settings`, `agents`, `skills` and `plugin`, each left out when empty. A `mars.toml` with no `[package]` is consumer configuration: `fields` is `null`, nothing is reported for the missing table, and the dependencies and the other tables are returned. The CLI loads `mars.toml` through the same code, so the diagnostics match what `mars validate` prints. Each table is read on its own: `[settings]`, each `[models.<alias>]`, each `[agents.<name>]`, each `[skills.<name>]`. One that breaks a rule is left out with a `config.invalid` error whose `path` names it (`["models", "a"]`), and every other table is returned; a broken table never hides another error. A refusal (`[settings.tools]` with a `*`, a `min_mars_version` that is not a requirement) is an error at its path with the table kept. (`mars sync` refuses a project's own `mars.toml` whole on any of these; a caller that wants the same refusal treats any `config.invalid` error as one.) A key Mars does not read is a `field.unknown` info. Table fields come back as Mars writes them (`default_effort`, `model-invocable`), not as the file spelled them: `network_allow` reads as `network-allow`. Every table is plain JSON like `fields`' `frontmatter`: a TOML datetime is its text, and an integer beyond ±(2^53 − 1) or a `__proto__` key is left out with a `toml.non-json-value` error at its path.

`resolveAlias(rows, alias)` is the rule `mars models resolve` applies to an alias: it returns the model id, or `null`. `alias` is a `ModelAlias`, the object `read` returns under `models` or one built in code. A pinned `model` is taken as written; an `auto` alias selects among the rows by `match`, `exclude` and `provider` (newest `release_date` first). The old call form, `{ match, exclude, provider }`, is an `auto` alias and still works. `aliasCandidates(rows, alias)` lists every id the alias accepts in the same order: a pinned `model` first, then the selected rows. `resolveAliases(manifest, rows)` resolves each alias of a parsed manifest's `models` and returns `{ [name]: id | null }`. The three check an alias the same way: a key `ModelAlias` does not have throws `input.invalid`. Rows are models.dev rows, with `provider` the models.dev key; a row from Mars's own snapshot may carry `provider_key`, which then wins.

**Narrow the rows first.** `mars models resolve` resolves over the providers the project's `catalog_providers` names (`anthropic`, `openai`, `google`, `meta`, `deepseek`, `xai` and `openrouter` when it sets none), not over all of models.dev. Handed every row, `resolveAlias` can pick a different model, because a provider the project does not read has a newer or shorter id. `narrowRows(rows, providers)` is that rule: pass the project's `settings.catalog_providers` (`["*"]` keeps every provider, `undefined` the default list) and resolve over what it returns.

### Append instructions

A person can attach extra prompt text to every launch, a model, an agent, or an agent on one model. `resolveAppendInstructions(rows, launch)` returns the texts that apply, in the order they are appended, from the config files lowest first:

```ts
const layers = [
  { file: "config.toml", ...read("config.toml", userText) },
  { file: "mars.toml", ...read("mars.toml", projectText) },
];
const pieces = resolveAppendInstructions(modelsDevRows, {
  layers,
  model: "claude-opus-5-5",
  agent: { name: "reviewer", file: "agents/reviewer.md", fields: read("agents/reviewer.md", agentText).fields },
});
const extra = pieces.map((piece) => piece.text).join("\n\n");
// pieces: [{ source: "settings", file: "config.toml", text: "..." }, { source: "alias", name: "opus", ... }]
```

It is the code that fills a launch bundle's `append_instructions`, so Flow and the CLI add the same text. Pass every models.dev row: unlike `resolveAlias`, it narrows them by the layers' `catalog_providers` itself, because it also needs the full catalog to tell which lab made a model. A model that `disabled-models` covers by lab, name or alias gets no text. Check the diagnostics of each `read`: a table with a bad value is left out of the layer, and its text with it.

To set or remove one, use `editToml` with the spelling the file already has (`append_instructions` or `append-instructions`); a table that holds both is refused.

### Skills packages and config files add

A package's `[package.agents.<name>]` and a config file's `[agents.<name>]` can edit an Agent's `load` and `available` skills without a copy of its file. `selectItems` finds which Agent each package means, installs the skills it adds, and returns what the packages say in `extended_agents`. Apply it in this order:

```ts
const extended = result.extended_agents?.find((a) => a.package === item.package && a.slug === item.slug);
// The packages' layers name skills as the Agents of `by` do: rewrite them for `result.renames` first.
const packages = (extended?.skills ?? []).map(({ by, overlay }) => rewriteNames(by, overlay));
const files = [user, project].map((config) => config.agents?.[installedName]?.skills ?? {});
const skills = composeSkills(agent.fields.skills, [...packages, ...files]);
```

### An Agent with its layers

`composeAgent(base, overlays)` applies every layer above an Agent at once, with the code `mars sync` and a launch use, so you never merge a `models`, `skills`, `subagents` or `append-instructions` line yourself. Pass the Agent's `fields` and the tables lowest first: the packages' (`ExtendedAgent.skills` overlays renamed as above, and `{ "append-instructions": extended.append_instructions }`), then each config file's `[agents.<name>]`.

```ts
const composed = composeAgent(agent.fields, [
  ...packages.map((skills) => ({ skills })),
  { "append-instructions": extended?.append_instructions },
  user.agents?.[installedName] ?? {},
  project.agents?.[installedName] ?? {},
]);
// composed.models: [{ model: "luna" }, { model: "terra", effort: "high", when: "review" },
//   { model: "fable", "no-fallback": true }, { model: "gpt-*", match: "glob", effort: "low" }]
```

`models` is the list a launch walks, every entry an object: the default is the first without `"no-fallback"` when `has-default` is true, the rest are backups, and `"no-fallback"` entries run only when asked for. `has-default` is false when the harness picks the model (an Agent whose old `model-policies` name no `model`; its entries then follow the harness's pick), or when no entry is left that may run unasked. Entries with `match: "glob"` come last and name no model to run: match them against the model ID with `matchModelGlob` for what a model runs with. An entry's `effort` is what its rules ask for; with none, use `composed.effort`, where `"auto"` means the harness's own default even over a lower layer's level. `append-instructions` is the Agent's text on every model; what a model adds is `resolveAppendInstructions`'s. `tools` is the Agent's rules with the overlays' on top, before `[settings.tools]`.

A package's text for an Agent is `extended_agents[].append_instructions`: pass it to `resolveAppendInstructions` as `dependencyAgentInstructions: { [installedName]: text }`. It is reported with `source: "package"`, below the files' own `[agents.<name>]`.

### Disabled models

`matchDisabledModels(model, entries, aliases?)` returns the entries that disable a model, as `mars models resolve` judges them: an empty array means it may run. `model` is `{ id, lab?, provider? }`, with `lab` from `modelLab` and `provider` the provider the call connects to. An alias pattern with a `/` (`qwen/*`) reads the `id` behind that `provider`, so pass it when the `id` carries no prefix.

```ts
const { settings, models } = read("config.toml", userText);
const entries = settings?.["disabled-models"] ?? [];
const model = { id: "google/gemini-3-neon" };
// packageAliases: the `[models]` of the installed packages, the first to define an alias winning.
// `config.toml` is the lowest file, so its entries read only these two tables.
const disabled = [packageAliases, models ?? {}].some(
  (aliases) => matchDisabledModels(model, entries, aliases).length > 0,
);
```

A `{ model: "neon" }` entry disables a model called `neon` and, through `aliases`, everything the `neon` alias can name. A call with a `model` entry must pass `aliases`, `{}` for none, and throws `input.invalid` without them. **Call it once per table that applies, and add up the results**; which tables apply is yours to decide. For an entry in a config file, the CLI reads the packages' aliases, that file's `[models]` and those of the files below it (`config.toml`, then `mars.toml`, then `mars.local.toml`), never a higher file's; so judge each file's entries in calls of their own. Don't merge the tables: a `[models.neon] model = "gemini-4-neon"` laid over the package's `neon` would shrink the entry to that one version. `matchDisabledModels` knows only the aliases you pass, never Mars's built-in ones (`opus`, `sonnet`, `haiku`, `codex`, `gpt`, `gemini`), which the CLI reads unless a package's alias of that name sets a `model` or `match`.

`resolveAppendInstructions` judges `disabled-models` as the CLI does: each layer's entries against `dependencyAliases` (or the built-in alias, unless theirs sets a `model` or `match`), its own `models` and those of the layers before it in `layers`. For a model an entry covers it returns `[]`.

### Versions and selection

The version functions are the rules `mars sync` applies, so a caller that resolves its own dependencies agrees with it. `selectVersion` is the whole decision for one package: it settles the constraints first (one pin wins; two pins, or a pin beside a range, throw), ignores tags that are not versions (`latest`, `nightly-2024`), treats `latest` and `null` constraints as any version (a locked package stays), and with no version tag left answers `{untagged: true}`. Tags are strings (`v1.2.3` or `1.2.3`).

Every export throws an `Error` with a `code` (`MarsSchemaError` in `index.d.ts`), so a caller maps failures by code and never by message.

`selectItems` runs the pass that decides what an install yields. Prepare each package of the graph, then pass the results unchanged. For a package you import, `root` is the package and `packages` its dependencies; the root's `[dependencies]` entries apply with their filters and `exclude`, as the consumer's own requests:

```ts
const result = selectItems({
  requests: [],
  root: { prepared: prepare({ files: rootFiles }) },
  packages: { base: { prepared: prepare({ files: baseFiles }) } },
});
// result.items: [{package, kind, slug, name?, path, required_by}], result.missing_skills, result.diagnostics, result.renames?
```

**Install each item under `item.name ?? item.slug`.** `slug` is the item's name inside its package: find the item by it. `name` is present when a `rename` gives it another: the consumer's own (in `root`'s `[dependencies]` or in `requests`), or else that of the nearest package that renames it. An Agent's `skills` and `subagents` can then name something that is installed under another name, so rewrite them as [`mars sync` does](https://github.com/haowjy/mars-agents/blob/main/docs/internals/conflicts.md#keeping-both-explicit-renames). `selectItems` does not rewrite the Agent. `result.renames` has what that takes: every name a `rename` gives an item, as `{by, package, kind, slug, name}` with the package that wrote it (`by`, `null` for the consumer's own). An item's first is the one it installs under. It is absent when nothing is renamed.

Each package's edges and `uses-providers` are read from `prepared.selection`, so nothing is derived twice. A dependency taken with no filter, or with `exclude`, brings what its own manifest entries name, through their filters; one you pick items from (`agents`, `skills`, `only_skills`, `only_agents`) brings none of them. Only the root's or the consumer's own `exclude` blocks an item another entry selects. A skill an Agent names resolves in its own package, then by the names that package's `rename`s give, then in its dependencies, then in any other package in registry order. The registry order is the one `selectItems` computes from `root` and `requests`; `packages` is a set. Items of `root` have `package: null`, and an installed name that `root` and a dependency both have is a `selection.duplicate-slug` diagnostic. A name in the consumer's own entries (`root`'s `[dependencies]` or `requests`) that no item of its package has is a `selection.item-missing` warning, with the path `["dependencies", <package>, "agents" | "skills" | "exclude", <index>]`: an `agents` or `skills` name the package does not ship, or an `exclude` name that matches nothing (an MCP server matches only by its path, `mcp/<directory>`), so a caller can refuse the save without diffing `items` against its request. `missing_skills` lists refs no package ships and no selected skill is renamed to. `kind` values are `agent`, `skill`, `hook`, `mcp-server` and `bootstrap-doc`. `prepare`'s `selection` holds only Agents and skills, so pass the rest in `extra_items`: an MCP server as `{ kind: "mcp-server", slug: <its name>, path: "mcp/<directory>" }` (`mcp/<name>` for one in `prepared.mcp_servers`). A server comes with its package whatever an entry picks from it, and only an `exclude` that names it leaves it out. Without them, `items` holds no servers, and an `exclude` that names a server is a `selection.item-missing` warning, as before 0.54, when an `mcp-server` in `extra_items` threw `input.invalid`. `mars sync` then drops hooks and MCP servers their package does not export (by visibility and depth), so Flow and `mars sync` are guaranteed to agree only on Agents, skills and bootstrap documents. Input keys are snake_case; an unknown key (a misspelled filter) throws `input.invalid`.

### Ignore rules

`matchIgnored({ ignoreFiles, paths, scopeRoot? })` evaluates POSIX paths against covering `.gitignore` files using git's rules (nested `.gitignore` files, negations, directory-only patterns, parent-directory lockout) with no built-in default ignore list. Each `ignoreFiles` entry is `{ dir, content }` (`""` for the root). A path ending in `/` is checked as a directory; all other paths are checked as files (checking every parent prefix as a directory). Returns a parallel `boolean[]` where `true` means ignored.

## Fixtures

`fixtures/` holds the cases the package is tested with, one directory per case:

| Suite | Case holds | Pins |
|---|---|---|
| `read` | the file, `expected.json` | the reading of one definition or manifest |
| `emit` | `value.json`, `expected.txt` | the YAML for one value |
| `skills` | `request.json` (`base`, `layers`), `expected.json` | `composeSkills` |
| `compose-agent` | `agent.md` (none for a `null` base), `request.json` (`overlays`: config files with an `[agents.agent]` table), `expected.json` | `composeAgent` over the files as `read` reads them |
| `append-instructions` | `config.toml`, `mars.toml`, `mars.local.toml`, `agent.md` (those a case needs), `request.json`, `expected.json` | `resolveAppendInstructions` over the files as `read` reads them, and the errors reading them gave |
| `prepare` | `input/`, `request.json`, `expected.json` | classifying and reading one root |
| `normalize` | `input/`, `request.json`, `inspection.json`, `normalized.json`, `expected/` | reading a foreign repository |
| `vocabulary` | `expected.json` | the capabilities, aliases and native tools |
| `project` | `request.json`, `expected.json` | `project` for one rule list on one host |
| `version` | `input.json`, `expected.json` | `satisfies`, `satisfiesRequirement` and `selectVersion`, with the `code` of each refusal (the Rust leg also pins `parse-constraint` and `parse-tag`, which are not exported) |
| `check` | `input/`, `request.json`, optional `deps/<name>/`, `expected.json` | `check` over a root and its dependencies (each prepared first), the order of the paths included |
| `selection` | `request.json`, `packages/` (or `packages_from`: a sibling case's), `expected.json` | `selectItems` over packages prepared from `packages/` |
| `resolve` | `steps.json` (a base input and the answers each call adds, file contents as text), `expected.json` | the output of `resolve` at every call of a loop |
| `ignore` | `request.json`, `expected.json` | `matchIgnored` over covering `.gitignore` files |

`node crates/mars-schema-wasm/run-fixtures.mjs` in the Mars repository runs every case against this package and compares results deeply, key order included. Run the same cases against the version you pin; a change to a pinned reader that changes a result is a change to the contract.

## Build

`npm run build` (needs `wasm-bindgen-cli`) builds `node/`, `web/` and `fixtures/`, which are generated and not committed.
