//! Declarative plugin harness and generated-tree specifications.
//!
//! One row per consumer harness (tree, naming, display, agent support) and one row per generated tree (`TREE_PROFILES`, defined beside the
//! writer that emits it). Harness rows point at their tree row directly, so a
//! harness and its tree cannot disagree and no lookup falls back to a search.
//! Adding a harness is one row here; adding a tree is one profile in `tree/` plus
//! one `TREE_PROFILES` entry.
//!

use std::path::Path;

use super::metadata::PackageMetadata;
use super::tree::{agy, claude, opencode};
use crate::compiler::config_entries::render::PluginHooks;
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::sync::target::TargetItem;
use crate::target::McpServerEntry;
use mars_schema::HarnessId;
use mars_schema::plugin_metadata::GeneratedRootFile;

/// A tree's rewrite of the lowered agent document, given the authored frontmatter.
pub(super) type AgentPolicy = fn(
    &mut mars_schema::frontmatter::Frontmatter,
    &mars_schema::frontmatter::Frontmatter,
    &TargetItem,
    &mut DiagnosticCollector,
);

pub(super) type ConfigWriter = fn(
    &TreeProfile,
    &Path,
    &[McpServerEntry],
    &PluginHooks,
    &[&'static PluginHarnessSpec],
    &mut DiagnosticCollector,
) -> Result<(), MarsError>;

pub(super) type FinishWriter = for<'a> fn(
    &TreeProfile,
    &Path,
    &PackageMetadata,
    &super::tree::WrittenTreeContents<'a>,
    &mut DiagnosticCollector,
) -> Result<(), MarsError>;

pub(super) type HookCheck = fn(&crate::compiler::hooks::ParsedHookItem, &mut DiagnosticCollector);

/// A harness naming rule: the shared validator plus the message a rejected name gets.
#[derive(Clone, Copy)]
pub(super) struct NameRule {
    pub(super) validate: fn(&str) -> bool,
    pub(super) message: &'static str,
}

impl NameRule {
    pub(super) fn accepts(self, name: &str) -> bool {
        (self.validate)(name)
    }
}

/// The root file a tree owns in the package, and the format facts that come with it.
///
/// The variant names a `mars_schema::plugin_metadata::GENERATED_ROOT_FILES` constant, which
/// supplies the path and, for a catalog, the directory holding it; the test below checks the
/// table covers every tree, so staging and sentinel validation know each generated root file.
/// What the variant adds is what only that format has: a marketplace catalog's marketplace-name
/// rule and source prefix, which a tree writing a catalog must state, and nothing for an npm
/// package manifest.
#[derive(Clone, Copy)]
pub(super) enum RootFile {
    Marketplace {
        file: GeneratedRootFile,
        /// Prefix for the catalog's plugin `source` entry (`./` or empty).
        source_prefix: &'static str,
        /// The catalog's plugin `source` can name a repository and tag (`git-subdir`).
        tag_pin: bool,
        name_rule: NameRule,
    },
    NpmPackage {
        file: GeneratedRootFile,
    },
}

impl RootFile {
    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Marketplace { file, .. } | Self::NpmPackage { file } => file.path(),
        }
    }

    /// The rule `[plugin].marketplace` must satisfy, when this tree renders a catalog.
    pub(super) fn marketplace_name_rule(self) -> Option<NameRule> {
        match self {
            Self::Marketplace { name_rule, .. } => Some(name_rule),
            Self::NpmPackage { .. } => None,
        }
    }

    pub(super) fn pins_to_tag(self) -> bool {
        matches!(self, Self::Marketplace { tag_pin: true, .. })
    }

    pub(super) fn is_marketplace(self) -> bool {
        matches!(self, Self::Marketplace { .. })
    }
}

/// How a tree writes its package-root manifest.
#[derive(Clone, Copy)]
pub(super) enum Finish {
    /// The standard plugin manifest: name, version, description, author, homepage, license.
    StandardManifest {
        path: &'static str,
        description: &'static str,
    },
    /// Tree-specific root files: the OpenCode npm entry point and plugin data.
    Custom(FinishWriter),
}

/// How a tree's generated files refer to the tree's own package root.
#[derive(Clone, Copy)]
pub(super) enum PluginRoot {
    /// The harness substitutes this token in both commands and arguments; the tree writes it
    /// literally.
    Token(&'static str),
    /// The harness runs commands from the plugin root (`./<relative>`) and substitutes `args`
    /// in arguments (`<args>/<relative>`).
    CommandRelative { args: &'static str },
    /// The tree's own runtime code resolves its root at load time, so the Mars
    /// token stays in the generated file for that runtime to substitute.
    RuntimeResolved,
}

impl PluginRoot {
    /// `relative`, a package-root-relative path that an authored file names with
    /// `mars_token`, as this tree's generated files write it.
    pub(super) fn resolve(self, mars_token: &str, relative: &str) -> String {
        match self {
            Self::Token(token) => format!("{token}/{relative}"),
            Self::CommandRelative { .. } => format!("./{relative}"),
            Self::RuntimeResolved => mars_token.to_string(),
        }
    }

    /// What `${MARS_MCP_DIR}` becomes for a server installed at `native` inside this tree.
    pub(super) fn mcp_dirs(self, native: &str) -> crate::target::McpDirs {
        match self {
            Self::Token(token) => crate::target::McpDirs::same(format!("{token}/{native}")),
            Self::CommandRelative { args } => crate::target::McpDirs {
                command: format!("./{native}"),
                args: format!("{args}/{native}"),
            },
            Self::RuntimeResolved => {
                crate::target::McpDirs::same(mars_schema::mcp_server::MCP_DIR_TOKEN)
            }
        }
    }
}

/// How a tree names its shipped skills in agent bodies, skill prose, and agent skill lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SkillQualification {
    /// `<plugin>:<skill>`.
    PluginPrefixed,
    /// `<skill>` (the harness lists plugin skills under their bare name).
    Bare,
}

impl SkillQualification {
    pub(super) fn format(self, plugin: &str, skill: &str) -> String {
        match self {
            Self::PluginPrefixed => format!("{plugin}:{skill}"),
            Self::Bare => skill.to_string(),
        }
    }
}

/// How a plugin tree takes hooks: what it selects, copies, counts, warns about, and lowers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TreeHooks {
    /// Native hooks plus `[hooks]` rendered under `profile` (Claude: `PLUGIN_CLAUDE_TREE`,
    /// which conforms to Codex's rules).
    Shared(&'static mars_schema::hooks::targets::Profile),
    /// Native hooks plus `[hooks]` rendered under the target's own profile (OpenCode).
    Target,
    /// Native `[targets.<root>]` hooks only; `[hooks]` translation is left out because the
    /// standalone plugin cannot invoke `mars` at runtime (Antigravity).
    NativeOnly,
}

/// One generated plugin tree: its format, its lowering policy, and its writers.
pub(super) struct TreeProfile {
    /// Staged directory name and the report's tree key.
    pub(super) key: &'static str,
    pub(super) harness: HarnessId,
    pub(super) root_file: Option<RootFile>,
    /// `None` keeps the native lowering as is.
    pub(super) agents: Option<AgentPolicy>,
    pub(super) native_model_aliases: &'static [&'static str],
    pub(super) skill_qualification: SkillQualification,
    pub(super) plugin_root: PluginRoot,
    pub(super) hooks: TreeHooks,
    pub(super) check_hook: Option<HookCheck>,
    pub(super) write_config: ConfigWriter,
    pub(super) finish: Finish,
}

impl TreeProfile {
    /// Whether `hook` ships in this plugin tree.
    pub(super) fn selects_hook(&self, hook: &mars_schema::hooks::HookDef) -> bool {
        let target_dir = self.harness.target_dir();
        match self.hooks {
            TreeHooks::NativeOnly => hook.native_hook(&target_dir).is_some(),
            TreeHooks::Shared(_) | TreeHooks::Target => {
                !hook.select(std::slice::from_ref(&target_dir)).is_empty()
            }
        }
    }

    pub(super) fn shared_hook_profile(
        &self,
    ) -> Option<&'static mars_schema::hooks::targets::Profile> {
        match self.hooks {
            TreeHooks::Shared(profile) => Some(profile),
            TreeHooks::Target | TreeHooks::NativeOnly => None,
        }
    }
}

pub(crate) struct PluginHarnessSpec {
    pub(super) tree: &'static TreeProfile,
    pub(crate) key: &'static str,
    pub(super) name_rule: NameRule,
    pub(super) display_name: &'static str,
    /// Whether the harness loads agents from a plugin; sync reports them impossible when not.
    pub(super) loads_agents: bool,
}

const CLAUDE_NAME: NameRule = NameRule {
    validate: valid_claude_plugin_name,
    message: "Claude names cannot contain spaces, `@`, `:`, path separators, control characters, or bidirectional formatting characters",
};
const GROK_NAME: NameRule = NameRule {
    validate: valid_claude_plugin_name,
    message: "Grok reads the Claude tree, whose names cannot contain spaces, `@`, `:`, path separators, control characters, or bidirectional formatting characters",
};
const CODEX_NAME: NameRule = NameRule {
    validate: valid_codex_plugin_name,
    message: "Codex names must be 1-64 lowercase letters, digits, dots, or hyphens, start and end with a letter or digit, and contain neither `--` nor `..`",
};
const OPENCODE_NAME: NameRule = NameRule {
    validate: valid_npm_package_name,
    message: "OpenCode names must be valid lowercase npm package names",
};
const AGY_NAME: NameRule = NameRule {
    validate: valid_agy_plugin_name,
    message: "Antigravity names cannot be empty, `.`, `..`, or contain path separators (`agy plugin install` refuses them)",
};

/// Every generated tree. Adding a tree starts here and in its `tree/` module.
pub(super) static TREE_PROFILES: &[&TreeProfile] =
    &[&claude::PROFILE, &opencode::PROFILE, &agy::PROFILE];

pub(super) static PLUGIN_HARNESS_SPECS: &[PluginHarnessSpec] = &[
    PluginHarnessSpec {
        key: "claude",
        tree: &claude::PROFILE,
        name_rule: CLAUDE_NAME,
        display_name: "Claude",
        loads_agents: true,
    },
    PluginHarnessSpec {
        key: "codex",
        tree: &claude::PROFILE,
        name_rule: CODEX_NAME,
        display_name: "Codex",
        loads_agents: false,
    },
    PluginHarnessSpec {
        key: "grok",
        tree: &claude::PROFILE,
        name_rule: GROK_NAME,
        display_name: "Grok",
        loads_agents: true,
    },
    PluginHarnessSpec {
        key: "opencode",
        tree: &opencode::PROFILE,
        name_rule: OPENCODE_NAME,
        display_name: "OpenCode",
        loads_agents: true,
    },
    PluginHarnessSpec {
        key: "agy",
        tree: &agy::PROFILE,
        name_rule: AGY_NAME,
        display_name: "Antigravity",
        loads_agents: true,
    },
];

pub(super) fn harness_specs() -> impl Iterator<Item = &'static PluginHarnessSpec> {
    PLUGIN_HARNESS_SPECS.iter()
}

pub(super) fn harness_spec(key: &str) -> Option<&'static PluginHarnessSpec> {
    harness_specs().find(|spec| spec.key == key)
}

pub(super) fn trees() -> impl Iterator<Item = &'static TreeProfile> {
    TREE_PROFILES.iter().copied()
}

pub(super) fn tree_for_root_file(path: &Path) -> Option<&'static TreeProfile> {
    trees().find(|tree| {
        tree.root_file
            .is_some_and(|root_file| Path::new(root_file.path()) == path)
    })
}

pub(super) fn unknown_plugin_harness_messages(harnesses: &[String]) -> Vec<String> {
    let valid = harness_specs()
        .map(|spec| spec.key)
        .collect::<Vec<_>>()
        .join(", ");
    harnesses
        .iter()
        .filter(|harness| harness_spec(harness).is_none())
        .map(|harness| {
            format!(
                "mars.toml [plugin].harnesses contains unknown harness `{harness}`; expected one of: {valid}"
            )
        })
        .collect()
}

pub(super) fn valid_claude_plugin_name(name: &str) -> bool {
    !name.is_empty()
        && !name.chars().any(|character| {
            character.is_whitespace()
                || character.is_control()
                || matches!(character, '@' | ':' | '/' | '\\')
                || matches!(
                    character,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
}

pub(super) fn valid_lowercase_plugin_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(byte))
}

pub(super) fn valid_codex_plugin_name(name: &str) -> bool {
    name.len() <= 64
        && !name.contains("--")
        && !name.contains("..")
        && valid_lowercase_plugin_name(name)
}

/// What `agy plugin install` accepts. A name that is not strict kebab-case still installs; `agy`
/// only keeps it off its own Marketplace, which a Mars build does not publish to.
pub(super) fn valid_agy_plugin_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\'])
}

pub(super) fn valid_npm_package_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 214
        || name != name.to_ascii_lowercase()
        || matches!(name, "node_modules" | "favicon.ico")
    {
        return false;
    }
    let segments: Vec<_> = if let Some(scoped) = name.strip_prefix('@') {
        let Some((scope, package)) = scoped.split_once('/') else {
            return false;
        };
        if package.contains('/') {
            return false;
        }
        vec![scope, package]
    } else {
        if name.contains('/') {
            return false;
        }
        vec![name]
    };
    segments.into_iter().all(|segment| {
        !segment.is_empty()
            && !segment.starts_with(['.', '_'])
            && segment.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'-' | b'_' | b'.' | b'~')
            })
    })
}
