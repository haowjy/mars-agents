//! What a sync writes on behalf of this machine only: the content of a layer other than the
//! project's (`crate::layer`: the user level's `_user-*`, a host's `_provided-*`), and whatever
//! serves a target only `mars.local.toml` names.
//!
//! - **literal-header guard**: [`filter_literal_headers`] runs before `layer::yielded` so a
//!   machine-local remote MCP server with a literal `headers` value (such as an `Authorization`
//!   token) is skipped before ranking and never written into a project config file or allowed to
//!   displace a project package.
//! - **yield**: the project claims the name, or a better-ranked layer wins (`layer::yielded`,
//!   applied in `sync::target`). [`ProjectClaims`] is what the claim rule reads. An unmanaged file
//!   on disk at a target path blocks only that one path, through `surface_ownership`.
//! - **install and exclude**: sync writes the winning content to every target path and shared
//!   config file whether or not git tracks it, and [`settled`] lists the machine-local outputs
//!   outside `.mars/` (plus shared config files holding only machine-local entries) in this work
//!   tree's block of git's `info/exclude` (`sync::exclude`) after the lock is published, so
//!   untracked files stay out of `git status` (git ignores exclude rules for tracked files).
//!
//! What this work tree's exclude block lists ([`Facts`]) is read once per sync; without git
//! nothing is excluded.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use mars_schema::item::ItemKind;
use mars_schema::mcp_server::{HeaderValue, McpTransport};

use crate::diagnostic::{DiagnosticCollector, DiagnosticLevel};
use crate::layout::Layout;
use crate::lock::{CANONICAL_TARGET_ROOT, LockFile, RecordRef};
use crate::sync::target::SelectedMcp;
use crate::target::HOOK_KEY_PREFIX;

/// What this work tree's Mars exclude block lists, read once per sync.
#[derive(Debug, Default)]
pub(crate) struct Facts {
    listed: BTreeSet<PathBuf>,
}

impl Facts {
    pub(crate) fn load(layout: &Layout) -> Self {
        Self {
            listed: crate::sync::exclude::listed(layout),
        }
    }

    /// Whether this work tree's Mars exclude block lists `path`.
    pub(crate) fn is_listed(&self, path: &Path) -> bool {
        self.listed.contains(path)
            || dunce::canonicalize(path).is_ok_and(|canonical| self.listed.contains(&canonical))
    }
}

/// A claim as the claim rule keys it: `(kind, target, name)`, the target being `.mars` for the
/// kinds that install one item for every target (agents, skills, bootstrap docs).
pub(crate) type ClaimKey = (ItemKind, String, String);

/// The project's rank-0 claims in the claim rule: the names its own `.mars-src` items take.
#[derive(Default)]
pub(crate) struct ProjectClaims {
    names: HashSet<ClaimKey>,
}

impl ProjectClaims {
    pub(crate) fn new(
        local_items: &[crate::local_source::LocalDiscoveredItem],
        managed_targets: &[String],
    ) -> Self {
        use crate::local_source::LocalItemContent;
        let mut names = HashSet::new();
        let mcp_targets = crate::sync::target::mcp_config_targets(managed_targets);
        for item in local_items {
            match &item.content {
                LocalItemContent::Hook(hook) => {
                    for target in hook.def.select(managed_targets) {
                        names.insert((ItemKind::Hook, target.to_string(), hook.def.name.clone()));
                    }
                }
                LocalItemContent::Mcp(mcp) => {
                    for target in &mcp_targets {
                        if mcp.def.targets.is_empty() || mcp.def.targets.contains(target) {
                            names.insert((ItemKind::McpServer, target.clone(), mcp.name.clone()));
                        }
                    }
                }
                _ => {
                    names.insert((
                        item.discovered.id.kind,
                        CANONICAL_TARGET_ROOT.to_string(),
                        item.discovered.id.name.to_string(),
                    ));
                }
            }
        }
        Self { names }
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &ClaimKey> {
        self.names.iter()
    }
}

/// Skip remote MCP servers from a machine-local layer (user level or host) whose `headers` hold a
/// literal value, so personal credentials are never written into a project config file. Runs
/// before `layer::yielded` so a skipped server never displaces a project package's server of the
/// same name.
pub(super) fn filter_literal_headers(
    selected_mcp: &mut Vec<SelectedMcp>,
    diag: &mut DiagnosticCollector,
) -> Vec<crate::lock::YieldedRecord> {
    let mut records = Vec::new();
    selected_mcp.retain(|sel| {
        if !crate::layer::is_machine_local(&sel.item.source_name) {
            return true;
        }
        let McpTransport::Http { headers, .. } = &sel.item.def.transport else {
            return true;
        };
        let literal_names: Vec<&str> = headers
            .iter()
            .filter_map(|(name, value)| {
                matches!(value, HeaderValue::Literal(_)).then_some(name.as_str())
            })
            .collect();
        if literal_names.is_empty() {
            return true;
        }
        let target = sel.dir.target();
        let name = &sel.item.name;
        let header_list = literal_names
            .iter()
            .map(|h| format!("`{h}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let (noun, verb) = if literal_names.len() == 1 {
            ("header", "has a literal value")
        } else {
            ("headers", "have literal values")
        };
        let why = format!(
            "{noun} {header_list} {verb}; use `{{ from = \"env\", var = \"VAR\" }}` \
             (or with `prefix = \"Bearer \"`) so credentials stay out of project config files"
        );
        records.push(leave_out(
            diag,
            DiagnosticLevel::Warning,
            "mcp-literal-header",
            (ItemKind::McpServer, target.to_string(), name.clone()),
            &sel.item.source_name,
            format!("MCP server `{name}` on `{target}`"),
            why,
        ));
        false
    });
    records
}

/// Joins a source's label and the reason in a [`leave_out`] group's subject.
const CAUSE: char = '\u{1f}';

fn describe_left_out(subject: &str, count: usize, names: &str) -> String {
    let (source, why) = subject.split_once(CAUSE).unwrap_or((subject, ""));
    if count == 1 {
        format!("{names} from {source} is not installed here: {why}")
    } else {
        format!("{count} items from {source} are not installed here: {names}. For each: {why}")
    }
}

/// The shared files a target's config entries go in, each with the lock-key prefixes of the
/// entries it holds.
fn config_files(layout: &Layout, target_root: &str) -> Vec<(PathBuf, Vec<&'static str>)> {
    let mut files: Vec<(PathBuf, Vec<&'static str>)> = Vec::new();
    let mut add = |path: PathBuf, prefix: &'static str| match files
        .iter_mut()
        .find(|(held, _)| *held == path)
    {
        Some((_, prefixes)) => prefixes.push(prefix),
        None => files.push((path, vec![prefix])),
    };
    for (kind, section) in crate::target::keyed_sections(target_root) {
        add(layout.file(section.path), kind.key_prefix);
    }
    if let Some((file, _)) = crate::compiler::config_entries::hook_file(target_root) {
        add(layout.in_target(target_root, file), HOOK_KEY_PREFIX);
    }
    files
}

/// The shared files `lock` records any config entry in.
fn locked_files(layout: &Layout, lock: &LockFile) -> BTreeSet<PathBuf> {
    lock.config_entries
        .iter()
        .flat_map(|(target_root, records)| {
            let files = config_files(layout, target_root);
            records
                .keys()
                .filter_map(move |key| {
                    files
                        .iter()
                        .find(|(_, prefixes)| prefixes.iter().any(|prefix| key.starts_with(prefix)))
                        .map(|(path, _)| path.clone())
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What a published `lock` says the exclude block holds (`exclude::settle`): every machine-local
/// output outside `.mars/`, plus shared config files that hold only machine-local entries.
pub(crate) fn settled(
    layout: &Layout,
    lock: &LockFile,
    project_targets: &BTreeSet<String>,
) -> BTreeSet<PathBuf> {
    let (committed, local) = crate::lock::machine::split(lock.clone(), project_targets);
    let mut paths: BTreeSet<PathBuf> = local
        .items
        .values()
        .flat_map(|item| &item.outputs)
        .filter(|output| output.target_root != CANONICAL_TARGET_ROOT)
        .map(|output| {
            output
                .dest_path
                .resolve(&layout.target(&output.target_root))
        })
        .collect();
    let committed_files = locked_files(layout, &committed);
    paths.extend(
        locked_files(layout, &local)
            .into_iter()
            .filter(|file| !committed_files.contains(file)),
    );
    paths
}

/// Group what one source leaves out for one reason into a single diagnostic. The associated
/// yielded record is news when it is new or its reason changed.
pub(crate) fn leave_out(
    diag: &mut DiagnosticCollector,
    level: DiagnosticLevel,
    code: &'static str,
    (kind, target, name): ClaimKey,
    source: &str,
    what: String,
    why: String,
) -> crate::lock::YieldedRecord {
    diag.hold_each(
        RecordRef::Yielded {
            kind,
            target: target.clone(),
            name: name.clone(),
            source: source.to_string(),
        },
        level,
        crate::diagnostic::ItemGroup {
            code,
            subject: &format!("{}{CAUSE}{why}", crate::layer::source_label(source)),
            describe: describe_left_out,
        },
        what,
    );
    crate::lock::YieldedRecord {
        kind,
        target,
        name,
        source: source.into(),
        why,
    }
}
