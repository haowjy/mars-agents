# Configuration Reference

## Terminology

- **Project root**: directory containing `mars.toml` and `mars.lock`.
- **Canonical store**: `.mars/`, the full-fidelity compiled output Mars owns.
- **Target sync**: optional copies from `.mars/` into managed target directories, configured by `settings.targets`.
- **`--root`**: points to the project root when you need to override auto-detection.

Mars uses three project files plus an optional user file:

| File | Purpose | Committed? |
|---|---|---|
| `mars.toml` | Dependencies, filters, settings | Yes |
| `mars.lock` | The version of every dependency; below a floor of 0.57.0 also what was installed ([sharing it](#share-marslock-between-machines)) | Yes |
| `mars.local.toml` | Developer-local overrides | No (add it to `.gitignore` yourself; `mars init` doesn't) |
| `~/.mars/config.toml` | Your own `[settings]`, `[models]`, `[agents]` and `[skills]` for every root, in the `mars.local.toml` schema | User-owned |

`~/.mars` is the [user level](../cli/user-level.md)'s folder (`MARS_HOME` moves it), which also
holds its own `mars.toml` and `mars.lock`: a `mars.toml` like a project's, with no `targets`.
Mars 0.40 kept `config.toml` in the platform config folder; for one minor release Mars still
reads it there, with a warning to move it ([From Mars 0.40](../cli/user-level.md#where-its-files-are)).

## Layering and precedence

Mars applies configuration layers in this precedence order:

`user config < mars.toml < mars.local.toml < CLI/command inputs`

Default merge semantics:

- **Scalars / Option values:** higher layer replaces lower layer when present.
- **Maps / tables:** higher layer adds/replaces entries by key.
- **Arrays/lists:** higher layer replaces the full list (including explicit `[]`), except
  `targets` (each layer adds to the layers below, and an empty list adds nothing unless no layer below names `targets`) and the
  permission sets below.
- **Tool rule tables:** `[settings.tools]` and the rule entries of `[agents.<name>.tools]` merge
  by key, `user config < mars.toml < mars.local.toml`: the same key in a higher layer replaces the
  lower entry, and different keys all stay. `Bash`, `shell` and `bash` are one key, and so are
  `bash(git push:*)` and `bash(git push *)`; two spellings of one key in one table fail the load.
- **Permission sets:** plain lists add; `{ replace = [...] }` clears lower entries first. This
  applies only to network allow/deny hosts. See
  [Adding to or replacing a permission list](#adding-to-or-replacing-a-permission-list).

For keyed overlay tables:

- `[models]` overlays merge **field by field** per alias entry; see [Merge Precedence](#merge-precedence).
- `[skills]` is **replace-by-key**. `[agents]` merges **field by field**: a field a higher
  block does not set stays what the lower block set, so a project block that sets only `sandbox`
  keeps the user's `models` and `effort`. An agent's network host sets compose across matching
  entries with the add/replace rule, its tool rule entries merge by key, and its `models`
  compose by [their own rule](#models-in-an-overlay).

### Adding to or replacing a permission list

Two lists are permission lists:
- `network-allow`
- `network-deny`

When more than one place sets one of these lists, Mars combines them. The places, from lowest
to highest:

- Network hosts: user config < `mars.toml` `[settings]` < `mars.local.toml` `[settings]` < agent profile < `[agents.<name>]` overlay < CLI flags

Tool rules are not a permission list: a rule entry replaces the same key, see
[Project-wide tool rules](#project-wide-tool-rules).

A plain list **adds** its entries to what lower places gave:

```toml
# mars.toml
[settings]
network-allow = ["github.com"]

# mars.local.toml
[settings]
network-allow = ["pypi.org"]   # result: github.com, pypi.org
```

To **discard** what lower places gave and use only your entries, write the list inside a
`replace` table. Places above this one still add on top:

```toml
[agents.coder]
network-allow = { replace = ["github.com"] }   # ignores user/project/profile hosts
```

The same in profile YAML frontmatter is `network-allow: {replace: [github.com]}`.

Limits:
- A package's agent profile can't replace a **deny** list (`network-deny`); that is an error.
  Profiles sit above your `[settings]` hosts, so a package could otherwise erase your denies.
  Your own config files and overlays can replace anything.
- CLI flags (`--network-allow`, `--network-deny`) only add.
- An empty plain list (`[]`) adds nothing. `{ replace = [] }` clears the lower entries.

## `mars.toml`

### `[package]` (optional)

Present only in source packages — repos that other projects depend on via `mars add`. Consumer projects that just install agents/skills from external packages do not need this section.

To keep project-local agents and skills without publishing, use `.mars-src/` instead. See [Your own agents and skills](../project-items.md).

```toml
[package]
name = "meridian-base"
version = "1.2.0"
schema = 1
description = "Core agents and skills for meridian"  # optional
authors = ["Example Maintainer <maintainer@example.com>"] # optional; table form also accepted
homepage = "https://example.com/meridian-base"        # optional
repository = "https://github.com/example/meridian-base" # optional
license = "Apache-2.0"                                # optional
requires-mars = ">=0.20.0"                           # optional
requires-meridian = ">=0.15.0"                       # optional

[package.primary]                                     # optional
agent = "lead"
```

| Field | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | Package name, used for dependency resolution |
| `version` | string | yes | Semver version of this package; a missing version warns |
| `schema` | integer | yes | The definition format the package uses: `1`. See [Schema v1](schema-v1.md). A package without it, or with any other number, is refused |
| `description` | string | no | Human-readable description |
| `authors` | string[] or table[] | no | Package authors as `"Name <email>"` strings or `{ name, email }` tables; the first author supplies generated plugin owner metadata |
| `homepage` | string | no | Package or project homepage used in generated plugin manifests |
| `repository` | string | no | Source repository, as an `https://` URL. Generated plugin manifests carry it as written, and `.mars-provenance.json` as a web address, so someone who installed the plugin can find where to report or fix a problem. See [Trace an item to its repository](../publishing.md#trace-an-item-to-its-repository) |
| `license` | string | no | Package license identifier used in generated plugin manifests |
| `requires-mars` | semver requirement | no | Mars versions that can consume this package. A package needs a floor that its keys set: `schema = 1` and `uses-providers` need `>=0.20.0`, `[plugin]` `>=0.19.0`, `[hooks]` in a `hook.toml` `>=0.25.0` (see [Using `[hooks]` in a package](mcp-and-hooks.md#upgrading)), a `deny` or `ask` in `[package.tools]` `>=0.30.0`, a `defer` there or in an agent's `tools` `>=0.56.1`, a `load` or a `defer` on an MCP key in either `>=0.56.8`, a `deny` or `ask` on part of an MCP name (`mcp(github/delete_*)`) in either `>=0.56.11`, one on an MCP call's parameter (`mcp(github/merge(repo:x))`) or on an MCP name with a character Mars turns into `_` (`mcp(claude.ai Gmail)`) `>=0.56.13`, `[package.agents]` `>=0.55.9`, `[package.primary]` `>=0.56.2`, and `skills` or `subagents` in a skill `>=0.56.14`; the highest one wins. `mars check` fails when `requires-mars` is missing or lower and names the key and the line to write. `mars version` writes the floor when the requirement is lower |
| `requires-meridian` | semver requirement | no | Meridian versions that can consume this package; skipped when Mars runs standalone |
| `primary` | table | no | `agent = "lead"` names the agent of this package that people should start in, by its file name without `.md`. A project that adds the package gets it as its default agent, unless a package before it names one ([`mars list --json`](../cli/json-output.md#the-agent-a-project-starts-with)). `[overrides]` in `mars.local.toml` swaps where a package is read from and not its place in the order. It must be an agent the package ships itself, not a dependency's: any other name fails `mars check`, `mars validate` and the package's own sync. A project that installs the package still syncs, and gets no default from it. `primary-agent = "lead"` under `[package]` is the [deprecated](retired-keys.md#package-primary-agent) spelling. See [Name the agent people start with](../publishing.md#name-the-agent-people-start-with) |
| `tools` | table | no | Tool rules applied to each agent this package ships. See [Package tool rules](#package-tool-rules-packagetools) |
| `agents` | table | no | Skills and instructions this package adds to its own or a dependency's agents. See [Extend a dependency's agent](#extend-a-dependencys-agent-packageagentsname) |
| `uses-providers` | string[] | no | The hosts the package expects to supply skills at sync time, such as `["meridian"]`; each is a provider name (`[a-z0-9][a-z0-9-]*`). See [Provided skills and `uses-providers`](#provided-skills-and-uses-providers) |

#### Provided skills and `uses-providers`

A host program (Meridian) can supply skills of its own via `mars sync --provided-root`. They are named `<skill>__<provider>` and recorded in machine-local `.mars/machine.lock`, outside `mars.toml` and `mars.lock`. A package whose agents list such a skill under `skills:` declares the provider so the ref is valid on every machine:

```toml
[package]
name = "my-agents"
version = "0.1.0"
schema = 1
requires-mars = ">=0.20.0"
uses-providers = ["meridian"]
```

A dependency's agent that lists `x__meridian`, when no package ships it:

| `uses-providers` lists `meridian` | `x__meridian` is provided here | Result at sync |
|---|---|---|
| yes | yes | Satisfied, silently |
| yes | no | A `provided-skill-unavailable` warning; `mars validate --strict` fails |
| no | yes | `provided-skill-undeclared`: a warning for a path dependency, which you can edit, and `info` for a git one (shown with `--verbose`); the agent gets the skill here |
| no | no | A `missing-skill` warning: for a path dependency it says to declare `meridian` in `uses-providers`, for a git one to take a release that fixes it |

Sync never fails on a skill ref. `mars check` ignores what is provided here, so it fails an undeclared ref on every machine, naming `uses-providers`.

A skill is provided here when a host's bundle the sync knows ships it (`mars sync --provided-root`, or the bundle an earlier sync recorded in `.mars/machine.lock`), whatever the managed targets take. A sync records the bundle it was given, so a later sync without the flag keeps it while its directory exists. Whether a ref is deferred to a provider reads only the requesting package's own list, never what the machine has provided, so a package means the same everywhere and a typo such as `x__meridain` stays a missing skill. While a host `<host>` is present at sync, the `__<host>` suffix is reserved for that host: the project's own item whose name ends in `__<host>` fails the sync, and a package's or the user level's is left out with one warning (`reserved-host-suffix`); rename the item.

Project-local agents (`.mars-src/`, or a package repository's own items) are checked by sync against what is provided here. A consumer project needs no `[package]` table and no declaration. In a package repository, a ref to a skill that is provided here but whose provider is not listed warns `provided-skill-undeclared`, so the author sees what consumers will hit, and `mars check` (the publish gate) fails naming `uses-providers`. A package that sets `uses-providers` also sets `requires-mars` to a Mars that understands it; an older Mars fails on the requirement instead of not finding the skill. `mars build plugin` never ships a provided skill and reports `provided-skill-unavailable` for an agent that lists a declared provider's skill.

Bare engine versions such as `"0.11"` mean a minimum (`">=0.11.0"`).
Full semver ranges are also accepted. During dependency resolution Mars skips
incompatible releases and selects the newest compatible older release. If no
release is compatible, sync stops before writing. The consumer project's own
`[package]` requirements are hard errors because there is no version to fall
back to. `mars check` validates both fields before publishing.

`--ignore-requires-mars` and `--ignore-requires-meridian` disable the
corresponding check for `sync`, `upgrade`, `add`, and `repair`, and always emit
a warning.

Project-local items are read from `.mars-src/` during sync. With `[package]`, the current package also supplies its own agents and skills as Mars-native `_self` items. `.mars-src` overrides a matching package item before staging; self items then overlay matching dependency destinations after dependency renames. Source-package discovery walks the rooted package tree and includes convention folders named `agents/`, `skills/`, and `bootstrap/` at non-hidden depth up to five levels down, grounded to the shallowest discovered package layer. Two items of one kind and name in one source fail the sync.

### `[plugin]` (optional)

Adding `[plugin]` opts a package into committed plugin builds. Every field is optional:

```toml
[plugin]
dir = "plugin"
name = "meridian-base"
marketplace = "meridian-base"
description = "Core agents and skills for Meridian"
harnesses = ["claude", "codex", "grok", "opencode", "agy"]
```

| Field | Type | Default | Description |
|---|---|---|---|
| `dir` | relative path | `"plugin"` | Mars-owned output directory containing the generated harness trees |
| `name` | string | `[package].name` | Plugin identifier and namespace |
| `marketplace` | string | `[package].name` | Marketplace/catalog identifier used with `name@marketplace` installs |
| `description` | string | `[package].description` | Plugin-facing description |
| `marketplace-repository` | string | unset | Repository that hosts the package (`owner/repo` for GitHub, or an `https://` or `ssh://` URL). Set, the Claude marketplace entry's `source` becomes `{ "source": "git-subdir", "url": <this>, "path": "<dir>/claude", "ref": "v<[package].version>" }`, so a marketplace install serves the release tag instead of `main`. Needs `claude` among the harnesses. |
| `harnesses` | string[] | every supported harness | Harnesses the build serves: `claude`, `codex`, `grok`, `opencode`, and `agy`. Harnesses added in later releases join the default |

`dir` must stay inside the package and cannot be `.`, `..`, a dot directory, or an
`agents`, `skills`, `hooks`, or `bootstrap` source directory. Absolute paths and parent
components are rejected. Pi has no plugin format and cannot be listed.

`name` must satisfy every listed harness. Codex requires lowercase identifiers
made from letters, digits, dots, and hyphens; OpenCode requires an npm-compatible package
name. Claude-compatible names cannot contain spaces, `@`, `:`, or path separators.
Antigravity installs any name without path separators, but lists only strict lowercase
kebab-case names (letters, digits, single hyphens) on its own Marketplace; `agy plugin validate`
warns about any other name.

Config loading preserves the raw `plugin` value and the plugin-only package fields `authors`,
`homepage`, `repository`, and `license` as raw TOML. Defaults and semantic checks run only when building a plugin
or versioning a package that declares `plugin`: output containment, field types, non-empty author
names, plugin and marketplace names for every selected harness, and the selected harness list.
Invalid plugin metadata therefore does not block `sync`, `list`, `add`, `doctor`, or config loading.
`mars check` reports the same validation message as a warning. Config-saving commands keep omitted
plugin defaults omitted and retain authored metadata forms such as
`authors = ["Name <email>"]`; even a non-table value is preserved until plugin validation reports
that `[plugin]` must be a table.

Run `mars build plugin` in the package to rebuild configured output. Running
`mars build plugin --out <dir>` instead writes only the owned output directory, accepts packages without
`[plugin]`, and uses the configured harness list when one exists. An explicit `--out` cannot
resolve to `[plugin].dir`; omit `--out` for that build.

### `[dependencies]`

Each key is the dependency name (the identifier Mars commands use). Each value specifies the source and optional filters.

`mars add` derives the dependency name from the source specifier by default. Example: `mars add haowjy/meridian-base` creates `[dependencies.meridian-base]`.

```toml
[dependencies.base]
url = "https://github.com/haowjy/meridian-base"
version = "^1.0"

[dependencies.dev]
path = "../my-dev-agents"

[dependencies.ops]
url = "https://github.com/acme/ops-agents"
agents = ["deployer", "monitor"]
skills = ["deploy-flow"]

[dependencies.toolkit]
url = "https://github.com/acme/toolkit"
only_skills = true
```

Commands such as `mars remove`, `mars override`, `mars upgrade`, and `mars why` take dependency names, not source URLs. Use `mars list --status` to see the `SOURCE` column and `mars list --source <name>` to filter by one dependency.

#### Source fields

Each dependency must have exactly one of `url` or `path` (not both, not neither).

| Field | Type | Description |
|---|---|---|
| `url` | string | Git URL (HTTPS, SSH, or GitHub shorthand expanded to HTTPS) |
| `path` | string | Local filesystem path (relative to project root or absolute) |
| `subpath` | string | Optional package root under the fetched repo or local path |
| `version` | string | Version constraint for git sources (see [Version Constraints](#version-constraints)) |
| `dialect` | string | Inbound lift dialect: `claude`, `agent-skills`, `codex`, `opencode`, `cursor` (a Cursor repository layout, read for its rules and skills), or `mars-native` (see [Dialect](#dialect)) |
| `plugin` | string | The plugin to install from the Claude marketplace at this source (see [Marketplace plugins](#marketplace-plugins)) |

`subpath` is the explicit escape hatch for monorepo packages and foreign hidden layouts. A package with no agents, skills, hooks, MCP servers, or bootstrap docs at its root (a `subpath` that names an `agents/` folder itself, for example) installs nothing and warns once (`source.empty`); a package that ships `[models.*]` aliases or only names other `[dependencies]` does not. When omitted, Mars discovers from the source root itself and skips dot-prefixed directories. To import a Claude-authored package stored under `.claude/`, set `subpath = ".claude"` and `dialect = "claude"`; the inner `agents/` and `skills/` folders are then discovered normally.

#### Marketplace plugins

A Claude marketplace (a repository with `.claude-plugin/marketplace.json`) publishes several plugins. `plugin = "<name>"` beside `url` (or `path`) installs one of them, and each plugin is its own dependency, package and lock entry:

```toml
[dependencies."skills/document-skills"]
url = "https://github.com/anthropics/skills"
plugin = "document-skills"

[dependencies."skills/example-skills"]
url = "https://github.com/anthropics/skills"
plugin = "example-skills"
```

`mars add https://github.com/anthropics/skills --plugin document-skills` writes the first entry; the dependency is named `<repo>/<plugin>`. A marketplace dependency without `plugin` installs the marketplace's only plugin, wherever its files are; with several plugins it is an error that lists them. The lock records `plugin` and `content` only for a dependency that names its plugin (and `content` for a plugin in another repository), so a lock written before `plugin` existed still describes a dependency that names none. `version` constrains the marketplace's tags and commits like any git dependency; `mars outdated` reports them. With no `version`, the marketplace is first locked at its latest semver tag (`mars upgrade` moves it), and a repository whose tags are product releases (`anthropics/claude-code`) gives that release's `marketplace.json`; the plugin's own files come from the entry's `sha` or `ref` in either case. Pin `version` or a commit to choose another.

The marketplace is read at the root of its source, and the plugin's entry says where its files are:

| Entry `source` | Plugin files |
|---|---|
| `"./<path>"` or `"."` | That directory of the marketplace checkout |
| `{source: "github", repo, ref?, sha?}` | `github.com/<repo>` |
| `{source: "url", url, ref?, sha?}` | That git repository |
| `{source: "git-subdir", url, path, ref?, sha?}` | That repository, rooted at `path` |

A remote repository is fetched at the entry's `sha`, else its `ref`, else its default branch. Mars fetches any git URL a dependency of its own could name, GitHub or not; the shapes that are not git (`npm`, `archive`, `command`) are an error that names the shape. A remote plugin that is itself a marketplace is refused. The entry is third-party text, so a repository that starts with `-`, has whitespace or no recognized form (`https://`, `ssh://`, `user@host:path`) is refused, and only a marketplace read from a local source (a `path` or a `file://` URL) may name a local repository.

`plugin` cannot be combined with `subpath` (the marketplace entry says where the plugin is) or `dialect` (a marketplace plugin is read as a Claude plugin); a `plugin` that is not one name (letters, digits, `-`, `_` and `.`, starting with a letter or digit), one the marketplace does not list, and a source that is not a marketplace are errors that say so (the unknown name lists the plugins).

`mars.lock` records two commits for a plugin whose files live in another repository: the marketplace's (`url`, `version`, `commit`, where every dependency keeps them) and the plugin content's (`content.url`, `content.subpath`, `content.commit`); see Lock File. `mars sync` fetches both locked commits and changes nothing while the marketplace stays at its locked commit and its entry names the same repository and path. `mars upgrade` re-reads the marketplace at its ref, takes the plugin's current source from it and resolves the content commit anew, and reports a plugin whose source moved ("old -> new"). `mars sync --frozen` requires the locked content commit.

Supported source forms in v1:
- GitHub shorthand, `github:` aliases, repo URLs, and tree URLs
- GitLab `gitlab:` aliases, repo URLs, and tree URLs, including subgroup and custom-host forms
- Generic git SSH or `git://` URLs
- Local filesystem paths

Explicitly unsupported in v1:
- archive-download URLs such as `.zip`, `.tar.gz`, or similar
- direct file-download URLs such as `raw` or individual `SKILL.md` links

#### Filter fields

Filters control which agents, skills and hooks from a source are installed. MCP servers come with the source whatever you pick from it, and only `exclude` leaves one out, by its path (see [Dependency filters](mcp-and-hooks.md#declaring-mcp-servers-in-a-package)). Only one filter mode is active at a time.

| Field | Type | Description |
|---|---|---|
| `agents` | string[] | Install only these named agents (include mode) |
| `skills` | string[] | Install only these named skills (include mode) |
| `exclude` | string[] | Install everything except these named items: agents, skills and hooks by name or path, MCP servers by path |
| `only_skills` | bool | Install only skills, no agents. The skills they name in their own `skills` come along, from this package or its dependencies |
| `only_agents` | bool | Install only agents plus the skills those agents name, and the skills those name |
| `rename` | table | Rename mappings (see [Renaming](#renaming)) |

#### Filter mode rules

These combinations are **rejected** at config load and CLI parse time:

| Combination | Reason |
|---|---|
| `only_skills` + `only_agents` | Mutually exclusive |
| `only_skills` + `agents` | Category-only conflicts with include list |
| `only_agents` + `skills` | Category-only conflicts with include list |
| `exclude` + `agents`/`skills` | Can't include and exclude simultaneously |
| `exclude` + `only_skills`/`only_agents` | Can't exclude and restrict category |

When no filter fields are set, all agents and skills from the source are installed (**All** mode).

A filter applies to the entry that declares it. When your entry has no filter, or only an `exclude`, you also get what the package's own `mars.toml` takes from its dependencies: the listed items where its entry lists some, everything but the excluded items where it has an `exclude`, and everything where it has no filter. When you pick items instead (`agents`, `skills`, `only_skills` or `only_agents`), you get only those and the skills those Agents declare; the package's own dependency entries add nothing.

For example, `writing` takes one agent from `base`:

```toml
# mars.toml of the package `writing`
[dependencies.base]
url = "https://github.com/acme/base"
agents = ["proofreader"]
```

Installing `writing` whole installs `proofreader` with it, and nothing else from `base`:

```toml
# your mars.toml
[dependencies.writing]
url = "https://github.com/acme/writing"
```

To leave out an item of `writing` itself, add `exclude = ["editor"]` to its entry: you still get the rest of `writing`, and `proofreader`. `exclude` matches only the items of the package it is on, so to leave `proofreader` out, list the items you want from `writing` instead. If you then want other items from `base`, list them in an entry of your own:

```toml
# your mars.toml
[dependencies.writing]
url = "https://github.com/acme/writing"
agents = ["editor"]

[dependencies.base]
url = "https://github.com/acme/base"
skills = ["style"]
```

An entry for `base` with `exclude = ["proofreader"]` also keeps `proofreader` out, but it installs everything else in `base`, its hooks included. Use it only when you want the rest of `base`. An `agents` or `skills` list on your own `base` entry does not shorten what `writing` takes: you get both lists.

A package's `exclude` narrows only its own entry. It never blocks an item that you or another package asks for, or a skill that an installed Agent declares. Bootstrap documents travel with any requested part of a package. Your `exclude` also keeps an item out when an Agent's skill ref would pull it in.

An `exclude` entry matches an agent, skill or hook by name or by its path in the package (`skills/planning`). It matches an MCP server only by its path, `mcp/<directory>`. If a package ships both a skill and an MCP server called `github`:

```toml
[dependencies.base]
url = "https://github.com/acme/base"
exclude = ["github"]            # drops the skill, keeps the MCP server
# exclude = ["mcp/github"]      # drops the MCP server, keeps the skill
```

If `base` ships only the server, `exclude = ["github"]` drops nothing, and `mars sync` warns with the entry to write.

#### Include mode behavior

When `agents` and/or `skills` lists are provided:

- Only named agents and named skills are installed
- If a named agent's **frontmatter** (the YAML metadata block at the top of the Markdown file) names skills, those are installed too
- So are the skills that an installed skill names in its own [`skills`](skill-compilation.md#skills-and-subagents): `skills = ["release"]` also installs what `release` needs
- A name the source has no agent or skill for selects nothing from it (see [Names that match nothing](#names-that-match-nothing))

#### Names that match nothing

A name in `agents` or `skills` that the source has no item for, or an `exclude` entry that matches no item by name or path, does nothing, so Mars warns about it:

```
warning: skill `deploy-flw` is not in `ops`; check the name in `skills`
warning: `exclude` names `planing`, which excludes nothing from `base`; check the name or path
```

For `exclude` this matters most: the item you meant to keep out is still installed.

A package you install can also list an item that its dependency no longer ships. Mars names both packages, and only a new release of one of them fixes it:

```
warning: agent `proofreader` is not installed: `writing` takes it from `base`, which does not ship it
```

Mars warns on the sync that adds the dependency or changes what it installs, and on every `mars sync --verbose`. `mars.lock` records no filter, so a sync where you only add or change a name that installs nothing stays quiet. After you edit a filter, run `mars sync --verbose` to list every name that matches nothing.

#### `only_agents` behavior

- All agents from the source are installed
- Skills named in those agents' frontmatter are installed, and the skills those name
- Skills that no agent leads to are excluded

### `[local-dependencies]`

Local dependency declarations have the same shape as `[dependencies]`, but are developer-local and are not exported to package manifests.

Use them for private checkouts, local prompt repos, and temporary development wiring:

```toml
[local-dependencies.prompter]
path = "../prompts/meridian-prompter"
```

Rules:

- Same source and filter fields as `[dependencies]`
- Merged into the effective config for local commands
- Not exported when publishing package metadata
- Cannot reuse a name already declared in `[dependencies]`

### `[settings]`

```toml
[settings]
targets = [".claude", ".opencode"]
min_mars_version = "0.50.0"
models_cache_ttl_hours = 24
default-network = "allowlist"
network-allow = ["github.com", "*.github.com", "**.pypi.org"]
network-deny = ["blocked.example"]
# Catalog ingest only. Pins still run if the harness can resolve the provider.
catalog_providers = ["anthropic", "openai", "google", "meta", "deepseek", "xai", "openrouter"]

[settings.native_agents]
harnesses = ["claude"]

```

| Field | Type | Default | Description |
|---|---|---|---|
| `targets` | string[] | unset | Managed target directories copied from `.mars/`. A sync writes and removes only what it recorded in these targets. The next sync removes what Mars installed in a target you take out of the list (as `mars unlink <target>` does) when neither `mars.toml` nor `mars.local.toml` names it, except an output you changed after Mars wrote it: that stays, is no longer tracked, and the sync says which; `mars link <target>` installs it again. Unset, the project's first `mars add` writes it: with `--link`, the apps named; without, the app folders already in the project (`.claude/`, `.codex/`, `.opencode/`, `.pi/`, `.agy/`), unless the file has `[package]`. Any value, `[]` included, is kept by `mars add`, which only adds what `--link` names ([`mars add`](../cli/commands.md#mars-add)). `mars.local.toml`'s `targets` adds to `mars.toml`'s on this machine (`mars link --local <target>` writes it); a target only the local file names has its lock records in `.mars/machine.lock`, not the committed `mars.lock`. `.cursor` is retired: a sync warns (`retired-target`) while it is listed and writes nothing there ([Cursor](retired-keys.md#cursor)) |
| `native_agents` | table | unset | Controls which harnesses receive native agent files (`harnesses`) and whether every agent is written (`every_agent`). Also accepted as `native-agents`. Needs Mars 0.50.0 (older Mars ignores it as `field.unknown`). See [`[settings.native_agents]`](#settingsnative_agents) |
| `min_mars_version` | string | unset | Minimum Mars binary version required for this project, written as `requires-mars` is (a bare `0.30.0` means that or newer, and a range is accepted); a value that does not parse fails the load of every file that holds it. A Mars older than this fails `mars sync` and `mars build launch-bundle` with `[compat-version]` (exit 2) and changes nothing on disk; `mars validate` reports the same error. `--ignore-requires-mars` does not waive it. It applies from the user config too. `mars sync` and `mars validate` warn, once per file, when a key in that file needs a Mars newer than 0.30.0 and the file's own `min_mars_version` is missing or lower; the warning prints the line to write, and Mars never edits the file. Mars before 0.30.0 does not read this key, so a floor of 0.30.0 or lower protects nothing and gets no warning; no key needs more today. A floor of `0.57.0` or higher in `mars.toml` also makes `mars.lock` [the same on every machine](#share-marslock-between-machines) |
| `models_cache_ttl_hours` | integer | `24` | models.dev catalog refresh-after interval, not a read expiry. Stale usable data returns immediately while a background refresh runs; `0` makes every normal command eligible to schedule refresh. |
| `catalog_providers` | string[] | unset | models.dev provider keys this project reads from the shared catalog snapshot (which holds every provider). Unset uses `anthropic`, `openai`, `google`, `meta`, `deepseek`, `xai`, `openrouter`. Set replaces that list. `["*"]` reads every provider. Catalog-only: a pin still works if the harness can resolve the provider, and no alias or agent entry is skipped for it. Where set, `mars models aliases` and `mars models list` hide what is on a provider outside it (`models aliases` ends with a line counting them; `models list --all` shows them). |
| `default_harness` | string | unset | Harness preference after harness_order; must pass the same route assessment. May name `agy`, which is also last in the default order; target scope and caller exclusions still apply |
| `default_model` | string | unset | Project-wide default model token when neither `--model` nor the agent profile or an `[agents.<name>]` layer sets one. It is the agent's default entry, so native copies and `meridian spawn` agree on it. |
| `default-network` | string | unset | Project-wide network mode (`allow`, `deny`, `allowlist`) when no higher policy layer sets one. |
| `network-allow` | string[] or [replace table](#adding-to-or-replacing-a-permission-list) | `[]` | Allowed host permission set. Plain lists add across user/project/local/profile/overlay/CLI; `{ replace = [...] }` clears lower entries. |
| `network-deny` | string[] or [replace table](#adding-to-or-replacing-a-permission-list) | `[]` | Denied host permission set, with the same merge rule. Denies win at enforcement. |
| `tools` | table | `{}` | Project-wide tool denies, written `[settings.tools]`. See [Project-wide tool rules](#project-wide-tool-rules) |
| `harness_order` | string[] | unset | Ordered harness preference for launch-bundle candidate selection, including `agy`; defaults to `claude, codex, pi, opencode, agy`. For one model, a verified harness beats an unverified one (a listing that failed or is missing), so a later harness can beat an earlier one. A harness not listed is still tried after the listed ones; target scope and caller exclusions still apply |
| `provider_order` | string[] | unset | Provider preference for model-first routing tie-breaks, used after model-name matching. Entries are kept as written. `mars models list` warns once for an entry Mars has not seen in its model catalog, a harness probe listing, or a harness's native provider; it only reads probes the listing already loaded. `models resolve`, sync and launch bundles do not check |
| `model-policies` | rule[] | `[]` | Model policy rules for every agent, written `[[settings.model-policies]]`; they apply after an agent's own rules. A higher file's list replaces the lower file's whole list, permissions included, even when its rules only add text ([how to add only text](choosing-models.md#add-instructions-to-every-launch)). See [Model policies](schema-v1.md#model-policies) |
| `cross-family` | string \| string[] | unset | `cross-family` for every agent (known: `lab`; `"lab"` is shorthand for `["lab"]`; `cross_family` is also read). Replaces each agent's profile value; an `[agents.<name>]` `cross-family` replaces it for that agent. `[]` turns it off everywhere. A higher file replaces a lower one's. Unknown categories warn once and are ignored; `true`/`false` warns and is read as off. Needs Mars 0.46.1 (an older one ignores it). See [Turn it off for every agent](choosing-models.md#turn-it-off-for-every-agent) |
| `disabled-models` | table[] | `[]` | Models, labs, or providers that may not run. Each entry sets exactly one of `model` (an alias, which covers every model its `match` and `exclude` take plus its pinned `model`, on any provider; or else a model's name), `lab` (who made the model), `provider` (who the call connects to), or `model-glob` (`*`-only glob matched against the model name after its last `/`; case and `.` against `-` don't count). An alias in a `model` entry covers what the installed packages say it is (or Mars's built-in alias, unless a package's sets a `model` or `match`) plus what the `[models]` of its own file and of each lower one say; a higher file's never changes it. Entries from `~/.mars/config.toml`, `mars.toml`, and `mars.local.toml` add up; there is no order and no exception. A package's `[settings]` cannot set it for dependents. Read on its own so a mistake elsewhere in `[settings]` cannot drop it; an unreadable entry is an error on that file, and a `lab`, `model` or `model-glob` that covers no model Mars knows is a warning. Needs Mars 0.52.0 (an older one ignores it); a `model` entry needs 0.52.1. See [Disable models, labs, or providers](choosing-models.md#disable-models-labs-or-providers) |
| `append_instructions` | string \| string[] | unset | Extra instructions appended to the prompt of every launch, with or without an agent, ahead of a model's and an agent's (also accepts `append-instructions`). A string or list without `"..."` replaces the lower file's text (`""` or `[]` clears); `"..."` stands for it. Read from your own config files only: a package's `[settings]` cannot set it for dependents. Needs Mars 0.52.0 (an older one ignores it). See [Append instructions](choosing-models.md#append-instructions-to-a-model-or-agent) |

`.mars/` is always the canonical compiled store. Target sync is opt-in: if `targets` is not set, a sync creates no target-sync targets; only `mars add` sets it, as described in the `targets` row. `managed_root`, the older spelling of a single target, is [retired](retired-keys.md#managed_root): Mars no longer reads it.

Targets also govern launch permission. `targets = [".codex", ".opencode"]` permits
only those harnesses, regardless of what is installed or logged in. Explicit empty
or generic/path-only targets permit no harnesses. When targets are absent,
routing may discover installed harnesses. Physical target directories are not an eligibility check.

Local targets add to the project's: a machine syncs and may route through every target either file names, and an empty local list adds nothing. With no project `targets`, a local `targets = []` says there are none, as it does in `mars.toml`: nothing is synced and routing is limited to no harness. An explicit `--harness` cannot
expand target permission; a disabled profile/alias preference is skipped.

The host grammar (exact host, IP, `*.x`, `**.x`) and how `deny`, `allow` and an empty `allowlist` treat the host sets are in [Agent profiles: network](agent-profiles.md#network) and [Schema v1](schema-v1.md#network).

Network policy keys in `[settings]` and overlays are `default_network` (or `default-network`),
`network-allow` and `network-deny`; the underscore spellings `network_allow` and `network_deny` are
read too. A package's Agent file ([schema v1](schema-v1.md#network)) takes only the hyphenated
spelling. A network-looking key Mars doesn't read is [an unknown key](#keys-mars-does-not-read)
like any other: a typo such as `network-dney` restricts nothing, and `mars sync` warns about it
in your own `mars.toml` and `mars.local.toml`.

#### Package tool rules: `[package.tools]`

`[package.tools]` acts as if each entry were written in the `tools:` map of every agent the
package ships, and of no other agent. It takes the keys of a profile's `tools:` map
(`bash(pkill -f *)`, `edit`, `mcp(github)`) with the values `deny`, `ask`, `defer`, `load` and `allow`. It
exists so a package states a rule once instead of in every profile.

```toml
[package]
name = "meridian-base"
version = "1.2.0"
schema = 1
requires-mars = ">=0.30.0"

[package.tools]
"bash(pkill -f *)" = "deny"
"bash(killall *)" = "deny"
```

- **A profile's own key wins.** The entry is added only when the profile's `tools:` has no
  key naming the same tool; `bash(pkill -f:*)` and `bash(pkill -f *)` are one key. Beside that,
  the rules combine as in any `tools:` map: the strictest matching rule wins.
- **Installed into the agent.** Sync writes the rules into the installed
  `.mars/agents/<name>.md`, so native files, the launch bundle, `mars agents show` and
  `mars build plugin` all see ordinary profile rules. Editing only `[package.tools]` updates
  the installed agents on the next sync.
- **A project's own package** ships its `.mars-src/` and package-root agents with the rules
  of its own `[package.tools]`. A project with no `[package]` table ships none.
- **Consumers can exempt an agent.** `[agents.<name>.tools]` replaces the same key, as it does
  for a profile's rule.
- **Refused at read:** `*` (an agent's own `'*'` rule is its default), a value other than
  `allow`, `load`, `defer`, `deny` or `ask`, a `load` or `defer` with a pattern (`bash(git *)`), two spellings of one key in the table, and a package without
  `schema = 1`.
- **Older Mars versions** (before 0.30.0) warn `unknown package field `tools` is preserved`
  and install the agents without the rules, exit code 0. Set `requires-mars = ">=0.30.0"`
  so they refuse the package instead; `mars check` fails when a package with a `deny` or `ask`
  in `[package.tools]` does not, and `mars version` writes it. A `defer` needs `>=0.56.1`; a `load`, or a `defer` on an
  MCP key (`mcp(github)`), needs `>=0.56.8`; a `deny` or `ask` on part of an MCP name
  (`mcp(github/delete_*)`) needs `>=0.56.11`, and on an MCP call's parameter `>=0.56.13`.
- **Plugin builds** carry the rules in each agent. `[settings.tools]` stays out of a plugin:
  it belongs to the author's machine. A scoped rule that a plugin target cannot carry is
  reported by the usual lost-restriction lines.

#### Extend a dependency's agent: `[package.agents.<name>]`

A package that builds on another one often has skills that belong on the other one's agents.
`[package.agents.<name>]` adds them, and extra instructions, without copying the agent's file:
the agent keeps following its own package as that changes. Say `creative-writing-skills` depends
on `meridian-base`, which ships `web-researcher` and `kb-lead`:

```toml
# mars.toml of the package `creative-writing-skills`
[package]
name = "creative-writing-skills"
version = "1.4.0"
schema = 1
requires-mars = ">=0.55.9"

[dependencies.meridian-base]
url = "https://github.com/example/meridian-base"
version = "^1.2"

[package.agents.web-researcher.skills]
available = ["...", "creative-research"]

[package.agents.kb-lead]
append-instructions = ["...", "In a story project, record what a chapter establishes with `/story-memory`."]

[package.agents.kb-lead.skills]
load = ["...", "story-memory"]
```

Everyone who installs `creative-writing-skills` gets both agents extended, and nobody else does.
The table takes two keys:

| Key | Type | What it does |
|---|---|---|
| `skills` | table with `load`, `available` or both | Edits that list of the agent's `skills`. `"..."` stands for the list so far, `{ skill = "x", drop = true }` takes `x` out of it, a list without `"..."` replaces it and `[]` clears it. A list you leave out stays as it is. The same lists as in a [config overlay](#skills-in-an-overlay) |
| `append-instructions` | string \| string[] | Text appended to the agent's prompt on every model. `"..."` stands for what other packages append; without it, your text replaces theirs. Write `["...", "your text"]` unless you mean to. `append_instructions` is read too |

Give the agent a skill with `model-invocable: false` when only the agents you name should have it:
their harness's copy stays loadable for them
([`model-invocable`](skill-compilation.md#model-invocable)).

- **Names mean what they mean in your package.** `<name>` and each skill are found as a skill ref of
  your own agents is: your package's own item, then your dependencies', then any other package's. If a
  consumer renames the agent or a skill, the extension follows. A skill you add is installed with the
  agent, even where the consumer picked only some of your items; one the consumer lists in `exclude` is
  not, and the sync warns that the agent runs without it.
- **Several packages can extend one agent.** They apply in dependency order: a package's extension
  goes on top of its dependencies'. Of two packages that don't depend on each other, the one the
  consumer lists first in `[dependencies]` is on top. With `"..."` in both, the agent gets both.
- **Where it ends up.** Sync writes the skills into the installed `.mars/agents/<name>.md` and
  the text into `.mars/machine.lock` (and `mars.lock`, below a floor of 0.57.0), so native files, launch bundles, `mars agents show` and `mars build plugin`
  all have both. (An `.agy` agent file takes no appended text, a package's or a config file's.)
- **Your users have the last word.** Their [`[agents.<name>]`](#agentsname-overlay) applies on top: its
  `"..."` includes what you added, and it can drop a skill or clear the text.
- **A name no package has** changes nothing: `mars check` and `mars sync` warn
  `package-agent.missing`. A skill no package ships is an error in `mars check`, and a
  `missing-skill` warning in the sync that installs it.
- **Older Mars versions** (before 0.55.9) install the agents without the extension. `mars check` fails
  until `requires-mars` is `">=0.55.9"` or higher, and `mars version` writes it.

To change an agent only in your own project, use `[agents.<name>]` instead: it is never
exported. It is also the only place to change which agents another package's agent is offered
([`subagents` in an overlay](#subagents-in-an-overlay)).

### Project-wide tool rules

`[settings.tools]` maps tool keys to `"allow"`, `"load"`, `"defer"`, `"ask"` or `"deny"` for every agent in the
project, and for a launch with no agent. It takes the keys of a profile's `tools:` map
(`bash(pkill -f *)`, `edit`, `read(secret/**)`, `mcp(github)`, `mcp(*/delete_*)`, `mcp(github/merge(repo:acme*))`), with the same normalization.

```toml
[settings.tools]
"bash(pkill -f *)" = "deny"
"bash(killall *)" = "deny"
"bash(git push *)" = "ask"
```

- **One precedence.** Of the rules that match a call, the strictest wins on every harness: deny,
  then `ask`, then `defer`, then `load`, then `allow`. How narrow a pattern is never matters, so a profile's
  `bash(git status *): allow` does not beat a project-wide `"bash(git *)" = "deny"`, and
  `bash: deny` beside `bash(rg *): allow` turns Bash off
  ([what to write for each case](../agent-settings.md#what-to-write)). `*` is refused in `[settings.tools]`,
  naming the file and key: `approval` is already the default for calls no rule matches.
  A package cannot ship `[settings]`; what it can ship is [`[package.tools]`](#package-tool-rules-packagetools),
  which is folded into its agents' own rules and so is a profile rule here, covered by a project-wide
  rule like any other. A
  skill's own tool fields are not affected.
- **Rules on an MCP call's parameter** (`"mcp(github/merge(repo:acme*))" = "deny"`) take `deny` and `ask` only. An
  agent that must be exempt can't write `allow` for the same key; its overlay can turn the rule into an `ask`.
  See [which apps apply them](agent-profiles.md#deny-an-mcp-call-by-its-parameter).
- **Restrict, never widen.** The rules join each agent's own, and an agent keeps every rule it
  wrote. A project-wide `deny` joins every agent. A project-wide `allow` only decides what the
  agent left open, so Mars drops it for an agent that has a `'*'` rule (an allowlist, or
  `'*': ask`): it never gives a tool an allowlist closes, and never quiets a prompt the profile
  asks for. A project-wide `ask` joins every agent too, except an allowlist agent (`'*': deny`):
  there it asks only where the agent allows. For each allow the agent writes, a project `ask`
  that the allow covers joins as written; one that covers the allow, or that Mars cannot compare
  to it, becomes an `ask` on the agent allow's own key (origin `project`). A pattern Mars
  cannot compare (`bash(*--force*)`, anything with a `*` but the last character) puts an `ask`
  on every scoped Bash allow of every allowlist agent, and an `ask` is a refusal in a spawn.
  An `ask` on an MCP call's parameter joins every agent as written: it never opens a tool.
  A project-wide `load` or `defer` is held to the same limit for an agent with `'*': deny` or
  `'*': ask`: it applies only to tools the agent allows. `"mcp(github)" = "defer"` against an agent's
  `mcp(github/create_issue): allow` defers that one tool. It leaves a scoped allow (`bash(git *)`)
  as it is, and an MCP allow that shares only some tools with it: `mcp(*/search)` against
  `mcp(github)`, `mcp(github/*_issue)` against `mcp(github/get_*)`, or a wire
  token (`mcp__github__search`) against an `mcp(...)` key.
  An agent's `'*': defer` or `'*': load` closes nothing, so a project-wide `read = "load"` reaches it.
  No harness Mars writes files for is told when a definition loads, so in `[settings.tools]` these two
  change nothing there beyond permitting the tool ([`load` and `defer`](agent-compilation.md#load-and-defer)).
  Someone who wants one agent widened writes it in `[agents.<name>.tools]`, which names the
  agent.
- **Covered rules stay.** A rule a stricter rule covers by key never applies, as a project
  `bash = "deny"` against a profile's `bash(rg *): allow`, or a profile's own `edit: deny` beside
  `write: allow`. Mars keeps it in the agent's rules and the launch bundle with no native name,
  a `covered_by` and a `note` naming the stricter rule, and `mars validate` prints one `info` line per pair
  (`tool-rule-covered`). Covering is decided only where the keys prove it (the `edit` and `web`
  capabilities cover `write` and `notebook`, `web_search` and `web_fetch`; for `bash`, a literal
  ending in one `*` covers every pattern that starts with it). A pair the keys cannot settle
  (`read(secret/**)` against `read(src/**)`) is not recorded: each harness matches the real call.
- **The same rule in a profile and here is one rule.** A profile that already denies
  `bash(pkill -f *)` and a project that denies the same key give one rule, which keeps
  the profile's origin (`origin: "profile"` in the launch bundle).
- **Exempting one agent.** `[agents.<name>.tools]` is a table of rule entries. An entry replaces
  the same key in the agent's profile and in `[settings.tools]`, for that agent only, and it
  replaces a key the profile adds later too:

  ```toml
  [agents.prober.tools]
  "bash(pkill -f *)" = "allow"   # prober alone may run it
  ```

  Only the exact key is replaced: `bash = "allow"` does not remove a project-wide
  `"bash(pkill -f *)" = "deny"`. An entry's value is `allow`, `load`, `defer`, `deny` or `ask`; its key is any
  profile tool key. The `allowed` and `disallowed` lists of Mars before 0.31.0 are no longer read:
  the table takes rule entries only, so a list fails the load (see
  [Tool lists in `[agents.<name>.tools]`](retired-keys.md#tool-lists-in-agentsnametools)).
- **What is reported.**
  - A project-wide deny that a target's native agent files cannot carry is one line for the
    project in `mars sync`: the rule is named once per target, not once per agent, and
    `--verbose` lists it. Native `.opencode` files carry every deny, scoped ones included. `.claude` files carry whole-tool
    denies (`edit`, `web`) and drop a scoped one such as `bash(git push *)`, and `.codex` and `.pi`
    carry none, so those rules hold there only for launches through Meridian.
  - A restriction every agent must keep belongs here and not in `opencode.json`: an OpenCode
    agent file's rules come after `opencode.json` in OpenCode's order, so an agent that carries
    an allow or `ask` rule decides the tools it names itself (`*` rules, every tool). `mars sync`
    prints one line when the project's `opencode.json` has a `permission` key and such an agent
    exists; see [the OpenCode agent file](agent-compilation.md#opencodeagentsnamemd).
  - `mars check`, `mars init` and the plugin build never apply these rules, since they preview
    or build a package for other projects.

- **Older Mars.** A project that relies on a project-wide rule sets `min_mars_version = "0.30.0"` or higher, so an older Mars fails `mars sync` instead of ignoring the rule. A `defer` needs `"0.56.1"`, and a `load` or a `defer` on an MCP key needs `"0.56.8"`: an older Mars can't read the file. A `deny` or `ask` on part of an MCP name (`mcp(github/delete_*)`) needs `"0.56.11"`: an older Mars reads the `*` as an ordinary character. One on an MCP call's parameter (`mcp(github/merge(repo:x))`) needs `"0.56.13"`.

### User config

`~/.mars/config.toml` (the folder above) takes the sections of `mars.local.toml`
(`[settings]`, `[models]`, `[agents]`, `[skills]`) and is read by every project and by the user
level. It is the lowest layer: `mars.toml` beats it and `mars.local.toml` beats both.

```toml
[settings]
provider_order = ["anthropic", "openai"]
default_network = "allowlist"
network-allow = ["github.com", "*.github.com"]

[agents.coder]
model = "opus"
```

- Merging follows the usual rules: tables replace by key. A higher `[agents.<name>]` block
  merges with the lower one field by field: a field the higher block does not set stays what the
  lower one set, so a project that sets only `sandbox` for an agent keeps the user's `models` and
  `effort`. The network and `tools` permission sets compose (user hosts first), tool rule entries
  merge by key, and `models` composes by the rules [below](#agentsname-overlay).
- An `[agents.x]` or `[skills.x]` entry for something a project doesn't have is skipped without a
  diagnostic.
- A key that belongs to one project is not read from this file: `[overrides]` (it would send
  every project to a local checkout), and `[settings].targets`. Like any
  key Mars does not read, each is an `Info` (`field.unknown`) that `mars validate` shows; none of
  them is a restriction. `min_mars_version` is a restriction, so this
  file's value applies like any other layer's. Every other setting applies, and a value the
  project sets explicitly always beats the user's, including `models_cache_ttl_hours = 24` and
  `model-policies = []`.
- Warnings and errors from the file name it by path.
- Commands read it wherever they read the project's config. `mars build plugin` and
  `mars check` read only `mars.toml`. Outside a Mars project, a command fails to find the
  project before reading any config; `mars build launch-bundle` is the one command that falls
  back to the user file alone when the project has no `mars.toml`.

#### `[settings.native_agents]`

`[settings.native_agents]` (also accepted as `[settings.native-agents]`) controls which harnesses receive native agent files and whether every agent is written or only routing-qualified copies. Both fields are optional and merge field by field across `~/.mars/config.toml < mars.toml < mars.local.toml`:

| Field | Type | Outside Meridian | Under `MERIDIAN_MANAGED=1` | Description |
|---|---|---|---|---|
| `harnesses` | string[] | Every configured harness in `settings.targets` | `[]` | Harnesses that receive native agent files; each must be in `settings.targets`. Applies outside Meridian too when set explicitly |
| `every_agent` | bool | `true` | `false` | When `true`, write every agent (including `mode: primary` and `fanout`) to every listed harness, and copy canonical agents to generic (non-harness) targets. When `false`, write only routing-qualified non-primary non-fanout agents to listed harnesses and withhold agents from generic targets |

Each default is independent of the other field: `every_agent = true` alone under Meridian writes no native agent files until `harnesses` names where (it warns, `native-agents-no-harnesses`, unless a generic target is configured, which receives the canonical copies). Plugin-hosted harnesses whose agents Meridian does not deliver (today: `agy` unless `MERIDIAN_DELIVERS_AGENTS=agy`) always receive every agent regardless of `harnesses` or `every_agent`. See [Emission Control](agent-compilation.md#emission-control).

`[settings.meridian.fanout]` names agents that are launched by `meridian spawn` only: they get no native copy when `every_agent = false`, and `mars agents` reports them with `fanout: true`:

```toml
[settings.meridian.fanout]
agents = ["reviewer", "prober"]
```

The earlier per-agent `fanout:` frontmatter key is gone from schema 1; this list is where that choice lives now, because it is consumer configuration. If a [rename](#renaming) leaves a listed name pointing at no installed agent, or it is the name Mars before 0.54 gave one side of a clash your packages still have (`reviewer__base`), each sync warns (`config-rename-dangle`) with the name to write instead.

### `[agents.<name>]` (overlay)

Overlays are **your project's** policy for an installed agent or skill, layered over the package's text without forking it. They are consumer configuration: they are not part of [schema v1](schema-v1.md), the package files never see them, and a dependency's own `[agents.*]` and `[skills.*]` tables are inert in your project. What a package can export is [`[package.agents.<name>]`](#extend-a-dependencys-agent-packageagentsname), which adds skills and instructions to an agent for everyone who installs the package; your overlay applies on top of it. Available in both `mars.toml` and `mars.local.toml`; a matching local block merges with the project block field by field (the network and `tools` permission sets compose; see [`mars.local.toml`](#marslocaltoml)).

An agent overlay is read when Mars builds a launch bundle and when it writes native agent files. `.mars/agents/<name>.md` keeps the packages' text. A launch bundle applies the overlay to an agent from `--provided-root` too, by its name.

```toml
[agents.reviewer]
description = "Code review specialist"
model = "fast"
harness = "claude"
effort = "high"
approval = "confirm"
sandbox = "read-only"
network = "deny"
network-allow = ["github.com", "*.github.com"]
network-deny = ["uploads.example"]
model-invocable = false
user-invocable = true
model-policies = [{ match = { model-glob = "gpt-5*" }, no-fallback = true }]

[agents.reviewer.tools]
"bash(git *)" = "allow"
read = "allow"
write = "allow"
"mcp(plugin_demo)" = "allow"
agent = "deny"
```

| Field | Type | Description |
|---|---|---|
| `description` | string | Override the description written to native agent files |
| `skills` | table | Edits the agent's `load` and `available` skills. Needs Mars 0.55.9 (an older one ignores it). See [`skills` in an overlay](#skills-in-an-overlay) |
| `subagents` | (string \| table)[] | The agents this one is offered; a subagent with none can't start any. `"..."` stands for the list so far, `{ subagent = "x", drop = true }` takes `x` out of it, a list without `"..."` replaces it and `[]` clears it. Needs Mars 0.55.12 (an older one ignores it). See [`subagents` in an overlay](#subagents-in-an-overlay) |
| `append-instructions` | string \| string[] | Extra instructions appended to this agent's prompt on every model (also accepts `append_instructions`). A string or list without `"..."` replaces a lower layer's text (`""` or `[]` clears); `"..."` stands for the lower layer's text. Needs Mars 0.52.0 (an older one ignores it). See [Append instructions to a model or agent](choosing-models.md#append-instructions-to-a-model-or-agent) |
| `model` | string | Model token or alias for this agent: puts it first as the default and keeps the list below (demoting any previous default to a backup, the same list as `models = ["x", "..."]`). Beside `models` in one table, `model` applies first and `models` then edits the list |
| `models` | (string \| table)[] | The agent's ordered list of models; see [below](#models-in-an-overlay) |
| `cross-family` | string \| string[] | Respects in which a spawned model should differ from its spawner's (known: `lab`; `"lab"` is shorthand for `["lab"]`). Replaces the lower layer's list and `[settings] cross-family`; set `[]` to turn off a profile's setting. Unknown categories warn once and are ignored. Needs Mars 0.46.0 (an older one ignores it) |
| `harness` | string | Harness to target (`claude`, `codex`, `opencode`, `pi`, `agy`) |
| `effort` | string | Effort level: `auto`, `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. See [Effort](schema-v1.md#effort) |
| `approval` | string | Approval mode: `default`, `auto`, `confirm`, `never` |
| `sandbox` | string | Sandbox mode: `default`, `read-only`, `workspace-write`, `danger-full-access` |
| `network` | string | Shell network mode: `allow`, `deny`, `allowlist`; unset follows the sandbox in Meridian and does not affect built-in web tools |
| `network-allow` | string[] or [replace table](#adding-to-or-replacing-a-permission-list) | Allowed host set. Plain lists add; `{ replace = [...] }` clears settings/profile hosts first. |
| `network-deny` | string[] or [replace table](#adding-to-or-replacing-a-permission-list) | Denied host set. Plain lists add; `{ replace = [...] }` clears lower hosts first. |
| `model-invocable` | bool | Override the profile's `model-invocable` |
| `user-invocable` | bool | Override the profile's `user-invocable` |
| `tools` | table | Tool rules. Rule entries (`"bash(git push *)" = "ask"`) replace the same key in the profile and in `[settings.tools]` for this agent; see [Project-wide tool rules](#project-wide-tool-rules). Every key is a rule, so a value other than `allow`, `load`, `defer`, `ask` or `deny` fails the load at that line, and a leftover `allowed`, `disallowed` or `mcp` list fails there. Names follow the profile grammar, and a malformed one (`mcp`, `mcp(`, `*(x)`) fails at load. Native agent files and the launch bundle read the same merged rules. For an MCP grant write `"mcp(server)" = "allow"` or `"mcp(server/tool)" = "allow"`. |
| `model-policies` | table[] | Model policy rules; same shape as the profile's and checked when `mars.toml` loads. They are settings rules, not list entries |

An overlay's `effort`, `approval`, `sandbox` and `network` take the same values as an Agent file, and the file fails to load on any other, at the line of the value: ``mars.toml: TOML parse error at line 5 ... `approval` has invalid value `yolo`; allowed: default, auto, confirm, never``.

An overlay's keys follow [the rules for keys Mars does not read](#keys-mars-does-not-read). The underscore spellings `model_invocable`, `user_invocable`, `network_allow`, `network_deny`, `cross_family` and `append_instructions` are read.

Each `model-policies` rule has a `match` table with exactly one of `alias`, `model`,
or `model-glob`, plus optional `override`, `when` and `no-fallback` fields. Overlay and
settings rules supply conditional settings; only `models` entries (and a profile's older
`model` and concrete rules) make the agent's list. An `override` may set `effort`, `approval`, `sandbox`, `network`, and `append-instructions` (`append_instructions`, requiring Mars 0.52.0; [Mars 0.51 can't read the file](choosing-models.md#if-someone-still-runs-mars-051)), and `network` follows the same
precedence as `sandbox`; any other key, `harness` for
instance, fails `mars.toml` at load. Network host sets are deliberately not valid there. Each setting comes from the first matching source that sets it, and one that leaves it unset passes it on: the overlay's entries and rules, then the profile's, then
settings rules; see [Model policies](schema-v1.md#model-policies) and the profile's
[`model-policies`](agent-profiles.md#model-policies).

`append_instructions` has four places (`[settings]`, `[models.<alias>]`, `[agents.<name>]`, and `models` entries with `model-policies` `override`), which append in that order separated by blank lines; [Append instructions](choosing-models.md#append-instructions-to-a-model-or-agent) shows them together and says which to use. Within one place, a string or list without `"..."` replaces the lower layer (`""` or `[]` clears). A text that is only `...`, spaces around it or not, always stands for the lower layer's text, as a list item or as the whole string; with nothing below it adds nothing. For an agent, the lowest layer is what packages append with [`[package.agents.<name>]`](#extend-a-dependencys-agent-packageagentsname), so `["...", "extra"]` keeps it and `""` clears it. `...` twice in a list, or anywhere in a package profile, is an error; inside a longer text it is literal. Alias text comes from every alias that currently resolves to the chosen model (including full model IDs and `--literal-model`), in alphabetical order of alias name with duplicates dropped — not every ID a `match` glob could accept. An entry's or `match = { alias = "..." }` rule's text applies, as its `effort` and permissions do, to a launch by that alias, and to one by the model's ID. Repointing an alias to another model keeps that alias's `append_instructions` until cleared or replaced. `prompting` stays separate (advice for the caller).

#### `skills` in an overlay

Give an installed agent a skill of yours, or take one away, without forking its file:

```toml
# mars.toml
[agents.kb-lead.skills]
load = ["...", "house-style", { skill = "story-memory", drop = true }]   # add one, take one out

[agents.reader-sim.skills]
available = []   # clear the list
```

`load` holds the skills the agent starts with, `available` the ones it can load when it needs them
([agent profiles](agent-profiles.md)). Each is edited on its own, and one you leave out stays as it is.

- `"..."` stands for the list from the layer below. Without it, the list replaces that one, and `[]`
  clears it.
- `{ skill = "x", drop = true }` removes `x` from what `"..."` brings in. A drop of a skill the list
  doesn't have does nothing, so it is safe to keep in your user config. Move a skill between the lists by
  dropping it from one and naming it in the other.
- `"..."` twice, a skill named twice, or only drops with no `"..."` fails the load.

The layers apply lowest first, each to the list the ones below produced: the agent's file, the
[packages that extend it](#extend-a-dependencys-agent-packageagentsname), `~/.mars/config.toml`,
`mars.toml`, then `mars.local.toml`:

```toml
# ~/.mars/config.toml: in every project of yours
[agents.kb-lead.skills]
available = ["...", "my-notes"]

# mars.local.toml: only this checkout, without the team's `house-style`
[agents.kb-lead.skills]
load = ["...", { skill = "house-style", drop = true }]
```

Use the skill's installed name, after any `rename`. An overlay installs nothing: `mars sync` and
`mars validate` warn (`missing-skill`) when it adds a skill that is not installed here. For a line in your
user config, which need not fit every project, only `mars validate` and `mars sync --verbose` say so. A
skill with `model-invocable: false` stays loadable in a harness while an agent there has it, so adding or
dropping one can change the skill's copy in the target too.

A file with this table needs `min_mars_version = "0.55.9"` under `[settings]`, so an older Mars stops
instead of ignoring it.

#### `subagents` in an overlay

A package's agent is offered the agents its author listed, and a spawned agent with no list can't
start any. Name the ones you want it to hand work to:

```toml
# mars.toml
[agents.prober]
subagents = ["subagent"]                                              # prober's file lists none

[agents.lead]
subagents = ["...", "tester", { subagent = "explorer", drop = true }]   # add one, take one out

[agents.reviewer]
subagents = []                                                        # reviews alone
```

```text
$ mars agents show prober
...
subagents:        subagent
```

The list goes into the launch bundle, and [Meridian](../with-meridian.md) decides from it: the agent is
offered those agents and may start agents, or, with `[]`, a subagent may not. The list doesn't limit
which ones: an agent that may start agents can start any installed one by name. A profile that sets
`harness-overrides.meridian-cli.capabilities.spawn: false` still may not start any. No native agent
file has a field for the list, a profile's or yours, so a harness you start by hand doesn't read it.

- The items, the layers and the errors are those of [`skills`](#skills-in-an-overlay): `~/.mars/config.toml`,
  then `mars.toml`, then `mars.local.toml`, each to the list the ones below produced.
- The agents that a loaded skill offers ([`subagents`](skill-compilation.md#skills-and-subagents) in the
  skill) are in the list yours applies to: `"..."` keeps them, and `[]` takes them away with the rest.
- Use an agent's installed name, after any `rename`. A name that isn't installed is kept in the list,
  as one in a profile is, and Meridian leaves it out of what it offers.
- Whether an agent may start others is your choice, so a package can't make it for another package's agent:
  `subagents` under `[package.agents.<name>]` is not read. A package sets it in the frontmatter of its
  own agents.

A file with this key needs `min_mars_version = "0.55.12"` under `[settings]`. An older Mars ignores the
key, so an agent whose list you emptied would still start agents.

#### `models` in an overlay

To do one of the common things with an agent's models (change its default, add a backup, note a model), start with [Choosing and annotating an agent's models](choosing-models.md); this section is the full rule set.

`models` is the agent's whole ordered list for this layer; the first entry is the default, and
the rest are backups, or on-request choices with `no-fallback`. An on-request entry is never the
default: the default is the first entry without `no-fallback`, wherever the layers put it. An entry is a string, or a table
with `model` and any of `when`, `no-fallback`, `append-instructions` (or `append_instructions`), `effort`, `sandbox`, `approval` and `network`, or a
drop: `{ model = "x", drop = true }` and no other key.
An entry is this layer's rule for its model, ahead of the layer's `model-policies`: its `effort`
beats the overlay's top-level `effort`, and a setting it leaves out falls to the profile's rule
for that model (`"sol"` alone keeps the profile's `effort` and `when` for `sol`).

```toml
[agents.prober]
models = ["terra", "luna", "sonnet"]          # replaces the package's list

[agents.reviewer]
effort = "medium"
models = [
  "opus",
  { model = "sol", effort = "high", when = "Proving invariants, brute-forcing edge cases" },
  { model = "fable", no-fallback = true, when = "Rare full step-back review" },
  "...",                                      # then the list from the layer below
]
```

- The string `"..."` stands for the list from the layer below (the project's, else the user's,
  else the package's), minus any model the same line names. A line with `"..."` keeps following
  the package as its list changes; a line without it replaces the list. A list that had a default
  keeps one: when the line puts models of the layer below first, the first of them that is not
  on-request is the default (`["...", "opus"]` over `[opus, sonnet]` makes `sonnet` the default; over
  `[opus, { model = "fable", no-fallback = true }, sonnet]` too, with `fable` left in front as an
  on-request choice). A line's own first entry is its default even when the layer below has that
  model on request. Only a profile with `model-policies` rules and no `model` has no default, and a
  line that leaves every entry on request: the harness then picks the model (or `[settings]
  default_model` does, when set), and `mars sync` and `mars validate` warn (`models.no-default`). An
  empty `models = []` is an error (remove the line, or name a model), as is a line that names a
  model twice or holds `"..."` twice: the file does not load.
- `{ model = "x", drop = true }` removes `x` from the list the line produces: since the line can't
  also name `x`, that is `x` coming through `"..."`. Its place in the line means nothing (the line's
  first entry that is not a drop is its default), and a drop of a model the list below lacks does
  nothing, so a user-config drop works in every project and keeps working when a package adds the
  model later. A drop counts as naming `x`: a line that also lists or drops `x` again does not load,
  nor does `drop = false` or a drop with another key. A line of only drops with no `"..."` leaves
  nothing and is an error, like an empty line. Dropping the default makes the next entry that is not
  on-request the default. A higher layer that names `x` adds it back. A drop in a profile is an
  error. A file with a drop needs `min_mars_version = "0.45.4"`: an older Mars ignores `drop` and
  adds the model where the entry stands. `mars validate` and `mars sync` warn for a dropped name that
  is neither an alias nor a model the catalog lists.
- `model = "x"` puts `x` first as the default, removes `x` from later in the list, and keeps
  the rest — including the previous default as the first backup, the same list as
  `models = ["x", "..."]`. Like a `models` line's first entry, it makes `x` the default even
  when a lower layer marked `x` on request (`no-fallback = true`). To drop the previous default
  instead, use `{ model = "old", drop = true }` or a `models` list without `"..."`. `model`
  applies before the same layer's or a higher layer's `models`, so a higher `"..."` stands for
  the list with `x` in front.
- A model an entry names in two layers takes the lower layer's `when`, `no-fallback` and settings
  wherever the higher layer sets none (a bare `"fable"` over a lower on-request `fable` stays on-request), whether or not the higher line has `"..."`.
- Layers apply lowest first (user, then `mars.toml`, then `mars.local.toml`), each to the list
  the layers below produced. One table may set both: `model` applies first, then `models`
  edits the list. `"..."` in a profile is an error: there is no layer below it.
- `-m X` on a spawn is unchanged: it runs `X` and nothing else.
- `mars agents show NAME --as-config[=user|project|local]` prints the agent's whole list as this line,
  ready to edit and paste in place of that file's (`--as-config` on `mars agents list` does every agent)
  ([choosing models](choosing-models.md#start-from-the-list-the-agent-has)).
- `mars models alias NAME ID --for AGENTS` and `mars agents set NAME --models A,B` write this line for you
  ([commands](../cli/commands.md#mars-models-alias)): `--for` adds an on-request entry after `"..."`, so the
  agent keeps the package's list. A model the agent's list already has, from this file or any layer below
  it, keeps its role: `--for` writes nothing for it, and only `--first` or `--backup` moves it. A model
  the file drops is asked for by name, so `--for` removes its drop and places it. `agents set` keeps the
  line's drops while its new line has `"..."`, and the settings of each model it names that already has
  an entry in the line, and prints both.
  `--user-config` writes your user config, so the change reaches every project. Both commands add
  `min_mars_version = "0.42.0"` under `[settings]` of the file they write, since `models` needs that
  Mars (`"0.45.4"` when the line keeps a drop). `mars validate`, `mars sync` and `mars check` warn for a name in any `models` list that is
  neither an alias nor a model the catalog lists.

### `[skills.<name>]` (overlay)

Per-skill overlay policy in `mars.toml`. Same seam as agent overlays, except that a skill overlay is applied while Mars installs the skill: it rewrites the installed `.mars/skills/<name>/SKILL.md`, never the source.

```toml
[skills.my-skill]
description = "Overridden description"
model-invocable = false
user-invocable = true
```

| Field | Type | Description |
|---|---|---|
| `description` | string | Override the skill's description |
| `model-invocable` | bool | Override model invocability |
| `user-invocable` | bool | Override user invocability |

Skills carry no tool policy in schema 1, so a skill overlay has no `tools` table; one in `mars.toml` is ignored.

## Curated model display

Configure the human `mars models list` view in `mars.curated.toml`,
`mars.curated.local.toml`, or the user level's `~/.mars/curated.toml`. See
[Curated model rules](choosing-models.md#curated-model-rules-the-file-format) for the strict schema and merge semantics.
Curation never affects routing, launch bundles, or alias resolution. Use
`mars models list --all` to inspect hidden rows; use `mars models aliases`
for the uncurated alias inventory and `mars models catalog` for raw models.dev
entries.

`[settings.model_visibility]` in `mars.toml` or `mars.local.toml` is no longer read, like any
other key Mars has no field for: `mars validate` shows it, and nothing is lost by leaving it.
Dependency package manifests are read for exported package data; their own consumer-only settings
do not block a consumer's `mars sync`.

## OpenCode Probe

When OpenCode is installed, mars probes for available model slugs:

- Runs `opencode models --standalone` to get available model slugs. The flag keeps OpenCode's
  background service from starting, which would resume every session that was cut off mid-turn.
  OpenCode 1.x has no such service, so there Mars runs `opencode models`
- Probe timeout configurable via `MARS_PROBE_TIMEOUT_SECS` (default: 5)
- Probe failures degrade to `unknown`, not `unavailable`
- No credential values are logged

Use `--no-refresh-models` or `MARS_OFFLINE=1` to skip probing.

## Version Constraints

Mars uses [semver](https://semver.org/) for version resolution. Sources tag releases with `v`-prefixed semver tags (e.g., `v1.2.3`).

| Constraint | Meaning | Example |
|---|---|---|
| `^1.0` | Compatible with 1.x (>=1.0.0, <2.0.0) | `version = "^1.0"` |
| `~1.2` | Patch-level changes only (>=1.2.0, <1.3.0) | `version = "~1.2"` |
| `>=0.5.0` | At least this version | `version = ">=0.5.0"` |
| `=1.2.3` | Exact version | `version = "=1.2.3"` |
| `v1.2.3` | Exact version (v-prefix) | `version = "v1.2.3"` |
| *(omitted)* | Any version: the newest (HEAD for untagged repos) when the dependency is first locked, then the locked version | |

`mars.lock` is the truth: `mars sync` installs what it records for every dependency, with or without a `version`, and moves a locked version only when the constraint no longer allows it or the source changed. A dependency locked at a bare commit (its repository had no tag then) stays there when the repository gains its first tag, unless a `version` range now asks for a tag. `version = "latest"` means the same as no `version`. `mars outdated` lists newer releases, for marketplace plugins and the dependencies a package requires as well; `mars sync` doesn't look for them. `mars upgrade [names]` moves the lock to them. One exception: `mars sync` also moves a locked version that the running Mars's `requires-*` check excludes, to the newest one the engines accept.

Branch or commit pins (non-semver strings) bypass version resolution entirely and fetch the specified ref directly.

## Share mars.lock between machines

By default `mars.lock` also records which files the last machine to sync installed, with their
checksums. Two people with different targets, settings or checkout folders therefore write different
files and get merge conflicts over them. Raise the project's floor and `mars.lock` holds only the
version of each dependency, so everyone writes the same file and it changes only when a dependency
does:

```toml
[settings]
min_mars_version = "0.57.0"
```

```bash
mars sync
git add mars.toml mars.lock
git commit -m "Share only versions in mars.lock"
```

```toml
# mars.lock afterwards
version = 4

[dependencies.team-agents]
url = "github.com/you/team-agents"
version = "v0.2.0"
commit = "abc123def456"

[dependencies.local]
path = "../my-agents"
```

A project `mars init` or `mars add` creates starts this way. Mars never raises the floor of a
`mars.toml` you already have; `mars upgrade` ends with a line about it until you do. The line has to
be in `mars.toml` itself: a floor in `mars.local.toml` or `~/.mars/config.toml` doesn't count.

**Before you switch:**

1. Everyone on the project updates to Mars 0.57.0 or newer. If you launch through Meridian, the Mars
   it installs has to be 0.57.0 too.
2. Everyone runs `mars sync` once *before* pulling the switch, if their last sync was with a Mars
   older than 0.56.12. That Mars recorded what it installed only in `mars.lock`. Whoever pulls first
   gets an error with two ways out, and nothing is changed
   ([troubleshooting](../troubleshooting.md#this-machine-was-last-synced-by-a-mars-older-than-05612)).

**What each command does to the file:**

- Every command works out the rows from `mars.toml` *without* the `[overrides]` in your
  `mars.local.toml`. An override only decides what is installed on your machine.
- `mars sync` writes a row only when `mars.toml` asks for something the rows don't satisfy: a
  dependency you added or removed by hand, or a constraint the locked version no longer meets.
- When you override a package whose own source is missing or can't be fetched, `mars sync` still
  installs and leaves the file alone. It warns `lock-behind` if a dependency in `mars.toml` has no
  row that fits. Until the source has been fetched once, each sync asks for it again. `mars add`,
  `mars remove` and `mars upgrade` need that source, and write nothing without it.
- `mars sync --frozen` fails when a row would be added, changed or removed, and when the rows can't be
  worked out because a source is out of reach. Everything but the packages you override is installed
  from its row, so it also fails when a package needs a newer Mars, or when your copy of a package
  asks for another version of a dependency. A file you edited in a local `path` package is not a change.
- `mars sync --frozen` also fails until the switch is done: run `mars sync` and commit `mars.lock` first.
- A package version that needs a newer Mars, or a locked commit that no longer exists, changes what
  `mars sync` installs on your machine and not the file. For a missing commit it warns `lock-behind`
  and names the `mars upgrade` that updates the file.

**`path` dependencies** are written as `mars.toml` spells them, relative to the project folder. One
that another package declares is the path to that package, followed by the path it wrote: a package
at `pkgs/one` that depends on `../helper` gives `pkgs/one/../helper`.

**Limits:**

- Taking the floor out of `mars.toml` again stops every command that writes, and the error says
  which line to put back. To go back for good, delete `mars.lock` too; the next sync resolves
  every version again.
- Mars older than 0.56.12 calls the new file corrupt, and its `mars repair` would replace it. The floor
  stops those versions first, unless someone's `mars.local.toml` states a lower `min_mars_version`.
- Two people who change `mars.toml` separately can still pick different versions, if a package
  released in between. Merge `mars.lock` as you would any file, then run `mars sync`.
- A fresh clone has no package model aliases, and no text that packages append to agents, until its
  first `mars sync`. Commands that need them say so.
- The user level's `~/.mars/mars.lock` keeps the old format, because nobody shares it.

## Dialect

The `dialect` key on `[dependencies.<dep>]` controls how Mars reads a dependency's layout and frontmatter and translates it to schema v1 when the package is prepared (see Preparation and the gate). It accepts: `claude`, `agent-skills`, `codex`, `opencode`, `cursor`, `mars-native`.

It applies to a dependency with no `mars.toml`. A root with a `mars.toml` is a Mars package and is read as schema v1 whatever `dialect` says; one with no `schema` is an error.

A dependency declared `dialect = "mars-native"` with no `mars.toml` is read as schema v1, so an Agent in it with no frontmatter is the error `frontmatter.missing` and fails the sync. Remove the `dialect` declaration to read it as a foreign layout, or ask the package to add frontmatter.

Resolution order (first-wins):

1. **Explicit** — `dialect = "codex"` on the dependency entry in `mars.toml`.
2. **Prediction from evidence in the package root** — a Claude `.claude-plugin/plugin.json` or `marketplace.json`, a `.cursor-plugin/` directory or `.mdc` rules, a non-empty `.codex/`, `.opencode/` or `.claude/` container, then Claude-only frontmatter keys on an Agent (`disable-model-invocation`, `disallowedTools`, `argument-hint`, `mcpServers`), then an Agent written the way only OpenCode writes one (a `permission` map, or a `tools` map of booleans), then those Claude-only keys on a skill, and `agent-skills` for skills that use only the standard's keys (`name`, `description`, `license`, `compatibility`, `metadata` and `allowed-tools`, which the Agent Skills specification defines). The strongest evidence decides and other harnesses' copies are reported, not read. Hidden containers are still skipped by item discovery; prediction does not import their contents.
3. **Default** — `claude` for dependencies, `mars-native` for `.mars-src` items.

Declared-package self inputs always use `mars-native`, without container inference. Generated native outputs cannot change their dialect.

A Claude-shaped dependency (a plugin, a marketplace, or a bare tree of `SKILL.md` directories) is read by Claude's rules: a plugin's `skills` list adds to `skills/`, its `agents` list replaces `agents/`, `commands/` are reported and not imported, and a skill's inner `agents/` folder stays payload. Each item lands in the schema v1 layout (`skills/<slug>/`, `agents/<slug>.md`). A marketplace dependency names the plugin it wants with [`plugin`](#marketplace-plugins); without one, a marketplace with one plugin installs it and one with several is an error that lists them.

A translated definition is never refused for its fields; only an authored schema v1 file is read strictly. A Claude definition whose frontmatter is not valid YAML only because a plain value holds `: ` (or holds one of `{}[]*&#!|>%@` or a backtick) is read with that value quoted, the way Claude Code retries it, and `mars check` warns; the same file is refused as schema v1. Claude's own keys are translated: a top-level `type` or `version` moves under `metadata`. An Agent's `tools` entries take the names Claude uses today: `Task` is `Agent`, and `KillShell` is `TaskStop` (the rest of Claude's alias table too), and a tool Claude has removed (`BashOutput`, `TaskOutput`, `NotebookRead`) is dropped with an info message, because Claude ignores it too. Mars reads each remaining name as a capability, and Claude lowers a capability to all of its tools, so an allowlist can grow (`Edit` also enables `Write` and `NotebookEdit`; `TodoWrite` also enables the `Task*` tools); that is the warning `agent.tools-widened`, which names the added tools. `model: inherit` is removed with an info message: a Claude agent with no `model` runs on the model of the session that starts it, except when `CLAUDE_CODE_SUBAGENT_MODEL` is set. Keys only Claude reads are kept, not dropped: an Agent's `color`, `maxTurns`, `autoCompactWindow`, `permissionMode`, `memory`, `background`, `omitClaudeMd`, `experimental`, `isolation`, `initialPrompt` and `hooks`, and a skill's `allowed-tools`, `disallowed-tools`, `argument-hint`, `arguments`, `model`, `effort`, `context`, `agent`, `hooks`, `paths` and `shell`, move unchanged to `harness-overrides.claude` with an info message, so `.claude/` output has them and the other harnesses' output does not. OpenCode's `tools` booleans become `allow` and `deny`, and its `permission`, `temperature`, `top_p`, `steps`, `maxSteps`, `options`, `hidden`, `disable`, `color` and `prompt` move to `harness-overrides.opencode`. Whatever else the strict reader would still reject (a key or value that is not schema v1) is set aside the same way: moved under `harness-overrides.<dialect>`, or dropped when the dialect has no harness (`agent-skills`), with one warning that names the key. A key Mars lowers itself (an Agent's `model`, `effort`, `tools`, `disallowed-tools`, `skills` and `mode`; a skill's `license`, `metadata`, `user-invocable`, `disable-model-invocation` and `alwaysApply`) is never moved, because native lowering would keep Mars's value and drop the override: an invalid entry of `tools` is dropped and the rest kept, and an invalid scalar such as `effort: ultra` is dropped. A `network-allow` or `network-deny` list is treated the same: one bad host is dropped, reported per entry, and the valid hosts stay. Losing a restriction (a `deny` or `ask` tool entry, a `network-deny` host, `network`, `permission`, `sandbox`, `approval`) is a change coded `field.restriction-lost` that names the agent: `mars sync` prints it as a warning, for a dependency's file as for your own, once with the sync that installs the item (`--verbose`, `mars validate` and `mars check` show it every time). A translated definition that writes `effort`, `mode` or `harness` as something other than a string (`effort: 3`) has it ignored, with a `field.execution-ignored` warning that names the agent, the value and the allowed values; `mars check` prints it, since the author can fix the file; `mars sync` only counts it, once like other set-asides. A lost `sandbox`, `approval` or `network` written as a non-string adds the allowed values to its `field.restriction-lost` line. An authored schema v1 file fails on it instead. `mars sync` shows the count of files translated. To import a package whose actual items live under a hidden foreign container, set both `subpath` and `dialect` explicitly.

## Renaming

Rename mappings let you change the installed name of an item from a source. Use it to keep two items that share a name (without it, [one is installed](../packages.md#when-two-packages-ship-the-same-name)) or to prefer a shorter name.

Renames are set via `mars rename` (which updates the dependency's `rename` field) or by editing `mars.toml` directly:

```toml
[dependencies.base]
url = "https://github.com/haowjy/meridian-base"
rename = { "agents/coder.md" = "agents/base-coder.md" }
```

The short form `coder = "base-coder"` does the same, unless the package also has a skill `coder`, which
it would rename too. Only the name counts: an item always installs in its kind's own folder, so for
`"custom/base-coder.md"` each sync warns that `custom/` isn't used and gives the line to write.
Under another folder, a skill's name also loses a `.md` ending: `"custom/y.md"` installs skill `y`.
Mars 0.54.0 called that skill `y.md`, so after upgrading, write `y` in any `skills:` list that names
it (`mars validate` lists them).

A `rename` in a package's own `mars.toml` applies in every project that installs the package. When
several rename one item, yours wins, then the one from the package
[nearest your project](../packages.md#when-two-packages-ship-the-same-name). See [Rename a dependency's skill for your users](../publishing.md#rename-a-dependencys-skill-for-your-users).

## `[models]`

Model aliases map short names (e.g. `opus`, `sonnet`) to concrete model IDs or resolution patterns. Packages distribute aliases in their `mars.toml` under `[models]`; consumers can define their own to override or supplement.

```toml
# Pinned — explicit model ID
[models.opus]
harness = "claude"
model = "claude-opus-4-6"

# Auto-resolve — pattern matching against cached model catalog
[models.sonnet]
harness = "claude"
provider = "Anthropic"
match = ["*sonnet*"]
exclude = ["*thinking*"]
```

| Field | Type | Required | Description |
|---|---|---|---|
| `harness` | string | no | Which harness runs this model (`claude`, `codex`, `opencode`, `agy`, etc.). Without it the alias routes by what the harnesses list |
| `model` | string | no | Explicit model ID. If set, skips auto-resolution. |
| `provider` | string | no | API provider name for auto-resolution filtering |
| `description` | string | no | Human-readable alias description shown in `mars models aliases`. an empty value clears the description a lower layer set |
| `note` | string | no | One line of plain text for local rules (quota, privacy, effort quirks), printed next to the description in `mars models aliases`, `resolve` and `prompting` and in their JSON |
| `match` | string[] | no | Glob patterns matched against the model catalog |
| `exclude` | string[] | no | Glob patterns to exclude from matches |
| `autocompact` | u32 | no | Token count threshold that triggers context compaction (0–4294967295) |
| `autocompact_pct` | u8 | no | Context fill percentage (1–100) that triggers compaction; launchers may combine it with `autocompact` when the harness exposes both controls |
| `default_effort` | string | no | Effort used when nothing above the alias sets one: any value an Agent's `effort` takes, case-insensitive: `auto`, `none`, `minimal`, `low`, `medium`, `high`, `xhigh` or `max`. `none` and `minimal` need `requires-mars >= 0.35.0` |
| `prompting` | string | no | Guidance text that `mars models prompting <alias>` prints (for the caller, not the run's system prompt) |
| `append_instructions` | string \| string[] | no | Extra instructions appended to the system prompt of every launch on this model (also accepts `append-instructions`). A string or list without `"..."` replaces the lower layer (`""` or `[]` clears); `"..."` stands for the lower layer's text. Needs Mars 0.52.0. See [Append instructions to a model or agent](choosing-models.md#append-instructions-to-a-model-or-agent) |

`harness`, `default_effort` and the two compaction keys also apply to a launch by the model's ID; [with several aliases of one model](choosing-models.md#set-a-models-effort-compaction-and-prompting-guidance), each comes from the first alias, by name, that sets it. Compaction settings come only from the alias. An Agent has no compaction keys in schema 1, and an `[agents.<name>]` overlay has none, so a threshold moves with the model rather than with the Agent. `default_effort` is the last step of the [precedence chain](schema-v1.md#model-policies).

When `model` is omitted, Mars auto-resolves by querying the cached model catalog with `match`/`exclude` patterns and selecting the best match.

### Merge Precedence

During sync, model aliases from the full dependency tree are merged into a single alias map. Three layers participate, highest priority first:

1. **Consumer `[models]`** — wins field by field. If you define `[models.opus]` in your `mars.toml`, no dependency can override a field you set.
2. **Dependencies** — declaration order in `mars.toml` breaks ties. The dep listed first wins when two siblings define the same alias.
3. **Built-ins** — lowest priority: `opus`, `sonnet`, `haiku`, `codex`, `gpt` and `gemini`, as auto-resolve patterns. They apply only while no layer (no package, no config file) sets routing for any alias. Once one does, **all six disappear** and only the aliases the layers define remain: defining `[models.fast]` makes `haiku` stop resolving.

Within the dependency tree, the ordering follows these rules:

- **Siblings**: declaration order in the consumer's `[dependencies]` section. First-listed dep wins.
- **Transitive deps within a subtree**: the parent dep's `mars.toml` declaration order determines its children's relative ordering.
- **Dependent overrides its own deps**: if dep B depends on dep D and both define alias `x`, B wins (it appears later in topological order).
- **Diamond deps**: when a transitive dep is reachable from multiple direct deps, it inherits the position of the earliest (first-declared) direct dep that reaches it.

```mermaid
flowchart TD
    subgraph "Merge Layers (highest → lowest)"
        C["Consumer [models]<br/>Always wins"]
        D["Dependencies<br/>Declaration-order first-wins among siblings"]
        B["Built-ins<br/>Only while no layer sets routing"]
    end

    C --> D --> B

    subgraph "Dependency Ordering Example"
        direction TB
        TOML["Consumer mars.toml<br/>[dependencies.alpha] ← first<br/>[dependencies.beta] ← second"]
        TOML --> A1["alpha defines [models.default]<br/>harness = claude"]
        TOML --> B1["beta defines [models.default]<br/>harness = codex"]
        A1 -->|"alpha wins<br/>(declared first)"| Result["Merged: default → claude"]
    end
```

### Conflict Warnings

When a sibling tiebreak resolves a conflict, Mars emits a warning naming both deps:

```
warning: model alias `default` defined by both `alpha` and `beta` — using alpha (declared first)
  → add [models.default] to your mars.toml to resolve explicitly
```

If three or more deps define the same alias, Mars emits one warning per losing dep. Adding a consumer `[models]` override for that alias suppresses the warning entirely (the override is intentional, not a tiebreak).

Conflicts never block sync — they warn and continue.

An alias a higher layer sets over a lower one merges **field by field**, the same way between a dependency's alias and the consumer's and between config layers (`~/.mars/config.toml` < `mars.toml` < `mars.local.toml`):

- `model`, `match`, `exclude`, `provider` and `harness` move as one group. A higher layer that sets any of them replaces all of the lower layer's, so a pin inherits neither the package's globs nor the harness chosen for them, and routes as it did before.
- `description`, `prompting`, `note`, `append_instructions`, `default_effort`, `autocompact` and `autocompact_pct` come from the lower layer when the higher one leaves them out. An empty `description`, `prompting` or `note` clears the text below it; for `append_instructions`, a string or list without `"..."` replaces (`""` or `[]` clears), and `"..."` stands for the lower layer's text.

An entry that sets none of the routing fields (for example `[models.opus]` with only `note`) is valid in a project, user or local file and adds to the alias below it; the built-in aliases are below it even when other entries replace them. With nothing below it, `mars validate` warns and a launch naming it fails with "alias `x` has no model". A package manifest may not ship one: `mars check` and a dependent's sync refuse it. `note` and such an entry need Mars 0.42.0.

### Persistence

Dependency-sourced alias winners are persisted under `dependency_model_aliases` during finalize: in `.mars/machine.lock` when the project [shares only versions](#share-marslock-between-machines), otherwise in `mars.lock`. Consumer aliases are **not** baked into lock state — `mars models aliases` overlays fresh consumer config at read time.

## `mars.local.toml`

Developer-local overlays. `mars init` doesn't ignore this file: add `mars.local.toml` to `.gitignore` yourself, because it can hold machine paths.

```toml
[overrides.base]
path = "../meridian-base"

[settings]
harness_order = ["claude", "pi"]
default_model = "gpt-5"

[models.fast]
model = "gpt-5.4-mini"

[agents.reviewer]
model = "fast"
```

Each key under `[overrides]` must match a dependency name in `mars.toml`. The override replaces the source URL with a local path for resolution and sync. The original git spec is preserved internally so `mars doctor` can still validate config consistency.

Local overlays can target:

- `[overrides]` dependency source swaps
- `[settings]` project-local settings
- `[models]` alias additions/overrides
- `[agents]` agent overlay additions/overrides

For local overlay semantics:

- `[models.<alias>]` merges field by field over the same alias below it; see [Merge Precedence](#merge-precedence).
- `[skills.<name>]` replaces the full keyed block. `[agents.<name>]` merges field by field: a
  field the local block does not set stays what the project block set.
- `network-allow` and `network-deny` are the exception: they compose across the matching
  project/local blocks with the permission-set add/replace rule. The `tools` rule entries merge
  by key too, so a project rule still applies when the matching local block does not name its key.
- `models` composes as in [`[agents.<name>]`](#models-in-an-overlay): the local line's `"..."`
  stands for the project's list. `model-policies` rules merge by what they match: a local rule
  for a model replaces the project's field by field, and the project's other rules stay after the
  local ones.
- Other arrays replace by value when authored locally.

### Keys Mars does not read

Mars has no code about a key it does not read: no list of removed keys, no advice per key. What
happens to one is what the table it sits in does with any key it has no use for, and the kind of
table decides:

- **A table of entries**, where every key is data and its value has one type (`[settings.tools]`,
  `[agents.<name>.tools]`, `[package.tools]`, `[dependencies]`, `[models]`): the key is an entry,
  so a key or value that is not a valid entry fails the load at its own line.
- **A table of fields**, a fixed set of named keys (`[settings]`, `[settings.meridian]`,
  `[agents.<name>]`, `[skills.<name>]`, `[package]`, a dependency entry, the top level, Agent and
  skill frontmatter): the key is not read and stays in the file. It is an `Info`, `field.unknown`,
  with one text. In your project's own `mars.toml` or `mars.local.toml` it is a **warning** that
  every default `mars sync` prints, with a did-you-mean when a known key is close. In a dependency
  or the user config it is an `Info` that `mars validate`, `mars check` and `--verbose` print. This is the case for a typo, for a key a newer Mars reads, and for a key
  an older Mars once read and has deleted (`autocompact`, `[settings.model_visibility]`,
  `fanout_agents`, `[package].bootstrap`).
- **A table that already refuses what it does not define**: a model-policy `override`, whose every
  key is an execution or restriction setting, and a project's own `hook.toml`. An unknown key is an
  error that lists the keys it takes.

A value of a key Mars reads stays closed: an unknown value fails the load at its line and lists
what is allowed.

```text
$ mars sync
warning: mars.local.toml: unknown key `setting` is not read by Mars v0.52.1 (a typo, or a key from a newer Mars); it stays in the file. Did you mean `settings`?
```

A typo of a key that restricts (`network-dney`, `default_netwrok`) is reported the same way:
Mars cannot tell it from a key it does not know, and the restriction is not applied. Run
`mars validate` after editing restrictions. `mars validate --strict` promotes warnings,
including this one, to errors.

If an override references a dependency name not in config, Mars prints a warning but continues.

See [Your own agents and skills](../project-items.md) and [Writing and publishing a package](../publishing.md) for workflows.

## Reserved Names

- `_provided-<provider>` is reserved: it is the source name the records of a host's provided hooks, MCP servers and skills carry (see [`mars sync --provided-root`](../cli/commands.md#mars-sync)). A `[dependencies]` or `[local-dependencies]` name starting `_provided-` is a config error.
- `_self` is reserved for project-local items, including `.mars-src/` and the declared package's own agents and skills. `_self` is the synthetic source name used in the lock file and in `mars list --status` output for these items.
