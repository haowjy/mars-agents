# mars-schema

Package data reading, validation, translation and editing without host I/O; the binary
owns filesystem, network, orchestration, consumer config and target lowering. Keep the
crate usable on `wasm32-unknown-unknown`: the CLI and JavaScript callers share its types
and rules, so never add a binary-side copy.

## Reading and preparation

- Route authored definitions through the shared reader. Schema-v1 authored fields are
  strict; foreign definitions go through translation and `set_aside_rejected_keys`
  so an uneditable dependency can still install. Preserve valid entries in `LoweredField`,
  `skill::LOWERED_KEYS`, and network host lists; losing a deny entry can widen permissions.
  Record lost deny/ask tools, disallowed tools, deny hosts and restriction fields as
  `field.restriction-lost` changes, exposed by `Prepared::lost_restrictions`.
- An Agent with no frontmatter is `frontmatter.missing` only where the file is schema 1: `read` and `prepare` of a `schema = 1` package go through `read_authored`. Installed trees and foreign layouts use `read_definition`, because their body-only Agents were valid when written. A consumer's `.mars-src/` and a manifest-less `mars-native` tree are classified `Schema1`, so they are checked like a package.
- Reading leaves a schema-v1 file as written; preparation rewrites only foreign
  definitions. Do not change a dependency's `requires-mars` during preparation: it gates
  whether the dependency can be read.
- A `mars.toml` without `[package]` is consumer configuration, not a package manifest.
  `PrepareContext::Project` reads the project root as a `Package`, or, for consumer
  configuration, `.mars-src` as `AuthoredLocal`. A `[package]` with no `schema` is an error
  (`manifest.schema-missing`), not a package to upgrade.
- `selection` owns installed names: it settles the consumer's and the packages' `rename`s into one
  list, which references follow too. Callers read `SelectedItem::renamed` and `installed_name`, and use
  `slug` only to find the item in its package. A package's `rename`s give a name to one item of a kind
  (first in the file), or a ref to that name would have two answers.
- A skill's `skills` and `subagents` are an Agent's keys, read by the same code. `skill_graph` is the one
  walk of the graph they make: `expand` is what an Agent, a launch or a loaded skill ends up with,
  `reachable` what must stay loadable, `load_cycles` what is wrong. Don't follow `skills` anywhere else
  except `selection`, which walks by package because names aren't settled there. `selection` installs the
  skills a skill names and never the Agents: like an Agent's own `subagents`, one that isn't installed is
  not an error, and no diagnostic says so. `MissingSkill::requester_kind` says whether `agent` names an
  Agent or a skill, which can share a slug.
- `[package.agents.<name>]` lets a package edit another package's Agent. `selection` finds the Agent and
  the skills it adds from the package that wrote it, by the steps an Agent's own refs take, and returns
  the layers in order (`extended_agents`). It applies however the package is reached, as its aliases and
  MCP servers do. The names in those layers are the writing package's, because a rename can still change
  after selection (`set_rename`): a caller renames them, then applies them. `name_list.rs` is the one
  composition of a list of names a layer writes: `skills` in packages and config files, `subagents` in
  config files. Never merge two lists elsewhere. `subagents` stays off `PackageAgentExtension`: whether an
  agent may start others is its user's choice, so a package must not grant it to another package's agent.
  A loaded skill's `subagents` do join the Agent's own: the Agent, or its user, chose to load the skill. The
  user's `[agents.<name>] subagents` applies after that, so `[]` still turns spawning off.
- Prepare before applying consumer filters and renames. Check skill body links against
  the actual installed layout after those choices: preparation cannot know whether a
  target from another package will be installed. Use `selection::select` and its
  `SelectionResult` for Agents, skills and bootstrap documents so callers agree.
- Read consumer dependency entries strictly. A package dependency's conflicting
  filters or `plugin` plus `dialect` warn instead, so a dependent can still sync.
- Payload preparation keeps every packaged file regardless of dialect, omitting only `.git`
  (VCS metadata). `ignore.rs` (`IgnoreRules`, exported to WASM as `matchIgnored`) is the one
  `.gitignore` matcher shared by Mars and JavaScript callers; the binary's `TreeIgnoreFilter`
  wraps it for working-tree discovery, and only `.gitignore` rules decide what is ignored.
- Report wrong-transport MCP server fields as ignored rather than failing the parse,
  so a usable server can still install.

## Field catalog

For a new Agent or skill frontmatter key, add a row to `AGENT_FIELDS` or `SKILL_FIELDS`,
not a separate reader branch. The row is both the dispatch rule and the source of
`fieldCatalog`. Describe the preferred authored shape, not the serialized field or
all accepted shortcuts; the default comes from the reading with the key omitted.
Keep enum spellings and summaries in the list the parser uses. Keep the field
catalog independent of hosts: `toolCatalog` takes the capability vocabulary and
lowering facts from `tool_names`, `tool_natives` and `HostSpec`; `effortOptions`
uses the same host levels as effort resolution. Neither lookup changes what the
reader accepts. A retired key belongs in
`retired.rs`, not in the catalog; a deprecated key still has a reader and a row.
Update the matching `fixtures/catalog/` case and review it as a contract change.

## Resolution

`resolve::resolve` is one pure function over an `Answers` lookup: it decides versions and never fetches, so `mars sync` (answering each lookup as it is asked) and Flow (answering from a map) cannot choose differently. Keep it free of I/O and of any map whose iteration order reaches the result: `BTreeMap` or sorted, so the same answers give the same outcome, restarts included. A tree answer is a `TreeSource` read on demand, never a copy of the files, and `bounds.bytes` counts what is read through it. `Failure::message` is the one formatter of a failure's text; the CLI maps a failure to its own error type and keeps the text. `Answer::Failed(FailedFetch)` says why a lookup failed: a fetch's text, or a wrong `subpath`, which the core reports as `Failure::Subpath` itself, so no answerer rebuilds a failure from a side map. A version chosen before a restart (`Chosen`) and an engine exclusion belong to the `SourceId` they were made for; a kept choice is reused only while it meets every current constraint, and an edge back to a package still being walked is held to its constraint like any other. A path dependency a fetched (git) package declares is a `Failure::Path` the core returns without asking (`path_answer`): its path names its author's disk, so no answerer decides it, and `Answers::path` is asked only for the root's, a path package's and an override's. A new failure kind needs its message there and its mapping in the CLI's `answers.rs`.

`Request::for_everyone` and `Request::stand_ins` are how the CLI keeps what `mars.lock` says for everyone apart from what one machine installs ([why](../../src/lock/.context/CONTEXT.md)); Flow has no machine of its own, so the wire surface sets neither.

`resolve::lookups_ahead` guesses what an upgrade will ask for by walking the locked graph's manifests. It shares the walk's rules (`requests`, `path_answer`, `settle`), so a change to how a constraint or an override becomes a lookup goes there, not in the guess. Nothing may depend on a guess: the walk decides alone.

`resolve::wire` is Flow's JSON surface (the `resolve` export): its `MapAnswers` answers a lookup from the input's list, and an answer with no match leaves the need open. Every kind of answer keeps one per key and the later one in the list wins; a tree need takes the answer for its own `(url, commit, path)`, else the nearest folder above it, else the whole repository's, so the result never depends on the order of `answers`. A new failure kind also needs a `FailureBody` variant there, its type in `npm/@meridian-flow/mars-schema/index.d.ts`, and a `fixtures/resolve/` case: `steps.json` holds a base input and the answers each call adds (file contents as text), `expected.json` the output of every call, rewritten by `MARS_UPDATE_FIXTURES=1`. Flow stores `resolved.lock` verbatim as mars.lock's dependency rows, so a field added to `LockedDependency` reaches its stored data.

For a compatible named marketplace lock with a complete `content` location, the wire resolver
reads only the content tree's `mars.toml`, if present. The CLI still reads the marketplace
listing because its component rules affect installation. Do not use the kept content location
for a fresh version selection (including `refresh`), even if it selects the same marketplace commit.

## Tool projection for Meridian Flow

`load` and `defer` are grants that say when a definition loads, not what is allowed. On a policy that has
not been projected, ask `ToolAction::is_grant` whether a rule permits and `ToolAction::sets_loading`
whether it says how the tool loads, never `== Allow`. `tool_project::project` is the only place they
become `allow`, for every host but Flow, so nothing that reads a projection (the launch bundle, a
native file) meets one; a bundle that held either would need a new `LAUNCH_BUNDLE_VERSION`. They take no
pattern (`ToolAction::accepts`), because a definition loads whole; an MCP key names whole tools.
`strictness` puts `defer` above `load` only to settle an overlap: neither restricts the other, so
compare a project rule with an agent's `'*'` by whether that `'*'` is a grant (`effective_tools`).
Everything that reads an authored rule asks `accepts`, through
`ToolRule::parse` or `ToolRuleMap`.

An MCP server or tool name has one form, Claude Code's (`mcp::underscored`: `claude.ai Gmail` is `claude_ai_Gmail`), given once where a name is read: rules, wire tokens, imports, and the call `match_tool_pattern` is asked about. Every host is written that form and every comparison uses it, by Jimmy's choice, so never convert a name again for one host. Where a harness matches the real name (`agy`), the server is installed under this form instead.

`project_mcp` gives an `mcp(...)` rule or MCP wire token its name on every host. `*` matches any characters in either name. A grant with a `*` in the server is a gap where the host would ignore it (Claude) or open tools the rule doesn't name (OpenCode matches the joined `server_tool`); a deny or ask is written, since it can only refuse more. What Claude's flags match but its agent file ignores is `claude_file_gap` in the binary's `tool_loss.rs`.

On Flow, that name is `mcp(server/tool)` with any `*` as written, whatever the `*` rule says. Flow applies the name with `match_tool_pattern`, so a rule whose name that function could never match gets status `unknown` and a note, because a deny given as `known` would refuse nothing and say so nowhere: `mcp__server__`. Never name Flow's own tools or groups here: Flow decides which of them an MCP grant opens. Overlaps go through `keep_strictest_per_native` and `tool_cover::covered` as on any host, and other hosts' MCP lowering must not change when Flow's does.

A rule on one parameter of an MCP tool's calls (`mcp(server/tool(repo:acme*))`, `ToolRule::is_mcp_parameter`) has the names as its capability and `repo:acme*` as its `pattern`; a wire token with parentheses parses to the same rule. It only restricts, and three things keep it from widening anything: `project_rule` refuses it on every host whose `McpNaming::matches_parameters` is false before the host names the tool; its `native_tools` is empty and `available` skips it, because a launcher keeps the tools an `ask` names; and `tool_cover::closed_parameter` lets `'*': deny` cover an `ask` on a tool no other rule opens. On Flow it is in `deny_calls` and `ask_calls` and never in `deny`, `ask` or `available`. `mcp_parameter.rs` holds what it matches, which is Claude Code's behaviour: change it only with a run of Claude Code, and add the case to `fixtures/match-mcp-call/`. Claude skips a rule it can't read, so whatever it refuses must be an error at parse.

## Models catalog

`models.rs` is the models.dev row (`CachedModel`) and the pure selection over rows
(`auto_resolve_all`, `glob_match`); `disabled_models.rs` is `[settings] disabled-models` (`DisabledModel`), the shared lab rule (`LabIndex`: `canonical_model_id` lab, else the lab of models with the same first word, else `infer_provider_from_model_id`, else the lab of models with the same prefix, else the prefix; `known_lab` stops before that last guess, for whoever must tell two labs apart), and `matching_entries`, exported to WASM as `matchModelGlob`, `modelLab`, `modelLabs`, and `matchDisabledModels`; a `model` entry covers what its name means in the packages (`alias::package_alias`: theirs, or the built-in one unless theirs sets a model or match), in its own config file and in each file below it. It never reads the merged aliases, where a pin would shrink the entry, or a higher file's, where a project would change what the user's entry means. A WASM caller does the same with one `matchDisabledModels` call per table; `alias.rs` is `ModelAlias`, the `[models.<alias>]` table, with `resolve`, `candidates`, `selected` and `covers` (what a `disabled-models` `model` entry naming it disables)
over rows: the binary's snapshot and Flow's rows go through the same code, and the WASM
`resolveAlias`, `aliasCandidates` and `resolveAliases` call them; the CLI's `src/models/` calls the
same methods and holds no copy of the selection. Keep alias rules there. `provider_filter` and
`DEFAULT_CATALOG_PROVIDERS` are the rule that narrows models.dev to a project's `catalog_providers`;
the binary applies it when it reads the snapshot and the WASM `narrowRows` exports it, so a caller
resolving over all of models.dev narrows first.
Providers compare by `catalog_provider_canonical` of the raw models.dev key (`provider_key`), never
by display name: `meta` and `meta-llama` both display as "Meta". Fetching, the snapshot file and the
per-project provider filter are the binary's.

`alias.rs` also holds what a model token names (`name_model`, the provider split, the built-in aliases
below a project's own) and which aliases resolve to a model.

`config_layers.rs` keeps what each config file says about rules and `append_instructions` (`ConfigLayers`):
`match_policies` finds the entries and rules about a model (`model_rules.rs`), and `instructions` orders
the text. The binary's config fold pushes each file into one, and the launch bundle, native files, the
`mars models` views and the WASM `resolveAppendInstructions` all ask it. The binary keeps what it does
with a match (approval, sandbox, effort, network precedence) and the model list. A new place for
`append_instructions` is a step of `instructions`, a `source` in `index.d.ts` and a case under
`fixtures/append-instructions/`.

`model_list.rs` is an agent's one ordered list of models (`ModelList`: the profile's, each config file's
`model` then `models` applied lowest first, the default and roles), and `agent_overlay.rs` is the one fold
of an agent's `[agents.<name>]` layers (`ComposedOverlay`). The CLI builds every list and overlay with
them, and `compose_agent` (the WASM `composeAgent`) runs the same list, fold, `name_list`,
`append_instructions` and `effective_tools` over an Agent's `read` fields and the overlays a JavaScript
caller holds, so no caller composes a layer itself. `composeAgent` has no alias table: an entry's
`effort` comes from `ConfigLayers::match_policies` with the entry's name standing for itself, ranked
as the CLI's `effort_layer` ranks a launch (overlay rules, the overlays' `effort`, profile rules), and
glob rules follow the entries for the caller to match against a model ID. A change to that ranking in
`effort_layer` changes `rule_effort` with it, and a new field of the composed agent is a case under
`fixtures/compose-agent/`.

`effort.rs` is the one effort rule (`resolve_effort`, `harness_levels`): a request moves to the nearest level on the ladder (a tie goes up, set by `TIES_GO_UP`)
the model's row and the host both take, and the move is reported. Both the CLI and the WASM
`resolveEffort` call it; a host's accepted levels come from its `HostSpec`, not from an adapter. A model's
reasoning is `ModelReasoning`: unknown, does not reason, or reasons with whether it can be switched off
and the levels its row names, if any. A model that reasons with no named levels takes the whole ladder,
less `none` when it cannot be switched off; the listing shows the shape, never that set.

## Consumer config

`config.rs` is the one reader of the tables a project's `mars.toml` holds beyond `[package]` and the
dependencies (`Config`: `[settings]`, `[models]`, `[agents]`, `[skills]`, `[plugin]`), and of the
`mars.local.toml` and user `config.toml` the binary builds on it (`read<T>`). `read_consumer` is the
one function that reads a `mars.toml` and returns its refusals (`ConsumerRead`: `[settings.tools]`
with a `*`, an unparseable `min_mars_version`, a table that fails); the CLI's `parse_config` and the
WASM `read('mars.toml' | 'config.toml' | 'mars.local.toml')` (`manifest::read_all`) both call it, and neither repeats a step. It reads
the whole file in one serde pass, and when that fails reads each table alone (`settings`, each
`models.<alias>`, `agents.<name>`, `skills.<name>`), reading `[settings] disabled-models` on its own so a bad value elsewhere in `[settings]` cannot drop it and an invalid entry reports its own path. `toml_patch.rs` (`editToml`) applies `set`, `remove` (a key, or one array entry by `index`) and `append` edits via `toml_edit` while preserving comments and untouched lines. `parse_error` keeps the whole-file error because the CLI refuses the
project's own file whole with that text, line number included; the WASM never shows it. The binary
loads files and maps errors to its own type; the TOML shape, the validations and the unknown-key
notes live here. Do not use `#[serde(flatten)]` in `Config` or anything it nests: `serde_ignored`
cannot see unread keys inside a flattened struct, so a typo would stop being reported.
`manifest::read` (package and dependencies only) stays what dependency preparation uses: a dependent
reads a package's `[models]` and refuses nothing else in its consumer tables, so those must not
become errors of `read`. `read_all` returns every table as `OrderedValue`, built from the typed
table and stripped of `__proto__` keys (`safe_table`), and `[plugin]` through the same
TOML-to-JSON conversion as the `[package]` pairs (`table_pairs`): nothing reaches the WASM
serializer unchecked. A new table of `mars.toml` goes on `Config`, in `read_tables` and
`read_all`, and `fixtures/read/manifest-every-table` gets a case.
Target links (`targets.rs`) stay in the binary: they need its harness registry.

## Checking

`check.rs` is what `mars check` and the WASM `check` report about a package's own files. A rule about an Agent, a skill or `mars.toml` goes there, never in `src/cli/check.rs`. It reports what is true of the package wherever it runs: what a harness target can't express, or an older Mars can't read (the `requires-mars` floor, hooks, lost-in-lowering fields), stays in the binary. Grade a finding by what the author loses: `Error` it won't load or install, `Warning` something written won't take effect, `Info` nothing written is lost. For each path the result is `prepare`'s findings plus the check's own, so dropping the check's codes must leave what `prepare` returns for the path; both runners hold that. A new code is a fixture under `fixtures/check/` and a row in the code lists of both runners.

`check::marketplace` and `check::listed_plugin` are how `mars check` reads a marketplace root: they pick each listed plugin with the resolver's `list_marketplace` and `inspect_listed_plugin`, and the binary checks each one in this tree through `prepare::prepare_plugin`, as installing it reads it. A rule about which plugin `mars add` takes or refuses goes in those, so the check follows it; don't give the check its own reader.

## Launch bundle

`launch_bundle.rs` is the wire contract `mars build launch-bundle` prints and a launcher reads
(its route report is also printed by the agents and models views). Every type derives
`Serialize` and `Deserialize`; the binary builds those same types and keeps no second copy.
`read` checks `version` before reading the rest and refuses any version but
`LAUNCH_BUNDLE_VERSION`, naming the version found and the one supported. When to bump it is
written on the constant: read that before adding, removing or changing a field or an enum value
here or in a type it holds (`ToolRule`, `CoveredBy`, `AppendInstructionPiece`, `NetworkPolicy`,
`Severity`). Reading takes a tool rule as Mars settled it and never parses it as an authored name
(`ToolRule`'s `Deserialize`); `ToolRule::from_wire` parses, for callers that pass rules in.
Every key the command prints has a field here, those the CLI's printer adds included (`root`,
`diagnostics`). Conversions from binary types (routing trace, config scope, layout root) stay in
the binary. Keep the module usable on `wasm32-unknown-unknown`; it has no JS export.

## Compatibility

- Dependency `version` and `requires-mars` / `requires-meridian` use different
  grammars: bare `0.20` is a caret range for a dependency and a minimum for a
  requirement. Keep their parsers distinct.
- `version::keeps_lock` keeps a lock under `PreferLockThenLatest` when every
  semver constraint allows it and it is not excluded (a `latest` request allows
  any version, so an unversioned dependency keeps its lock; `mars upgrade` moves it).
  A lock row that is a bare commit, with no version, is kept too when no constraint is
  a semver range: no tag the repository gains later moves it. It does this without checking whether its tag still exists upstream. This lets a locked
  install replay without listing tags. Every constraint must hold at the chosen ref;
  incompatible pins and a pin beside a range fail.
- Preserve the published read, edit, preparation, selection and hook output shapes,
  including authored spellings and ordered values, across Rust and WASM. The fixtures
  under `fixtures/` exercise both implementations; review changes to expected output
  as contract changes. Keep `serde_json/preserve_order` off: feature unification
  would change the binary's JSON output. Use `OrderedValue` for authored order.
- Keep frontmatter size and nesting limits: YAML scanning grows quadratically with
  nesting, so a size limit alone does not bound parse time. Keep semantic parsing and
  structural scanning distinct when changing YAML handling.

## Config keys

`keys.rs` is the table of gated keys (`GATED`): a key an older Mars ignores or misreads, with
the release that first read it. It lists keys Mars reads today and when they arrived, nothing
about keys it no longer reads. A new gated key is a row and nowhere else; say on the row's
comment what the older Mars does with the key.

A file's version floor is `keys::floor` over the keys it uses, and every caller gets those from
`keys::used(document, Document)`, which walks a parsed `mars.toml`. The uses that live in other
files are the caller's to add as `Used::hook` and `Used::profile_rule` (`check::package_floor`
does, and `mars check` and `mars version` both call it); the consumer reader
(`config::read`) calls `used` with `Document::Consumer`. A gated row is `Gate::Present` (the
key's presence) or `Gate::Rules` (each rule whose key and action the row names).
A key can have several rows, and the floor is the highest that applies: `tools` has one for `deny` and
`ask`, which an older Mars drops, one for a `deny` or `ask` on part of an MCP name, which it takes as a literal, one for a `deny` or `ask` on an MCP call's parameter or a name Mars rewrites, and two for what it refuses: `defer`, and later `load` anywhere or `defer`
on an MCP key. `Gate::Rules` sees the rule's key and its action. A consumer floor is reported only above `MIN_MARS_VERSION_SINCE`, since a Mars older
than that ignores `min_mars_version`.

What a reader does with a key it has no field for depends on the table, nothing else:

- A table of entries (`[settings.tools]`, a profile's `tools`, `[dependencies]`): the key is an
  entry, and a key or value that is not a valid one is an error at its line.
- A table of fields (`[settings]`, `[agents.<name>]`, `[package]`, frontmatter): the key is not
  read and stays in the file. It is one `Info`, `field.unknown`, built by
  `diagnostic::unknown_field`, with the text `unknown_key_message` builds. Don't add a code, a
  level or a text for a particular key; the one exception is `retired.rs`, below.
- A table that refuses what it does not define (a model-policy `override`, a project's
  `hook.toml`): an error that lists the keys it takes.

A value of a key Mars reads stays closed: an unknown value is an error listing what is allowed. The exception is `cross-family`: an unknown category warns once (`cross-family.unknown`) and is kept and ignored so a profile or overlay written for a newer Mars still loads.

`retired.rs` is the one table of keys Mars moved off: (scope, key, anchor on
`docs/config/retired-keys.md`). A reader that meets one emits `field.retired` as a Warning, because
the user loses what it set, often a restriction (`disallowed-tools`, `permission`,
`network_deny`). Delete the module and each key falls back to `field.unknown`, except a
`harness-overrides.flow` block, which becomes a `harness.unknown` Warning and stays a passthrough. Add a key to it
only with the page's entry that says how to fix it. It covers keys of tables of fields and the
`harness-overrides` namespaces; a model-policy `override` refuses what it does not define, so
its retired keys stay an error that lists the keys it takes. A retired key is not a value: a
value of a key Mars reads (`approval: yolo`) is an ordinary invalid value. The spellings of the
Agent deny list (`tool_policy::DISALLOWED_SPELLINGS`) are also read by the translators, so
they live there and `retired.rs` takes the Agent and Skill tool-policy rows from them and from
`skill::tool_keys()`. The other code that names a key from
outside is a translator from another format (`claude/`, `harness_overrides`, `set_aside`).

## Hook translation

A target's hook rules are one row of `hooks/targets.rs`. A hook for a harness with no Claude-shaped hook file is generated: TypeScript for OpenCode and Pi (`hooks/typescript/core.ts` holds Claude's matcher, `if`, exit-code and answer rules), a data file plus a `mars hook run` command for `agy` (`hooks/agy.rs`; the runner is `src/hook_run`, which cannot live here because it runs processes and needs `regex`). The runner is a Rust port of `core.ts`: a change to a rule there is a change to `src/hook_run/logic.rs` and a case in `fixtures/hook-vectors.json`, which both run (`matcher`, `condition`, `decide` and `fire` with a scripted command result; `expectRust` holds the `PreToolUse` permission answers `core.ts` does not use). `src/hook_run/exec.rs` ports `runCommand` and is checked by process-level tests, not vectors. The runner's regex has no look-around, Claude's has: `agy::matcher_problem` reports such a matcher at sync. `DATA_VERSION` is a contract between installs: under Meridian the reader is the `mars` bundled with the `meridian` on `PATH`, not the one that synced, and the runner reads every version up to its own. Bump it only for a change an older reader cannot take, keep reading every older one, and say in the release notes to upgrade the `meridian` on `PATH` first.
