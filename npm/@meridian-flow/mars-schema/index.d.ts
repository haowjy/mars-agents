// Types for @meridian-flow/mars-schema. The wasm-bindgen declarations under node/ and web/
// are untyped (`any`); this file is the contract. Every result is a plain object or array
// (`null` for an absent value, `Uint8Array` for bytes), pinned by the shipped `fixtures/`.

export type JsonValue =
  | null
  | boolean
  | number
  | string
  | JsonValue[]
  | { [key: string]: JsonValue };

/**
 * What every export throws: an `Error` whose `code` says which failure, so a caller maps codes
 * and never reads messages. `input.invalid` is an argument that is not the shape the export
 * documents (a missing, misspelled or unknown key included). The rest come from the crate's
 * error types: `read.unrecognized-path`, `tree.invalid-path`, `edit.*`
 * (`integer-too-large`, `duplicate-key`, `key-too-long`), `input.lone-surrogate`,
 * `filter.inconsistent`, and `VersionErrorCode`.
 */
export interface MarsSchemaError extends Error {
  code: string;
}

/** Codes of the version exports: `selectVersion`, `satisfies` and `satisfiesRequirement`. */
export type VersionErrorCode =
  /** No tag meets every constraint; the message names each requirement and the versions there are. */
  | "version.no-satisfying"
  /** Two different branch or commit pins. */
  | "version.pins-differ"
  /** A branch or commit pin beside a semver range. */
  | "version.pin-beside-range"
  /** A `version` argument that is not semver. */
  | "version.invalid-version"
  /** A `requires-mars` that is not a requirement. */
  | "version.invalid-requirement"
  /** A `locked` entry that is not a version tag. */
  | "version.invalid-tag";

/** Build-time version of the schema crate. */
export function version(): string;

// ---------------------------------------------------------------------------------------
// read
// ---------------------------------------------------------------------------------------

export interface Diagnostic {
  /** Stable code, e.g. `field.unknown`, `yaml.invalid`, `field.retired`. */
  code: string;
  severity: "error" | "warning" | "info";
  /** Key path into the authored file, e.g. `["model-policies", 0, "when"]`. */
  path: (string | number)[];
  message: string;
  /**
   * Byte offsets into the text. Present only for fence and YAML-syntax errors (and not yet
   * set by any reader): locate every other diagnostic by `path`, with your own parser.
   */
  range?: { start: number; end: number };
}

/** The v1 reading of one file. */
export interface DefinitionRead<Fields> {
  /**
   * Every top-level key with its value in file order, unknown keys included. A key whose
   * value has no JSON form is absent and has a `yaml.non-json-value` diagnostic
   * (`toml.non-json-value` for `mars.toml`). That covers a YAML tag, a non-string map key,
   * an integer beyond ±(2^53 − 1), NaN or infinity (TOML), and a `__proto__` key at any depth.
   * Mapping keys, nested ones included, are in file order (JavaScript lists integer-like keys
   * such as `"1"` first). For `mars.toml`, the pairs of the `[package]` table in file order;
   * a TOML datetime is its TOML text, a string (`"1979-05-27"`).
   */
  frontmatter: [string, JsonValue][];
  /** Typed fields in file spellings; `null` when the file cannot be read at all. */
  fields: Fields | null;
  /** Text after the frontmatter; `null` for `mars.toml` or an unreadable file. */
  body: string | null;
  diagnostics: Diagnostic[];
}

export type Effort = "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";
export type Sandbox = "default" | "read-only" | "workspace-write" | "danger-full-access";
export type Approval = "default" | "auto" | "confirm" | "never";
export type Network = "allow" | "deny" | "allowlist";
export type Harness = "claude" | "codex" | "pi" | "opencode" | "agy";

/**
 * What a tool rule does. `allow`, `load` and `defer` all permit the tool. `load` sends its
 * definition up front, `defer` leaves it out of the request until the Agent asks for it, and with
 * `allow` the app decides. `load` and `defer` take a whole tool, an MCP server or an MCP tool, never
 * a pattern (`bash(git *)`). Of the rules that match a call the strictest wins: deny, ask, defer,
 * load, allow.
 */
export type ToolAction = "allow" | "load" | "defer" | "deny" | "ask";

export interface ToolRule {
  /** A canonical capability, `*`, `mcp`, or the author's spelling of an unknown name. */
  capability: string;
  pattern: string | null;
  action: ToolAction;
  /**
   * Where the rule came from: `"profile"` (the Agent's own `tools`) or `"package"` (the package's
   * `[package.tools]`, added by `prepare` to an Agent that does not name the key). `read` of one
   * file reports only `"profile"`; the launch bundle also has `"overlay"` and `"project"`.
   */
  origin: "profile" | "package" | "overlay" | "project";
}

/**
 * Text appended to a launch's prompt. A string or a list without `"..."` replaces the text of the
 * layer below (`""` or `[]` clears it); a text that is only `"..."`, once, stands for the text
 * below. A profile has no layer below, so it takes no `"..."`. Mars reads the key as
 * `append_instructions` or `append-instructions`, never both in one table; each type here has the
 * spelling `read` returns, whichever the file uses. `read` returns one text as a string.
 */
export type AppendInstructions = string | string[];

export interface ModelPolicyRule {
  match: { model: string } | { alias: string } | { "model-glob": string };
  override?: {
    effort?: Effort | "auto";
    sandbox?: Sandbox;
    approval?: Approval;
    network?: Network;
    "append-instructions"?: AppendInstructions;
  };
  "no-fallback"?: boolean;
  /** One non-empty line. */
  when?: string;
}

/** An entry of an agent's `models` list; a bare name is `{ model }`. The first entry is the default. */
export interface ModelEntry {
  /** An alias, else a model ID. */
  model: string;
  /** One non-empty line. */
  when?: string;
  /** Used only when a caller asks for it. */
  "no-fallback"?: boolean;
  effort?: Effort | "auto";
  sandbox?: Sandbox;
  approval?: Approval;
  network?: Network;
  "append-instructions"?: AppendInstructions;
}

/** In a config file's `models` line, takes `model` out of what `"..."` brings in; a model the
 * list below lacks is dropped from nothing. A profile's `models` has no drops. */
export interface ModelDrop {
  model: string;
  drop: true;
}

/** An item of a `skills` list above an Agent's file: a skill to have, `"..."` (once) for the list
 * of the layer below, or a skill dropped from what `"..."` brings in (nothing, when the list below
 * lacks it). */
export type SkillItem = string | "..." | { skill: string; drop: true };

/** The `skills` table of `[agents.<name>]` or `[package.agents.<name>]`. A list left out stays as
 * the layer below has it; one without `"..."` replaces it, and `[]` clears it. No list names a
 * skill twice. `composeSkills` applies it. */
export interface AgentSkillsOverlay {
  load?: SkillItem[];
  available?: SkillItem[];
}

/** An item of a config file's `subagents` list: an agent the Agent is offered, `"..."` (once) for
 * the list of the layer below, or an agent dropped from what `"..."` brings in. */
export type SubagentItem = string | "..." | { subagent: string; drop: true };

/** `[package.agents.<name>]`: what a package adds to an Agent of its own or of another package. */
export interface PackageAgentExtension {
  skills?: AgentSkillsOverlay;
  "append-instructions"?: AppendInstructions;
}

export interface AgentFields {
  name: string | null;
  description: string | null;
  harness: Harness | null;
  model: string | null;
  /** The ordered list of models, when the profile writes `models`; absent otherwise. */
  models?: ModelEntry[];
  /** Omitted when empty; unrecognized categories are kept and have no effect. */
  "cross-family"?: string[];
  mode: "primary" | "subagent" | null;
  "model-invocable": boolean;
  "user-invocable": boolean;
  /** `false`: the Meridian hosts do not give the agent the project's standing orders and
   * instructions or the current work's name, goal and status. No native harness file carries it. */
  "standing-context": boolean;
  approval: Approval | null;
  sandbox: Sandbox | null;
  /** Shell network mode; `null` follows the sandbox. */
  network: Network | null;
  /** Canonical hosts (lowercase, no trailing dot); `{ replace }` clears the lower layers' hosts. */
  "network-allow": string[] | { replace: string[] };
  "network-deny": string[];
  /** `"auto"` is the harness's own default (`effort: auto` or YAML `null`); `null` is a key left out. */
  effort: Effort | "auto" | null;
  skills: { load: string[]; available: string[] };
  subagents: string[];
  tools: ToolRule[];
  /** Per-namespace passthrough blocks; `meridian-flow` and `meridian-cli` are the consumer namespaces. */
  "harness-overrides": { [namespace: string]: { [key: string]: JsonValue } };
  "model-policies": ModelPolicyRule[];
}

export interface SkillFields {
  name: string | null;
  description: string | null;
  license: string | null;
  compatibility: string | null;
  metadata: JsonValue | null;
  "model-invocable": boolean;
  "user-invocable": boolean;
  /** The companion skills: `load` ones load with this skill, `available` ones can be loaded once it is. */
  skills: { load: string[]; available: string[] };
  /** The Agents this skill offers to start once it is loaded. */
  subagents: string[];
}

/** The frontmatter keys Mars reads, in catalog order. Throws `input.invalid` for other kinds. */
export function fieldCatalog(kind: "agent" | "skill"): FieldDef[];

export interface FieldDef {
  key: string;
  shape: FieldShape;
  /** The default reported by read; null means unset or omitted. */
  default: JsonValue | null;
  status: "current" | { deprecated: { use: string } };
  /** One line for authors, in English. */
  summary: string;
}

export interface EnumValue {
  value: string;
  /** One line of author help. */
  summary: string | null;
}

/** Authored effort choices for this host, before model constraints. Throws `input.invalid` for unknown hosts. */
export function effortOptions(host: Host): { value: Effort | "auto"; summary: string }[];

export type FieldShape =
  | { type: "string"; nonEmpty: boolean; multiline: boolean }
  | { type: "bool" }
  | { type: "enum"; values: EnumValue[] }
  | { type: "list"; of: FieldShape }
  | { type: "map"; value: FieldShape }
  | { type: "object"; fields: FieldDef[] }
  | { type: "any" };

/** `[package]` of `mars.toml`. Absent optional keys are omitted, not `null`. */
export interface ManifestFields {
  name: string;
  version: string;
  description?: string;
  authors?: JsonValue;
  homepage?: JsonValue;
  repository?: JsonValue;
  license?: JsonValue;
  schema?: number;
  "uses-providers"?: string[];
  "requires-mars"?: string;
  "requires-meridian"?: string;
  /** `agent` is the package's own Agent to start by default, by its file name; `check` reports a
   * name the package doesn't ship. */
  primary?: { agent: string };
  /** @deprecated The older spelling of `primary.agent`, returned where the file has it: read
   * `primary?.agent ?? fields["primary-agent"]`. */
  "primary-agent"?: string;
  /** Rules added to every agent the package ships; omitted when empty. */
  tools?: Record<string, ToolAction>;
  /** By the name the package's own Agents would call each Agent; omitted when empty. `selectItems`
   * finds the Agents (`extended_agents`). */
  agents?: { [name: string]: PackageAgentExtension };
}

/**
 * A `[dependencies]` or `[local-dependencies]` entry, in the file's spellings. Exactly one of
 * `url` and `path` is set; a bare `host/path` URL comes back as `https://host/path`. A key Mars
 * does not read is passed through, so a caller can warn.
 */
export interface DependencyEntry {
  url?: string;
  path?: string;
  subpath?: string;
  version?: string;
  dialect?: Dialect;
  plugin?: string;
  agents?: string[];
  skills?: string[];
  exclude?: string[];
  rename?: { [from: string]: string };
  only_skills?: boolean;
  only_agents?: boolean;
  [unknown: string]: JsonValue | undefined;
}

/**
 * A `[models.<alias>]` table, as Mars writes it back: `model` pins an id, `match` (with
 * `exclude` and `provider`) selects from the catalog, and an alias may have both, `match`
 * then widening what a pinned alias accepts. At least one of `model` and `match` is set.
 * Pass one to `resolveAlias`, `aliasCandidates` or `resolveAliases` (each alias of its `models`),
 * or build it in code. Every one of the three refuses a key outside this list with
 * `input.invalid`; a key may be `null`, the same as unset. `native` is on the error's list of
 * keys but is refused with its own message: `[models.<alias>.native]` is no longer supported.
 */
export interface ModelAlias {
  /** A pinned model id, taken as written. */
  model?: string;
  /** Globs (`*` only) every selected id matches. */
  match?: string[];
  /** Globs no selected id matches; only with `match`. */
  exclude?: string[];
  /** A models.dev provider key (`anthropic`); `meta-llama` and `meta` are one provider. */
  provider?: string | null;
  harness?: Harness;
  description?: string;
  prompting?: string;
  /** One line of local rules for using the model. */
  note?: string;
  /** For every launch on the model the alias resolves to, however the launch names it. */
  append_instructions?: AppendInstructions;
  default_effort?: Effort | "auto";
  autocompact?: number;
  autocompact_pct?: number;
}

/** Launch overrides for one agent, `[agents.<name>]`. Omitted keys are unset. */
export interface AgentOverlay {
  description?: string;
  /** For the agent on every model. */
  "append-instructions"?: AppendInstructions;
  skills?: AgentSkillsOverlay;
  /** The agents this one is offered. Without `"..."` it replaces the list below;
   * `[]` clears it. No list names an agent twice. */
  subagents?: SubagentItem[];
  /** Replaces the default (the first entry) of the list below and keeps the rest; beside
   * `models` it applies first, then `models` edits the list. */
  model?: string;
  /** An entry, `"..."` for the list of the layer below, or a model dropped from that list. */
  models?: (string | ModelEntry | ModelDrop | "...")[];
  harness?: string;
  effort?: Effort | "auto";
  approval?: Approval;
  sandbox?: Sandbox;
  network?: Network;
  "network-allow"?: string[] | { replace: string[] };
  "network-deny"?: string[] | { replace: string[] };
  "model-invocable"?: boolean;
  "user-invocable"?: boolean;
  tools?: Record<string, ToolAction>;
  "model-policies"?: ModelPolicyRule[];
  /** Categories (`lab`); replaces the profile's list and `[settings]`'s. `[]` turns it off. */
  "cross-family"?: string[];
}

/** `[skills.<name>]`. */
export interface SkillOverlay {
  description?: string;
  "model-invocable"?: boolean;
  "user-invocable"?: boolean;
}

/** One entry in `[settings] disabled-models`. */
export type DisabledModelEntry =
  | { lab: string }
  | { provider: string }
  | { model: string }
  | { "model-glob": string };

/** `[settings]`, in the spellings Mars writes back; omitted when the file has none. Keys unset in the file are omitted. */
export interface Settings {
  targets?: string[];
  models_cache_ttl_hours?: number;
  min_mars_version?: string;
  default_harness?: string;
  default_model?: string;
  default_network?: Network;
  "network-allow"?: string[] | { replace: string[] };
  "network-deny"?: string[] | { replace: string[] };
  tools?: Record<string, ToolAction>;
  harness_order?: string[];
  provider_order?: string[];
  catalog_providers?: string[];
  native_agents?: { harnesses?: string[]; every_agent?: boolean };
  meridian?: {
    fanout?: { agents: string[] };
  };
  "model-policies"?: ModelPolicyRule[];
  /** Categories (`lab`) for every agent, replacing each profile's list. `[]` turns it off. */
  "cross-family"?: string[];
  /** Disabled models (`model`, `lab`, `provider`, or `model-glob`); additive across config files. */
  "disabled-models"?: DisabledModelEntry[];
  /** For every launch, with or without an agent. A package's own `[settings]` never reaches its
   * dependents, so take this from the person's config files only. */
  append_instructions?: AppendInstructions;
}

/**
 * The reading of `mars.toml`: the `[package]` table as any definition reading, the dependencies
 * the package declares in declaration order (one `selectVersion` call per entry), and every
 * other table Mars reads. A table is omitted when empty or absent, and the dependency tables
 * when `fields` is `null`. An entry that breaks a rule is left out with a `dependency.*`
 * diagnostic (an error in `[dependencies]`, a warning in `[local-dependencies]`, which a
 * dependent never installs from).
 *
 * A `mars.toml` with no `[package]` is consumer configuration: `fields` is `null`, there is no
 * error for the missing table, and the dependency tables and every consumer table are read.
 *
 * Each consumer table (`plugin`, `settings`, `models.<alias>`, `agents.<name>`,
 * `skills.<name>`) is read on its own: one that breaks a rule is left out with a
 * `config.invalid` error whose `path` names it (`["models", "a"]`, `["settings"]`), and the others
 * are returned. A refusal (`[settings.tools]` with a `*`, a `min_mars_version` that is not a
 * requirement) is a `config.invalid` error too, the table kept. A key Mars does not read is a
 * `field.unknown` info at its path, as `mars validate` shows it. `settings` is omitted when the
 * file sets nothing in it.
 *
 * Every table is plain JSON, as `frontmatter` is: a TOML datetime is its text, and a value or
 * key JSON cannot hold (an integer beyond ±(2^53 − 1), a `__proto__` key) is left out with a
 * `toml.non-json-value` error at its path (for `plugin`, at the key under it).
 */
export interface ManifestRead extends DefinitionRead<ManifestFields> {
  dependencies?: { [name: string]: DependencyEntry };
  "local-dependencies"?: { [name: string]: DependencyEntry };
  /** `[plugin]`, as written. */
  plugin?: JsonValue;
  settings?: Settings;
  models?: { [alias: string]: ModelAlias };
  agents?: { [name: string]: AgentOverlay };
  skills?: { [name: string]: SkillOverlay };
}

export type Reading =
  | ManifestRead
  | DefinitionRead<AgentFields>
  | DefinitionRead<SkillFields>;

/**
 * Read one file; the package-relative `path` picks the reader. Any path other than
 * `mars.toml`, `config.toml`, `mars.local.toml`, `agents/<slug>.md` or `skills/<slug>/SKILL.md`
 * throws `read.unrecognized-path`, and an argument that is not a string throws `input.invalid`.
 */
export function read(path: "mars.toml" | "config.toml" | "mars.local.toml", text: string): ManifestRead;
export function read(path: `agents/${string}.md`, text: string): DefinitionRead<AgentFields>;
export function read(path: `skills/${string}/SKILL.md`, text: string): DefinitionRead<SkillFields>;
export function read(path: string, text: string): Reading;

// ---------------------------------------------------------------------------------------
// edit
// ---------------------------------------------------------------------------------------

/**
 * YAML for the value of the mapping key whose own column is `indent`, to splice right after
 * `key:`.
 * - A scalar is one line with no leading newline: splice it after `key: `.
 * - A non-empty collection starts with `\n`, and its children sit at column `indent + 2`:
 *   splice it right after `key:`. An empty one is the one-line `[]` or `{}`.
 * - The output never ends in a newline.
 * - Strings are plain only when they are a safe word; everything else, every multi-line
 *   string included, is JSON double-quoted. Keys follow the same rule.
 *
 * Floats of any finite magnitude are written so both YAML parsers read the same number
 * (`1e+300`). Throws for an integer beyond ±(2^53 − 1), NaN, Infinity, a lone surrogate, and a
 * mapping key written as more than 1024 characters (YAML's limit for an implicit key).
 */
export function emitValue(value: JsonValue, indent: number): string;

/**
 * The full frontmatter block between the `---` fences for these top-level pairs, in order,
 * ending in exactly one newline (`""` for no keys). Mapping keys keep the order given
 * (a JavaScript object lists integer-like keys such as `"1"` first, whatever order they
 * were set in). Throws for a duplicate key, a key over 1024 characters, and a lone surrogate.
 *
 * Do not call it on a reading that has a `yaml.non-json-value` diagnostic: the keys the
 * reading left out (tags, non-string keys, out-of-range integers, `__proto__`) are not in
 * `frontmatter`, so the block would silently drop them from the file.
 */
export function rewriteBlock(frontmatter: [string, JsonValue][]): string;

// ---------------------------------------------------------------------------------------
// vocabulary
// ---------------------------------------------------------------------------------------

export type NativeEntry =
  | { kind: "tools"; tools: string[] }
  | { kind: "scoped-tools"; unscoped: string[]; scoped: string[]; note: string }
  | { kind: "absent" }
  | { kind: "no-switch"; note: string };

export interface Vocabulary {
  capabilities: { name: string; aliases: string[] }[];
  /** Per host (`claude`, `codex`, `opencode`, `pi`, `antigravity`, `meridian-flow`): capability → native tools. */
  natives: { [host: string]: { [capability: string]: NativeEntry } };
}

export function vocabulary(): Vocabulary;

/** Known authored tool keys and how Mars can lower them. Throws `input.invalid` for unknown hosts. */
export function toolCatalog(host: Host): ToolCatalog;

export interface ToolCatalog {
  capabilities: {
    name: string;
    aliases: string[];
    /** Null means Mars has no row. A row of kind "absent" has no native tool to write. */
    native: NativeEntry | null;
    /** Whether Mars can lower a scoped rule for this capability, not a guarantee of enforcement. */
    takesPattern: boolean;
  }[];
  /** Human-readable syntax for a scoped capability. */
  patternSyntax: string;
  /** The key for the default action on tools not otherwise named; it takes no pattern. */
  wildcard: "*";
  mcp: {
    /** Human-readable syntax for the authored MCP reference. */
    syntax: string;
    support:
      /** `singleToolAcrossServers`: whether an `allow` can name one tool on every server,
       * with `*` for the server. A deny or an ask can on every `per-reference` host. */
      | { kind: "per-reference"; singleToolAcrossServers: boolean }
      | { kind: "no-name"; note: string }
      | { kind: "ungated" };
  };
}

// ---------------------------------------------------------------------------------------
// project
// ---------------------------------------------------------------------------------------

export type Host = Harness | "meridian-flow";

/** One rule's lowering on a host. */
export interface ProjectedRule {
  /** The rule as given, in the shape `read` reports it, but with `load` and `defer` as `allow` on
   * every host except `meridian-flow` (`note` says so). `origin` is the input's, `"profile"` when it gave none. */
  rule: ToolRule;
  /**
   * `known`: Mars names the tool; `absent`: the host has no such tool; `unknown`: Mars cannot
   * name it (the host has no switch for it, Mars has no row, or it is not a tool Mars knows),
   * with the reason in `note`; `unscopable`: the rule has a pattern and the host's tool takes
   * none. `null` for `*`, which names no tool.
   *
   * On `meridian-flow`, `mcp(...)` rules and MCP wire tokens name the tool as `mcp(server/tool)`
   * (any `*` as written, and `_` for each character other than an ASCII letter, a digit, `_` or `-`),
   * with or without an allow-list. A name with an empty part (`mcp__server__`) is `unknown` with a `note`.
   * A rule on an MCP call's parameter is `known` there and on `claude`, and `unknown` elsewhere.
   */
  status: "known" | "absent" | "unknown" | "unscopable" | null;
  /** The permission names the rule keeps. Empty for a gap, and when a stricter rule won every name. */
  native: string[];
  /** The unscoped tool names behind `native`. Empty for a rule on an MCP call's parameter, which makes no tool
   * available and removes none. */
  native_tools: string[];
  /** Why the rule is not applied as written: the gap's reason, the overlap with a stricter rule, or a
   * `load` or `defer` this host is given as `allow`; joined with `; `. */
  note: string | null;
  /** The stricter rule (`deny bash`) that wins every call or name this rule has. */
  covered_by: { action: ToolAction; key: string } | null;
}

export interface ToolProjection {
  host: Host;
  /** What a tool no rule names gets: the strictest `*` rule's action, or `null` without one.
   * `"load"` and `"defer"` only on `meridian-flow`. */
  default: ToolAction | null;
  /** In the order given. */
  rules: ProjectedRule[];
  /** The native names that end up with each action, after stricter rules win shared names. A name in
   * `load` or `defer` is a grant although it is not in `allow`; both lists are empty except on
   * `meridian-flow`. MCP names (`mcp(github/*)`) can overlap across the lists: see the README. */
  allow: string[];
  load: string[];
  defer: string[];
  deny: string[];
  ask: string[];
  /** Rules on one parameter of an MCP tool's calls, as `mcp(server/tool(parameter:value))`: refuse a call that
   * `matchMcpCall` matches, whatever the lists above say of its tool. They are in none of those lists.
   * Empty except on `meridian-flow`. */
  deny_calls: string[];
  /** The same for `ask`. */
  ask_calls: string[];
  /** Every allow, load, defer and ask rule's names before conflicts were resolved: what an allowlist keeps available. */
  available: string[];
}

/**
 * Lower tool rules (an Agent's `tools` as `prepare` reports it) onto a host, the way `mars sync`
 * does for a harness. Throws `input.invalid` for an unknown host, a rule that does not parse or a
 * `load` or `defer` with a pattern, or a grant on an MCP call's parameter.
 * A consumer must refuse a rule whose `status` is `unscopable` or `unknown` rather than read only
 * `allow`/`load`/`defer`/`deny`/`ask`: an unscopable `read(src/**): deny` leaves `allow: ["read"]` granting every read.
 * When a tool is in both `available` and `deny`, `deny` wins.
 */
export function project(rules: { /** A capability, or a whole key such as `bash(git *)` or `Bash(git push:*)` when `pattern` is absent. */ capability: string; pattern?: string | null; action: ToolAction; origin?: ToolRule["origin"] }[], host: Host): ToolProjection;

/**
 * Whether one MCP call matches `rule`, an entry of `deny_calls` or `ask_calls`, as Claude Code matches it.
 * `tool` is the call's real `server/tool`; another tool is `false`. `input` is the call's arguments, an object:
 * `{}` when it has none. A parameter that is absent or `null` never matches. Throws `input.invalid` for a rule
 * with no parameter, an unreadable `tool` or an `input` that is not an object; refuse the call then.
 */
export function matchMcpCall(rule: string, tool: string, input: Record<string, unknown>): boolean;

/**
 * Match a concrete simple command, skill name, or MCP `server/tool` key. Capability names
 * accept Mars aliases. For MCP, the server is everything before the first `/` and the tool is
 * the rest, so a tool name may contain `/`. Both sides are compared with `_` for each character
 * other than an ASCII letter, a digit, `_` or `-`, so pass the call's real names; a `*` in the pattern matches any characters of
 * either name (`github/delete_*`). Returns undefined for inputs without a defined meaning,
 * including path scopes, nonliteral skill patterns, invalid MCP patterns and those with a parameter, and MCP subjects
 * with a segment that is empty or holds a `*`.
 */
export function matchToolPattern(capability: string, pattern: string, subject: string): boolean | undefined;

// ---------------------------------------------------------------------------------------
// prepare, inspect, normalize
// ---------------------------------------------------------------------------------------

export type Dialect = "claude" | "agent-skills" | "codex" | "opencode" | "cursor" | "mars-native";

/** A foreign dialect a root is read as, and why: `prepare` classifies with it, `inspect` reports it. */
export interface DialectChoice {
  dialect: Dialect;
  evidence: {
    source: "declared" | "predicted";
    /** The files that decided a predicted dialect; empty for a declared one. */
    paths: string[];
  };
}

export type Classification =
  | { kind: "schema-1" }
  | { kind: "schema-newer"; schema: number }
  | { kind: "invalid" }
  | ({ kind: "foreign" } & DialectChoice)
  | { kind: "marketplace" }
  | { kind: "empty" };

export type ChangeRecord =
  | { kind: "none" }
  /** The file has no source: `normalize` wrote it (a package's generated `mars.toml`). */
  | { kind: "generated" }
  | { kind: "fully-rewritten" };

export interface PreparedManifest {
  /** Absent for a generated manifest. */
  source_path?: string;
  output_path: string;
  normalized_bytes: Uint8Array;
  reading: ManifestRead;
  change: ChangeRecord;
}

export type PreparedDefinition = {
  slug: string;
  source_path: string;
  /** `skills/<slug>/SKILL.md` or `agents/<slug>.md` for a Claude-shaped source. */
  output_path: string;
  normalized_bytes: Uint8Array;
  change: ChangeRecord;
} & (
  | { kind: "agent"; reading: DefinitionRead<AgentFields> }
  | { kind: "skill"; reading: DefinitionRead<SkillFields> }
);

/**
 * An MCP server translated from a foreign plugin, written as `mcp/<name>/mcp.toml`. The staged
 * `mcp/<name>/mcp.toml`, not this list, is what `mars sync` installs from.
 */
export interface PreparedMcpServer {
  name: string;
  /** The file that declared it (`.mcp.json`, `.claude-plugin/plugin.json`). */
  source_path: string;
  output_path: string;
  /** The rendered `mcp.toml`. */
  normalized_bytes: Uint8Array;
}

export interface Prepared {
  classification: Classification;
  manifest?: PreparedManifest;
  definitions: PreparedDefinition[];
  /** A Claude plugin's `.mcp.json` and `plugin.json` servers, translated (`mcp.*` diagnostics report the rest). Absent when empty. */
  mcp_servers?: PreparedMcpServer[];
  payload: { source_path: string; output_path: string }[];
  /** What `selectItems` reads of this package; pass this result to it whole. */
  selection: SelectionFacts;
  /**
   * Package-level findings by source path: what discovery and translation met and could not
   * convert (`skill.*`, `agent.*`, `import.*`). A file's own reading diagnostics are on its
   * `reading`. `manifest.version-missing`, `skill.name-invalid` and `skill.description-too-long`
   * are `info`: nothing the author wrote is lost. `skill.name-mismatch` no longer exists;
   * `check` reports `definition.name-mismatch` for every dialect: `warning` for an Agent, whose
   * file name is its name, `info` for a skill.
   */
  diagnostics: { [sourcePath: string]: Diagnostic[] };
  /**
   * What translating a foreign package changed in each file, by source path: the keys it
   * dropped, moved or repaired (skill tool rules, Claude-only keys, a repaired `description`, a
   * key set aside under `harness-overrides` or dropped). A change coded `field.restriction-lost`
   * means a restriction (a `deny` or `ask` tool entry, `permission`, `sandbox`, `approval`) was
   * dropped or moved, so the agent is less restricted than its file says; a caller reports
   * these every time. A file changed when its `change.kind` is not `none` or `generated`.
   * Absent when empty.
   */
  changes?: { [sourcePath: string]: Diagnostic[] };
}

/**
 * Reads one root held in memory: classify it, select its definitions, translate a foreign
 * package, and read each result. This is the supported way to read a single
 * package, a consumer's `.mars-src` (`"authored-local"`) or a project directory (`"project"`,
 * where a `mars.toml` with no `[package]` is consumer configuration) without choosing items;
 * `normalize` is `prepare` plus a selection, a generated `mars.toml` and provenance. Throws for
 * an unrecognized `context` or `declaredDialect`.
 */
export function prepare(input: {
  files: Map<string, Uint8Array>;
  context?: "package" | "authored-local" | "project";
  declaredDialect?: Dialect;
}): Prepared;

/**
 * What a package's files say is wrong with it, wherever it runs: every finding `mars check`
 * reports about an Agent, a skill or `mars.toml`, except those about a harness target or an
 * older Mars. (`mars check` also reports the `requires-mars` floor, hooks, plugin output, model
 * aliases, harness field loss and a package with nothing consumers can receive, so it can fail a
 * package this accepts.)
 * A level says what the author loses: an `error`, that it won't load or install; a `warning`,
 * that something written won't take effect; an `info`, that nothing written is lost. Show errors
 * and warnings by default, and info on request.
 *
 * Takes `prepare`'s input plus the dependencies, and prepares the root as `prepare` does. Throws
 * `input.invalid` for an unknown key or an unrecognized `context`.
 */
export function check(input: {
  files: Map<string, Uint8Array>;
  context?: "package" | "authored-local" | "project";
  declaredDialect?: Dialect;
  /**
   * The package's whole dependency closure, flat: every package reachable through any
   * `[dependencies]` entry, filtered or not, one entry per source. The key is the name the
   * source has in the `[dependencies]` table that declares it. Each value holds `prepare`'s
   * result for the dependency, as `selectItems` takes a package; only its `selection` is read
   * (`extra_items` is accepted and ignored). A plain object or a `Map`; an unknown key in an
   * entry throws `input.invalid` either way.
   */
  dependencies?: { [name: string]: SelectionPackage } | Map<string, SelectionPackage>;
}): Check;

export interface Check {
  /**
   * Findings in the root's own files, `mars.toml` first and then the paths in lexical order: for
   * each path, what `prepare` returns for the same input plus the check's own, errors first.
   * Dropping the check's own codes leaves what `prepare` returns for the path. A file with an
   * `error` is unusable; an `error` on `mars.toml` makes the whole package unusable.
   */
  diagnostics: { [sourcePath: string]: Diagnostic[] };
  /**
   * `skill-ref.dependency` only: a dependency's own Agent or skill, or its `[package.agents]`, names a
   * skill no package ships. By the dependency's name, then the item's output path in it or `mars.toml`.
   * Not the root's to fix.
   */
  dependency_diagnostics: { [dependency: string]: { [outputPath: string]: Diagnostic[] } };
  /**
   * Dependencies reachable from the root that `dependencies` lacks; `declared_in` is null for
   * the root. While this is not empty the result is not a verdict: no skill ref was judged.
   * Supply them and call again.
   */
  missing_dependencies: { name: string; declared_in: string | null }[];
  /**
   * Dependencies reachable from the root that `dependencies` has but could not be read (their
   * `selection.unreadable` is true: an invalid or newer-schema manifest); `declared_in` is null
   * for the root. While this is not empty the result is not a verdict: no skill ref was judged,
   * because an unreadable dependency may be the one that ships the skill. Its own error is in
   * `prepare`'s result for it.
   */
  unreadable_dependencies: { name: string; declared_in: string | null }[];
}

export type Tree = Map<string, Uint8Array>;

export type Kind =
  | "schema-1"
  | "schema-newer"
  | "marketplace"
  | "plugin"
  | "skill-tree"
  | "invalid"
  | "empty";

export type Checkout =
  | { kind: "sha"; sha: string }
  | { kind: "ref"; name: string }
  | { kind: "default-branch" };

export type PluginSource =
  /** A directory of the marketplace's own tree; `""` is its root. */
  | { kind: "local"; path: string }
  /** A Git repository the caller fetches; `path` roots the plugin inside it. */
  | { kind: "remote"; repository: string; path?: string; checkout: Checkout }
  /** `npm`, `archive`, `command`, or a shape this version does not know. */
  | { kind: "unsupported"; reason: string };

export interface ComponentLists {
  skills?: string[];
  agents?: string[];
  commands?: string[];
  hooks?: boolean;
  mcp?: boolean;
}

/** One marketplace `plugins[]` entry. Pass it back as `hint.plugin.entry` for a fetched tree. */
export interface MarketplaceEntry {
  name: string;
  description?: string;
  version?: string;
  source: PluginSource;
  strict?: boolean;
  lists: ComponentLists;
}

export interface Hint {
  /** Overrides prediction, never a Mars manifest. */
  dialect?: Dialect;
  /** The package root inside the tree. */
  subpath?: string;
  /** Read the root as this plugin of a marketplace (a fetched remote plugin tree). */
  plugin?: { entry: MarketplaceEntry; at_marketplace_root?: boolean };
}

export interface InspectedItem {
  kind: "skill" | "agent" | "command";
  slug: string;
  /** The definition file: `…/SKILL.md`, `agents/x.md` or `commands/x.md`. */
  source_path: string;
  /** The skill's directory, whose files travel with it. */
  skill_root?: string;
  /** Where the definition lands in schema v1; a command is reported and has none. */
  output_path?: string;
  /** A skill's payload files, by source path. */
  payload?: string[];
}

export interface Inspection {
  kind: Kind;
  /** The dialect read, how it was chosen, and the files that decided it. */
  dialect?: DialectChoice;
  /** Other harnesses' copies of the package: found, not read. A `weak` one never decides. */
  also_found: { dialect: Dialect; paths: string[]; weak: boolean }[];
  name?: string;
  version?: string;
  description?: string;
  /** A marketplace's plugins. */
  plugins: {
    entry: MarketplaceEntry;
    at_marketplace_root: boolean;
    /** Items of a plugin in the marketplace's own tree; absent for a remote one. */
    items?: InspectedItem[];
    /** Why the plugin cannot be imported. */
    refused?: string;
    diagnostics: { [path: string]: Diagnostic[] };
  }[];
  /** The items of a plugin or skill tree. */
  items: InspectedItem[];
  /** For `kind: "invalid"`, the manifest's findings under `mars.toml` (`manifest.schema-missing` for a package with no `schema`). */
  diagnostics: { [path: string]: Diagnostic[] };
}

/**
 * What a repository is, before anything is selected. For a remote marketplace plugin: fetch it,
 * then call this on the fetched tree with `hint.plugin` set to the plugin's entry.
 */
export function inspect(input: { tree: Tree; hint?: Hint }): Inspection;

export interface SourceInfo {
  name?: string;
  url?: string;
  requested_ref?: string;
  resolved_commit?: string;
  subpath?: string;
}

export interface Selection {
  /** Marketplace plugin names; absent takes every plugin. */
  plugins?: string[];
  /** Definition source paths by plugin name (`""` for a root that is not a plugin). */
  items?: { [plugin: string]: string[] };
}

export interface NormalizedPackage {
  /** The plugin name, or the package name. */
  id: string;
  provenance: {
    /** The version of the rules that produced these files. */
    translator: string;
    dialect?: Dialect;
    source: SourceInfo;
    marketplace?: { plugin: string; plugin_source: PluginSource };
    selected_items: string[];
  };
  prepared: Prepared;
}

export interface Normalized {
  kind: Kind;
  packages: NormalizedPackage[];
  /** Marketplace-level findings and the reasons a package was left out, by path. */
  diagnostics: { [path: string]: Diagnostic[] };
}

/**
 * Schema v1 packages for a selection. A remote marketplace plugin is fetched by the caller (any
 * `git-subdir` path applied) and normalized as its own tree with `hint.plugin` set to its entry;
 * `source` then describes the fetched repository.
 */
export function normalize(input: {
  tree: Tree;
  source?: SourceInfo;
  hint?: Hint;
  selection?: Selection;
}): Normalized;

/**
 * Whether `version` meets a dependency entry's `version` text: `null` or `"latest"` is any
 * version, `v2` is `>=2.0.0, <3.0.0`, a bare `0.20` is `^0.20`, and a branch or commit pin is
 * met by none. `version` that is not semver throws.
 */
export function satisfies(constraint: string | null, version: string): boolean;

/**
 * Whether `version` meets a package's `requires-mars` / `requires-meridian`, where a bare
 * `0.20` means `>=0.20.0` (not the caret range `satisfies` reads). A requirement that is not
 * one, or a `version` that is not semver, throws.
 */
export function satisfiesRequirement(requirement: string, version: string): boolean;

/**
 * Which ref a package ends at, from every constraint on it and the repository's tags. Settles
 * first (one branch or commit pin wins; two pins, or a pin beside a semver range, throw), then
 * keeps `locked` (`{ locked: true }`) when it meets every range, even if `available` no longer
 * lists its tag (only an upgrade moves a lock), else chooses the newest tag in `available` that
 * meets them. A `latest` (or `null`) constraint allows any tag, so it keeps `locked` too. A tag that is not a version (`nightly`) is ignored, and with none left the result is
 * `untagged`: the default branch. Constraints are `[requester, version | null]` as the manifests spell them
 * (`v2`, `^1.2`, `>=0.5`, a branch, `latest`); see `satisfies` for the grammar.
 */
export function selectVersion(input: {
  available: string[];
  constraints: [requester: string, version: string | null][];
  locked?: string;
}): { pin: string } | { locked: true } | { tag: string } | { untagged: true };

/** An entry's filter and `rename`, as `requests` take them. */
export interface FilterConfig {
  agents?: string[];
  skills?: string[];
  exclude?: string[];
  only_skills?: boolean;
  only_agents?: boolean;
  /** Installed names by the name or path in the package, as `mars.toml` writes them. */
  rename?: { [from: string]: string };
}

/** `mars sync` also drops a hook or MCP server its package does not export, which `selectItems` does not judge. */
export type ItemKind = "agent" | "skill" | "hook" | "mcp-server" | "bootstrap-doc";

/**
 * An item that is not in `Prepared.selection` (a bootstrap document, a hook, an MCP server), found by
 * the caller. An MCP server's `slug` is its name, and its `path` is `mcp/<directory>`.
 */
export interface ExtraItem {
  kind: ItemKind;
  slug: string;
  /** Package-relative, `/`-separated. */
  path: string;
}

/** The part of a prepared package that selection reads (`Prepared.selection`). */
export interface SelectionFacts {
  definitions: { kind: "agent" | "skill"; slug: string; output_path: string; skills: string[] }[];
  /** The manifest's `[dependencies]` entries in declaration order, never `[local-dependencies]`. */
  edges: { name: string; filter: SelectionFilter; rename?: { [from: string]: string } }[];
  uses_providers: string[];
  /** The manifest's `[package.agents]`; absent when empty. */
  agents?: { [name: string]: PackageAgentExtension };
  /**
   * The package could not be read (`prepared.classification` is `invalid` or `schema-newer`), so
   * `definitions` is empty because nothing was read. `check` judges no skill ref against it.
   * Absent when false.
   */
  unreadable?: boolean;
}

export type SelectionFilter =
  | "all"
  | { include: { agents: string[]; skills: string[] } }
  | { exclude: string[] }
  | "only-skills"
  | "only-agents";

export interface SelectionPackage {
  /** The result of `prepare` for this package, as it returned it. */
  prepared: Prepared;
  extra_items?: ExtraItem[];
}

export type Requester =
  /** An entry of the consumer or of `root`, an item of `root`, or a skill ref of one of the root's Agents or skills. */
  | { by: "consumer" }
  /** An entry of this dependency's manifest: its `[package.agents]`, however the dependency is reached, or a `[dependencies]` entry, for which (except for an MCP server) the dependency is reached only through entries with no filter or with `exclude`. */
  | { by: "package"; package: string }
  /** A skill ref of this Agent or skill. */
  | { by: "item"; package: string; kind: ItemKind; slug: string };

export interface SelectedItem {
  /** The package it is from; `null` for an item of `root`. */
  package: string | null;
  kind: ItemKind;
  /** The item's name inside its package. */
  slug: string;
  /** The name to install it under, when a `rename` gives it one. Absent when it is `slug`. */
  name?: string;
  /** An Agent's file, a skill's directory (`.` for a flat skill), a document's, hook's or MCP server's directory. */
  path: string;
  required_by: Requester[];
}

/** A skill ref that no package ships. */
export interface MissingSkill {
  skill: string;
  /** The Agent or skill that names it. */
  agent: string;
  /** Which of the two `agent` is. */
  requesterKind: "agent" | "skill";
  /** Its package; `null` for the root. */
  package: string | null;
  /** `[package.agents.<agent>]` of `package` names the skill, not an Agent of its own. Absent when false. */
  extension?: boolean;
  /** The packages looked in, sorted; the root is not among them. */
  searched: string[];
  /** For a name shaped like a provider's, when no package declares that provider. */
  hint: string | null;
}

/** A name one entry's `rename` gives an item. */
export interface ItemRename {
  /** The package whose manifest has the entry; `null` for the consumer's own (`root`'s included). */
  by: string | null;
  /** The item's package. */
  package: string;
  kind: ItemKind;
  /** The item's name inside its package. */
  slug: string;
  name: string;
}

/** What the packages' `[package.agents]` say about one selected Agent. */
export interface ExtendedAgent {
  /** The Agent's package; `null` for the root's own. */
  package: string | null;
  slug: string;
  /**
   * The layers that edit its skills, lowest first: a package's stands above its dependencies', the
   * root's above all, and of two that don't depend on each other the first in registry order is
   * higher. Absent when empty. The skills in `overlay` go by the names the Agents of `by` use, so
   * rewrite them for the renames as you do the `skills` of an Agent of `by`, then pass the layers
   * to `composeSkills` on top of the installed Agent's own `skills`.
   */
  skills?: { by: string | null; overlay: AgentSkillsOverlay }[];
  /** Every package's text as one layer. Give it to `resolveAppendInstructions` in
   * `dependencyAgentInstructions`, under the name the Agent is installed by. */
  append_instructions?: AppendInstructions;
}

export interface SelectionResult {
  /** In registry order (below), the root first, then each package's own item order. */
  items: SelectedItem[];
  missing_skills: MissingSkill[];
  /** Each `[package.agents.<agent>]` whose Agent no package ships; `package` wrote it (`null`: the
   * root). Absent when empty. */
  missing_agents?: { agent: string; package: string | null }[];
  /** In the order of `items`; only Agents a package says something about. Absent when empty. */
  extended_agents?: ExtendedAgent[];
  /**
   * `selection.duplicate-slug`: two packages (the root counts) install an Agent or skill under the same name.
   * `selection.item-missing` (a warning): a name in one of the consumer's own entries (`root`'s
   * `[dependencies]` or `requests`) that no item of its package has: an `agents` or `skills` name
   * the package does not ship, or an `exclude` name that matches no item by slug or path (an MCP server
   * only by path, `mcp/<directory>`; the message gives it when the name is only a server's). Its
   * `path` is `["dependencies", <package>, "agents" | "skills" | "exclude", <index>]`. A
   * dependency's own entry is not checked, nor is a package `prepare` could not read.
   */
  diagnostics: Diagnostic[];
  /**
   * Every name a `rename` gives an item of the graph, selected or not. An item's first is the one it
   * installs under. The others lead to it too: the Agents of `by` were written to use them. An entry
   * whose value is no name is left out. Absent when empty.
   */
  renames?: ItemRename[];
}

/**
 * The Agents, skills and `extra_items` an install of `root` and its dependencies yields, and why
 * each is selected. `mars sync` also drops hooks and MCP servers by visibility and depth, so Flow
 * and sync are guaranteed to agree only on Agents, skills and bootstrap documents. `{ root, packages }` is the whole call for an
 * imported package: `root` is selected whole, and its manifest entries (`[dependencies]`, with
 * their filters and `exclude`) are applied as the consumer's own requests, so a filtered
 * dependency contributes what its filter names plus the skills the selected Agents and skills name.
 * `requests` holds further consumer entries, in order, for a project whose configuration is not
 * in `root`'s manifest.
 *
 * Pass each package's `prepare` result whole (selection reads `selection`). `packages` holds the
 * dependencies by name in any order; the registry order that skill refs resolve in is computed
 * here (depth first from `root`, then each request, descending manifest entries in declaration
 * order). A package nothing reaches is never selected from. Install each item under
 * `name ?? slug`; choosing between two items with one name is the caller's.
 *
 * Unknown keys throw `input.invalid`, at the top level, in a package and in a request.
 */
export function selectItems(input: {
  requests?: ({ name: string } & FilterConfig)[];
  packages: { [name: string]: SelectionPackage } | Map<string, SelectionPackage>;
  root?: SelectionPackage;
}): SelectionResult;

/** What a hook installs on one target: the schema's own `HookOutput`, as `mars sync` reports it. */
export type HookTargetOutput =
  | {
      kind: "merge";
      /** Finished entries per native event. A native hook's `[]` is kept: it turns that event off. */
      events: { [event: string]: unknown[] };
      /** Unknown events a dependency's native hook lists, left out of `events`. */
      skippedEvents: string[];
      /** Events the target does not list that `unchecked = true` let through. */
      uncheckedEvents: string[];
      /** Events a native hook declares that `[hooks]` also declares: the native hook's replace the generated entries. */
      overrides: string[];
      skips: HookSkip[];
    }
  | {
      kind: "file";
      files: { path: string; content: string }[];
      /** What is wrong with the authored native hook, if anything; it is installed regardless. */
      nativeHookProblem: string | null;
      skips: HookSkip[];
      /** Rendered events whose portable answers do not all carry over to the target. */
      answerLimits: HookSkip[];
    };

/** Something a target does not run. `event` is `null` when the whole target is skipped. */
export interface HookSkip {
  event: string | null;
  reason: string;
}

/**
 * A `hook.toml`'s `[hooks]` table as each target in `targets` (roots such as `.claude`,
 * `.codex`) takes it, from the same render `mars sync` uses. `tokens` fills `${MARS_HOOK_DIR}`
 * and `${MARS_HOOK_TARGET}`; one left out stays as written (`hookTarget` defaults to the
 * target's root). When `diagnostics` holds an error, `targets` is empty. A root with no hook
 * mechanism throws `input.invalid`.
 */
export function renderHooks(
  hookToml: string,
  targets: string[],
  tokens?: { hookDir?: string; hookTarget?: string } | null,
): { diagnostics: Diagnostic[]; targets: { [root: string]: HookTargetOutput } };

// ---------------------------------------------------------------------------------------
// resolve
// ---------------------------------------------------------------------------------------

/** One `[dependencies.<name>]` row of `mars.lock`, as `mars sync` writes it. Urls are the lock's canonical spelling (`github.com/owner/repo`). */
export interface LockedDependency {
  url?: string;
  /** A path dependency's canonical directory. `resolve` refuses paths and never returns it; `mars sync` writes it, so keep it if you store a CLI lock. */
  path?: string;
  /** The folder of the repository the package is in, for a dependency with a `subpath`. Part of the row's source identity: a row without it does not match the dependency. */
  subpath?: string;
  version?: string;
  commit?: string;
  /** The marketplace plugin installed from this source; `url`, `version` and `commit` are then the marketplace's. */
  plugin?: string;
  /** Where the plugin's files came from. Keep this to replay a named plugin from its content tree alone. */
  content?: { url?: string; subpath?: string; commit?: string };
}

/** A fetch `resolve` still needs. Each need is its own key: answer it once. */
export type Need =
  | { kind: "tags"; url: string }
  | { kind: "ref"; url: string; ref: string }
  /** `path: null` is the whole repository. `commit` can be an annotated tag's object id, from a lock Mars 0.34 or earlier wrote. */
  | { kind: "tree"; url: string; commit: string; path: string | null };

export type Answer =
  /** Every tag; the `commit` of an annotated tag is the commit it points at, never the tag object. Order and non-version tags don't matter. */
  | { need: { kind: "tags"; url: string }; tags: { tag: string; commit: string }[] }
  /** A branch, `HEAD` or a commit-as-ref, as a commit. */
  | { need: { kind: "ref"; url: string; ref: string }; commit: string }
  /**
   * The files at `commit` under `path`, repository-relative (`path: null` is the whole repository).
   * It answers every tree need at the same `url` and `commit` whose `path` is inside its own, so one
   * whole-repository answer serves every later need there. A need takes the answer for its own key
   * `(url, commit, path)`, else the one for the nearest folder above it, else the whole repository's;
   * of two answers with one key, the later in the list wins. Files only, a symlink as its target's
   * content; binary files may be left out. An empty `files` map still answers its own tree key.
   */
  | { url: string; commit: string; path: string | null; files: { [path: string]: Uint8Array } | Map<string, Uint8Array> }
  /** The commit or ref doesn't exist. A locked commit that is missing is dropped with a warning; any other is `unavailable`. */
  | { need: Need; missing: true }
  /** Any other error (network, auth, a 5xx, a limit of your own). Always `unavailable`; it never drops a lock. */
  | { need: Need; failed: string };

export interface ResolveDiagnostic {
  /** `warning`: the sync fell short of what was asked; `advisory`: a note that doesn't imply it; `info`. */
  level: "warning" | "advisory" | "info";
  /** Stable code, e.g. `locked-commit-unreachable`, `requires-mars-fallback`. */
  code: string;
  message: string;
}

/** A requester (`"root"` for the root's own `mars.toml`) and the constraint it asked for (`null`: any version). */
export interface ResolveRequester {
  by: string;
  constraint: string | null;
}

export type ResolveFailure = { message: string } & (
  /** No version meets every constraint. */
  | { kind: "conflict"; name: string; requesters: ResolveRequester[] }
  /** Two names for one source, or one name for two sources (`existing` is the one it had first). */
  | { kind: "identity"; detail: "one-source-two-names" | "one-name-two-sources"; names: string[]; source: string; existing?: string }
  /** A pinned or locked version needs a newer Mars or Meridian. `engine` is `"mars"` or `"meridian"`; the first unmet requirement. */
  | { kind: "engine-incompatible"; name: string; requirement: string | null; engine: "mars" | "meridian" | null }
  /** Every candidate version was excluded by its engine requirement. */
  | { kind: "engine-unsatisfiable"; name: string; excluded: { version: string; requirement: string; engine: "mars" | "meridian" }[] }
  | { kind: "engine-requirement-invalid"; name: string; requirement: string; engine: string }
  /** The `engine` version given does not parse. */
  | { kind: "engine-version-invalid"; engine: string; version: string }
  | {
      kind: "plugin";
      name: string;
      detail: "not-a-marketplace" | "not-listed" | "refused" | "choice-needed" | "not-one-package" | "unusable-path";
      plugin?: string;
    }
  | { kind: "subpath"; name: string; subpath: string; detail: "missing" | "not-a-directory" | "traversal" }
  /** A package's manifest is not TOML. */
  | { kind: "unreadable"; name: string; diagnostics: Diagnostic[] }
  /** A fetched package (`declared_in`, or `"root"`) declares a path dependency. */
  | { kind: "path"; name: string; declared_in: string }
  /** A `failed` answer, or a `missing` one that did not come from a lock. */
  | { kind: "unavailable"; need: Need; reason: string }
  | { kind: "bounds"; limit: "packages" | "bytes"; at: string }
  | { kind: "oscillation"; name: string; steps: { version: string | null; commit: string | null }[] }
);

export interface ResolvedDependency {
  /** Where to vendor from: the repository (the marketplace's, for a plugin), at `commit`. */
  url: string;
  commit: string;
  subpath: string | null;
  /** The tag chosen; `null` when untagged or pinned to a ref. */
  version: string | null;
  /** Set for a marketplace plugin: where its files are (another repository, or a folder of the marketplace's own tree). */
  content?: { url: string; subpath: string | null; commit: string };
  required_by: ResolveRequester[];
}

/**
 * Which version of which source, for a whole dependency graph: the rules of `mars sync` without
 * the fetching. Stateless: each call replays the resolution from every answer so far, so keep the
 * list of answers and call again with it grown until the result is not `needs`.
 *
 * - `{ needs }`: every open need on the current frontier (one with no answer), sorted (tags, then refs, then
 *   trees, each by its fields); fetch them in parallel. A later need can depend on an earlier answer, so a call can return needs more than
 *   once. While any need is open the result is `needs`: a failure found after one waits.
 * - `{ resolved }`: `lock` is exactly mars.lock's `[dependencies.<name>]` rows, to store verbatim;
 *   `dependencies` is what to vendor and to hand to `check` and `selectItems`.
 * - `{ failed }`: the first failure; resolution stops there. `message` is the text `mars sync`
 *   prints for it.
 *
 * `refresh` ignores `locked` for the names it lists (`mars upgrade <name>`), or for every name
 * (`"all"`, `mars upgrade`). `engine.mars` judges `requires-mars`; `engine.meridian`, when given,
 * `requires-meridian`. A kept named plugin with a locked `content.url` and `content.commit` needs
 * only its content tree: answer with the local baseline (only `mars.toml` is read, if present).
 * To locate a new or refreshed plugin, answer with the marketplace tree, not the baseline.
 * `bounds.packages` caps the dependencies in the closure; `bounds.bytes` the
 * bytes of the files Mars reads, counted afresh at each restart and checked at the end of each
 * pass. A path dependency is never a need: it is the `path` failure. `supplied` (an edited
 * manifest over a fetched tree) is not supported yet and throws.
 *
 * A malformed argument throws `input.invalid`.
 */
export function resolve(input: {
  /** The root's `mars.toml` text; only its `[dependencies]` matter. */
  root: { manifest: string };
  supplied?: { [name: string]: { manifest: string } };
  locked?: { [name: string]: LockedDependency };
  refresh?: "all" | string[];
  engine: { mars: string; meridian?: string };
  bounds?: { packages?: number; bytes?: number };
  answers: Answer[];
}):
  | { needs: Need[] }
  | { resolved: { lock: { [name: string]: LockedDependency }; dependencies: { [name: string]: ResolvedDependency } }; diagnostics: ResolveDiagnostic[] }
  | { failed: ResolveFailure; diagnostics: ResolveDiagnostic[] };

// ---- Effort and aliases -------------------------------------------------------------------

/** The reasoning levels, lowest first. */
export function effortLevels(): Effort[];

/** The models.dev fields `resolveEffort` reads from a model row. */
export interface ModelsDevReasoning {
  reasoning: boolean;
  reasoning_options?: (
    | { type: "effort"; values: string[] }
    | { type: "toggle" }
    | { type: "budget_tokens"; min?: number; max?: number }
  )[];
}

/** Why a requested level moved; `code` strings are stable. */
export type EffortMoveReason =
  | "model_does_not_reason"
  | "model_levels"
  | "harness_levels"
  | "no_common_level";

export interface EffortResolution {
  /** The level to send; `null` sends no effort. */
  level: Effort | null;
  /** Set when `level` differs from what was requested. */
  moved: { from: Effort; to: Effort | null; why: EffortMoveReason } | null;
}

/**
 * The level to send for `requested` on a model and a host. `requested` is a level, `"auto"` or
 * `null` (both send no effort). `model` is the models.dev row's `reasoning` and
 * `reasoning_options`, or `null` when the model is unknown. A level the model or host does not
 * take moves to the nearest one they share (the nearest on the ladder, a tie going up; never to
 * `none` unless `none` was asked), and `moved` says from what, to what and why. A model that
 * reasons but lists no effort values takes every level, less `none` unless it has a toggle.
 */
export function resolveEffort(
  requested: Effort | "auto" | null,
  model: ModelsDevReasoning | null,
  host: Host,
): EffortResolution;

/** A models.dev model as an alias reads it: `provider` is the models.dev key (`anthropic`). */
export interface ModelRow {
  id: string;
  provider: string;
  /** A row from Mars's own snapshot: `provider` is the display name, so this key is used instead. */
  provider_key?: string | null;
  release_date?: string | null;
  /** Read by `resolveAppendInstructions` alone, to tell which lab made a model. */
  canonical_model_id?: string | null;
}

/**
 * The rows of the providers a project's `catalog_providers` names: the rows `mars models resolve`
 * resolves over, since the CLI narrows models.dev this way before it resolves any alias. Pass
 * every row models.dev lists and the project's `settings.catalog_providers` (`["*"]` keeps every
 * provider); with `undefined` it keeps the providers a project that sets none gets: `anthropic`,
 * `openai`, `google`, `meta`, `deepseek`, `xai` and `openrouter`. A row's provider is its
 * `provider_key`, else its `provider`; `meta-llama` and `meta` are one provider. The rows come back
 * as given. Resolve over the unnarrowed rows and an alias may pick a model from a provider the
 * project does not read (`deepseek`, `sol`).
 */
export function narrowRows(rows: ModelRow[], providers?: string[]): ModelRow[];

/**
 * The id `alias` resolves to among models.dev rows, or `null`: a pinned `model` as written, else
 * the best row an `auto` alias selects. Every `match` glob hits, no `exclude` glob hits,
 * `provider` matches when given, `-latest` ids are skipped, then the newest `release_date`, the
 * shorter id and alphabetical order break ties. The code `mars models resolve` runs.
 */
export function resolveAlias(rows: ModelRow[], alias: ModelAlias): string | null;

/**
 * Every id `alias` accepts, in `resolveAlias`'s order (newest first). A pinned `model` comes
 * first, then the rows `match`, `exclude` and `provider` select (a pinned alias with `match` and
 * no `provider` takes the provider its model id names). A pinned alias with no `match` accepts
 * its `model` alone.
 */
export function aliasCandidates(rows: ModelRow[], alias: ModelAlias): string[];

/**
 * `resolveAlias` for each alias of a parsed manifest's `models`, keyed by alias name in file
 * order: the id, or `null` when an `auto` alias selects nothing. A manifest with no `models`
 * gives `{}`.
 */
export function resolveAliases(
  manifest: { models?: { [alias: string]: ModelAlias } },
  rows: ModelRow[],
): { [alias: string]: string | null };

/** A config file: what to call it in a piece's `file`, and the tables `read` returned for it. */
export interface ConfigLayer {
  file?: string;
  settings?: Settings;
  models?: { [alias: string]: ModelAlias };
  agents?: { [name: string]: AgentOverlay };
  /** Any other key of the reading; not read. */
  [other: string]: unknown;
}

export interface AppendInstructionsLaunch {
  /** Lowest first: user, project, local. `{ file, ...read("mars.toml", text) }` is one. */
  layers: ConfigLayer[];
  /** An alias or a model ID, as `mars build launch-bundle --model` takes it. Left out, the
   * harness picks the model: only the texts that don't depend on it apply. */
  model?: string | null;
  /** `model` is an ID even where an alias has the same name (`--literal-model`). */
  literalModel?: boolean;
  agent?: {
    /** The name `[agents.<name>]` goes by. */
    name: string;
    /** What to call the profile in a piece's `file`. */
    file?: string;
    /** The `fields` that `read` returned for the profile. */
    fields?: Partial<AgentFields> | null;
  } | null;
  /** The `[models]` of the installed packages, the first package to define an alias winning.
   * Their texts are reported as from `mars.lock`. */
  dependencyAliases?: { [alias: string]: ModelAlias };
  /** What the installed packages' `[package.agents]` append, by installed agent name
   * (`ExtendedAgent.append_instructions`). It stands below every layer's `[agents.<name>]`, which can
   * splice, replace or clear it, and is reported as from `mars.lock`. */
  dependencyAgentInstructions?: { [agent: string]: AppendInstructions };
}

/** One text a launch appends, as the launch bundle's `append_instructions` holds it. */
export interface AppendInstructionPiece {
  /** `settings` is `[settings] append_instructions`; `settings-model-policy` is a rule in
   * `[[settings.model-policies]]`. `package` is a package's `[package.agents.<name>]`; `overlay` is
   * `[agents.<name>]`. */
  source:
    | "settings"
    | "alias"
    | "package"
    | "overlay"
    | "settings-model-policy"
    | "profile-model-policy"
    | "overlay-model-policy";
  /** The alias, the agent, or the model or pattern the entry or rule names; `settings` has none. */
  name?: string;
  file?: string;
  text: string;
}

/**
 * An Agent's skills with the `skills` tables above it applied, lowest first: the packages'
 * (`ExtendedAgent.skills`, renamed), then each config file's `agents.<name>.skills`. `base` is the
 * profile's `skills` (`null` for none); `load` and `available` compose apart. A list that breaks a
 * rule of `AgentSkillsOverlay`, or an unknown key, throws `input.invalid`.
 */
export function composeSkills(
  base: AgentFields["skills"] | null,
  layers: AgentSkillsOverlay[],
): AgentFields["skills"];

/**
 * One model of `ComposedAgent.models`. A `match`-less entry names an alias, else a model ID, as a
 * `models` entry does; `"alias"` and `"id"` come from an Agent's older `model-policies` rules.
 */
export interface ComposedModelEntry {
  model: string;
  /** Unset for a `models` entry. A `"glob"` entry is a `model-glob` rule: it names no model to
   * run, and only sets what a model it matches runs with. */
  match?: "alias" | "id" | "glob";
  /** The effort the rules about this model ask for, highest layer first: an overlay's entry or
   * rule, then the overlays' `effort`, then the profile's entry or rule. Unset leaves it to
   * `ComposedAgent.effort`; an overlay's `effort` that decides first leaves the profile's entries
   * none. Matched by the name as written: a glob rule counts here only when it matches the name
   * itself, so for a model named by alias, read the `"glob"` entries against the model ID it runs. */
  effort?: Effort | "auto";
  when?: string;
  /** Used only when a caller asks for it: never the default, and no backup. */
  "no-fallback"?: true;
}

/** An Agent with the layers above it applied, as `mars sync` and a launch apply them. */
export interface ComposedAgent {
  /**
   * The list's entries in launch order, then every `"glob"` entry, the overlays' (highest first)
   * above the profile's. The default is the first entry without `"no-fallback"` when
   * `has-default` is true; the others are backups, tried in order.
   */
  models: ComposedModelEntry[];
  /**
   * False when the harness picks the model: an Agent whose `model-policies` name no `model`
   * (its entries are then backups after the harness's pick), a list of only on-request entries,
   * or one the overlays emptied.
   */
  "has-default": boolean;
  /** Why a list that had entries has no default: all are on request, or the overlays dropped
   * them all. `null` otherwise, a harness-picks list included. */
  "lost-default": "on-request" | "emptied" | null;
  /** The highest layer's `effort`; `"auto"` from a higher layer overrides a lower one's level. */
  effort: Effort | "auto" | null;
  skills: AgentFields["skills"];
  subagents: AgentFields["subagents"];
  /** The texts the Agent gets on every model, in order, `"..."` and replacements applied. Join
   * them with a blank line. What a model's entry adds is `resolveAppendInstructions`'s. */
  "append-instructions": string[];
  /** The highest layer's that sets one, else the Agent's; `null` when none does. */
  description: string | null;
  "model-invocable": boolean | null;
  "user-invocable": boolean | null;
  /** The Agent's rules without each key an overlay's `tools` names, then the overlays' rules
   * (`origin: "overlay"`). `[settings.tools]` is not applied. */
  tools: ToolRule[];
}

/**
 * An Agent with the layers above it, lowest first: the packages' `[package.agents.<name>]`
 * (`PackageAgentExtension`, renamed as for `composeSkills`), then each config file's
 * `[agents.<name>]`, as `read` returns them. `base` is the Agent's `read(...).fields`, `null` for
 * none. The code `mars sync` and a launch run, so a caller never composes a layer itself. A table
 * with a key `AgentOverlay` lacks, or a `models` line a config file may not hold, throws
 * `input.invalid`.
 */
export function composeAgent(
  base: Partial<AgentFields> | null,
  overlays: (AgentOverlay | PackageAgentExtension)[],
): ComposedAgent;

/**
 * The texts a launch appends to the prompt, in order: `[settings]`, the aliases that resolve to
 * the model, the agent, then the agent on that model. Join them with a blank line. The code that
 * fills the launch bundle. A `model` that is an ID takes the entries and rules of every alias that
 * resolves to it.
 *
 * `rows` is every models.dev row, not narrowed: the layers' `catalog_providers` is applied here.
 * A model the layers' `disabled-models` covers gets `[]`; an entry reads an alias in
 * `dependencyAliases`, its own layer's `models` and those of the layers before it. An entry for a
 * `provider` is about a route, so check that one with `matchDisabledModels`. Throws
 * `model.unnamed` for an alias that sets no `model` or `match` at any layer.
 */
export function resolveAppendInstructions(
  rows: ModelRow[],
  launch: AppendInstructionsLaunch,
): AppendInstructionPiece[];

// ---- Disabled models, lab rule, and TOML editing ------------------------------------------

/**
 * Mars's glob for alias and policy patterns: only `*` is a wildcard, and case counts. To judge a
 * `disabled-models` entry use `matchDisabledModels`, which also evens out how hosts spell a name.
 */
export function matchModelGlob(pattern: string, text: string): boolean;

/** Minimal catalog row read by `modelLab` and `modelLabs`. */
export interface LabRow {
  id: string;
  canonical_model_id?: string | null;
}

/**
 * Resolve the lab that made `model` using the shared rule: `canonical_model_id` prefix, else
 * unanimous catalog row by bare id, else the lab of the models with the same first word (`grok`),
 * else Mars's own list of first words, else the lab of the models with the same `/` prefix, else
 * the `/` prefix without a leading `~`.
 */
export function modelLab(model: LabRow, rows?: LabRow[]): string | null;

/** Resolve the lab for each row in `rows` in one pass, returning a parallel array. */
export function modelLabs(rows: LabRow[]): (string | null)[];

/** Model facts checked by `matchDisabledModels`. */
export interface DisabledModelTarget {
  /** Model id (bare or prefixed); `model` and `model-glob` match the name after the last `/`. */
  id: string;
  /** Lab that made the model (from `modelLab`/`modelLabs`). */
  lab?: string | null;
  /** Provider the call connects to; an alias's `/` pattern reads it as the `id`'s prefix. */
  provider?: string | null;
}

/**
 * Return every entry in `entries` that disables `model`, in the order given. Case and `.` against
 * `-` don't count, `grok-4` covers `grok-4:free`, and the provider `openai` covers `openai-codex`.
 *
 * A `{ model }` entry disables the model of that name and, when `aliases` has an alias of that
 * name, its pinned `model` and every model its `match` and `exclude` take, on any provider. Such
 * an entry needs `aliases` (`{}` for none) and throws `input.invalid` without them.
 *
 * `aliases` is one table. Call this once per table that applies and add up the results: for a
 * config file's entries, the installed packages' aliases, that file's `[models]` and each lower
 * file's, never a higher one's. Merged, a pin in one would shrink the entry to one version. Mars's
 * built-in aliases are not added.
 */
export function matchDisabledModels(
  model: DisabledModelTarget,
  entries: DisabledModelEntry[],
  aliases?: { [alias: string]: ModelAlias },
): DisabledModelEntry[];

/** One comment-preserving edit applied by `editToml`. */
export type TomlEditOp =
  | { op: "set"; path: string[]; value: JsonValue }
  /** Removes the key, or with `index` one entry of the array at `path`, and its own comments. */
  | { op: "remove"; path: string[]; index?: number }
  | { op: "append"; path: string[]; value: JsonValue };

/**
 * Apply `set`, `remove` and `append` edits to TOML text, preserving comments and every
 * untouched line. Throws `toml.invalid`, `toml.invalid-path`, `toml.null-value`,
 * `toml.integer-too-large`, `toml.non-finite-float`, `toml.type-mismatch`, or `input.*`.
 */
export function editToml(text: string, ops: TomlEditOp[]): string;

/** One `.gitignore` file in a repository or package tree. */
export interface IgnoreFile {
  /** Repository-relative POSIX directory holding this `.gitignore` (`""` for the root). */
  dir: string;
  /** Raw text of the `.gitignore` file. */
  content: string;
}

export interface MatchIgnoredInput {
  /** Covering `.gitignore` files. */
  ignoreFiles: IgnoreFile[];
  /** Repository-relative POSIX paths to check. A trailing `/` checks a directory; all other paths check a file (and every parent directory prefix). */
  paths: string[];
  /** Optional directory prefix at or above which parent rules are not applied (so an item whose own folder is gitignored still evaluates rules for files inside it). */
  scopeRoot?: string;
}

/**
 * Evaluate `paths` against `ignoreFiles` using git's `.gitignore` rules (negations, nested
 * `.gitignore` files, directory-only patterns, parent-directory lockout) with no built-in default
 * ignore list. Returns a parallel boolean array (`true` = ignored).
 */
export function matchIgnored(input: MatchIgnoredInput): boolean[];
