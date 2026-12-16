//! The one decision for what a sync writes on behalf of this machine only: the content of a
//! layer other than the project's (`crate::layer`: the user level's `_user-*`, a host's
//! `_provided-*`), and whatever serves a target only `mars.local.toml` names. None of it may reach
//! a commit, and none of it may take a path the project holds. For every such output (an item's
//! folder or file, an entry in a shared config file, a file made only to hold such entries) the
//! sync decides, before it ranks layers or plans anything, exactly one of:
//!
//! - **withhold**: decided before the claim rule ([`withhold_before_claim`]) so a withheld
//!   machine-local item never displaces a project package and needs no undo/restore. A shared
//!   config file withholds when git tracks it, or when git does not ignore it and it holds
//!   unshadowed project entries or is someone else's. A machine-local item with a git-tracked
//!   output is withheld whole when a project package also claims that name (or `.mars/` itself is
//!   tracked); when no project package claims it, only the tracked target output is held out
//!   ([`hold_out_tracked_outputs`]) and never written or deleted.
//! - **yield**: the project claims the name, or a better-ranked layer wins (`layer::yielded`,
//!   applied in `sync::target`). [`ProjectClaims`] is what the claim rule reads. An unmanaged file
//!   on disk at a target path blocks only that one path, through `surface_ownership`.
//! - **install and exclude**: everything it creates that git does not already ignore is listed
//!   in this work tree's block of git's `info/exclude` (`sync::exclude`) before it is written,
//!   the layers' staged copies and the machine lock included ([`exclude_paths`]).
//!
//! The exclude block, the tracked check and the claim rule read these and nothing else: what git
//! tracks and what the block lists ([`Facts`]) are read once per sync, paths are resolved through
//! `Layout` to the project root, and without git nothing is tracked and nothing is excluded.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use mars_schema::hooks::HookOutput;
use mars_schema::item::ItemKind;

use crate::compiler::config_entries::render::RenderedHooks;
use crate::diagnostic::{DiagnosticCollector, DiagnosticLevel};
use crate::layer::Layer;
use crate::layout::Layout;
use crate::lock::{CANONICAL_TARGET_ROOT, LockFile, RecordRef};
use crate::sync::kept_hooks::InvalidDependencyHook;
use crate::sync::package_dir::PackageDir;
use crate::sync::target::{HookClaim, SelectedMcp, TargetItem, TargetState};
use crate::target::{HOOK_ENTRY_KIND, HOOK_KEY_PREFIX, mcp_file::MCP_KIND};
use crate::types::DestPath;

/// What the work tree says about the paths a sync may write: which files git tracks under the
/// managed targets and their config files, and what this work tree's exclude block lists.
#[derive(Debug, Default)]
pub(crate) struct Facts {
    root: PathBuf,
    /// Whether the root is in a git work tree; without one nothing can be committed.
    git: bool,
    /// Root-relative, with `/`.
    tracked: BTreeSet<String>,
    listed: BTreeSet<PathBuf>,
}

impl Facts {
    pub(crate) fn load(layout: &Layout, managed_targets: &[String]) -> Self {
        let root = layout.root().to_path_buf();
        let Some(_) = crate::sync::exclude::work_tree(&root) else {
            return Self {
                root,
                ..Self::default()
            };
        };
        let mut specs: BTreeSet<String> = managed_targets
            .iter()
            .flat_map(|target| {
                std::iter::once(target.clone()).chain(
                    crate::target::keyed_sections(target)
                        .into_iter()
                        .map(|(_, section)| section.path.to_string()),
                )
            })
            .collect();
        if let Ok(store) = layout.store().strip_prefix(&root) {
            specs.insert(slash(store));
        }
        let tracked = git_fields(&root, &["ls-files", "-z"], &specs, Specs::Args)
            .into_iter()
            .collect();
        Self {
            listed: crate::sync::exclude::listed(layout),
            root,
            git: true,
            tracked,
        }
    }

    pub(crate) fn relative(&self, path: &Path) -> Option<String> {
        path.strip_prefix(&self.root).ok().map(slash)
    }

    /// Whether git tracks `path` or, for a folder, anything in it.
    pub(crate) fn tracked(&self, path: &Path) -> bool {
        let Some(relative) = self.relative(path) else {
            return false;
        };
        let folder = format!("{relative}/");
        self.tracked.contains(&relative)
            || self
                .tracked
                .range(folder.clone()..)
                .next()
                .is_some_and(|first| first.starts_with(&folder))
    }
}

fn slash(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/")
}

/// How [`git_fields`] hands git its paths.
#[derive(Clone, Copy)]
enum Specs {
    /// After `--`, as `ls-files` takes them.
    Args,
    /// NUL-separated on standard input, as `check-ignore --stdin -z` takes them.
    Stdin,
}

/// The NUL-separated fields `git <args>` prints run in `root` for `specs`; none when git fails or
/// is missing, which counts as nothing tracked or ignored.
fn git_fields(root: &Path, args: &[&str], specs: &BTreeSet<String>, how: Specs) -> Vec<String> {
    use std::io::Write;
    if specs.is_empty() {
        return Vec::new();
    }
    let mut command = std::process::Command::new("git");
    command
        .args(args)
        .current_dir(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    if let Specs::Args = how {
        command.arg("--").args(specs);
    }
    let Ok(mut child) = command.spawn() else {
        return Vec::new();
    };
    let input: Vec<u8> = match how {
        Specs::Args => Vec::new(),
        Specs::Stdin => specs
            .iter()
            .flat_map(|spec| spec.bytes().chain(std::iter::once(0)))
            .collect(),
    };
    // `check-ignore --stdin` prints as it reads: write from another thread, so a full output
    // pipe cannot stall the write.
    let writer = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    });
    let output = child.wait_with_output();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let Ok(output) = output else {
        return Vec::new();
    };
    // `check-ignore` exits 1 when nothing is ignored, with nothing printed.
    let mut fields: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .map(str::to_string)
        .collect();
    fields.pop();
    fields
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

/// Inputs needed to decide what machine-local layers may write before the claim rule runs.
pub(crate) struct Context<'a> {
    pub layout: &'a Layout,
    pub facts: &'a Facts,
    pub managed_targets: &'a [String],
    pub project_targets: &'a BTreeSet<String>,
    pub native_agents: &'a crate::compiler::NativeAgentsPolicy,
    pub old_lock: &'a LockFile,
}

impl Context<'_> {
    fn is_machine_local(&self, source: &str, target_root: &str) -> bool {
        crate::layer::is_machine_local(source) || !self.project_targets.contains(target_root)
    }
}

/// One place an item writes: its target, target-relative destination path, and absolute path.
struct Output {
    target: String,
    dest_rel: String,
    path: PathBuf,
}

/// Every place the item of `source` at canonical `dest` writes: its store copy, and its copy in
/// each managed target the source is offered to, honoring `native_agents` for agent targets.
fn outputs(
    layout: &Layout,
    kind: ItemKind,
    dest: &DestPath,
    source: &str,
    managed_targets: &[String],
    native_agents: &crate::compiler::NativeAgentsPolicy,
) -> Vec<Output> {
    let mut outputs = vec![Output {
        target: CANONICAL_TARGET_ROOT.to_string(),
        dest_rel: dest.to_string(),
        path: dest.resolve(layout.store()),
    }];
    for target in managed_targets {
        if !crate::layer::offered_to(source, kind, target) {
            continue;
        }
        let relative = match PackageDir::parse_canonical(kind, dest) {
            Some(dir) if dir.belongs_to(target) => dir.native(),
            Some(_) => continue,
            None => dest.to_string(),
        };
        let mut push = |relative: &str| {
            outputs.push(Output {
                path: layout.in_target(target, relative),
                dest_rel: relative.to_string(),
                target: target.clone(),
            })
        };
        if kind == ItemKind::Agent {
            if let Some(harness) = crate::harness::registry::harness_for_target(target) {
                if native_agents.is_required(harness) || native_agents.selected.contains(&harness) {
                    let extension = crate::compiler::lowering::lowering(harness)
                        .agent
                        .extension();
                    push(&format!("agents/{}.{extension}", dest.item_name(kind)));
                }
            } else if native_agents.every_agent {
                push(&relative);
            }
        } else {
            push(&relative);
        }
    }
    outputs
}

/// The config-entry key prefix for a hook on `target_root`, if it writes to a shared config file.
fn hook_prefix(target_root: &str) -> Option<&'static str> {
    let target = mars_schema::hooks::targets::target(target_root)?;
    if target.merge_file().is_some() {
        Some(HOOK_KEY_PREFIX)
    } else if target.keyed_path().is_some() {
        Some(HOOK_ENTRY_KIND.key_prefix)
    } else {
        None
    }
}

/// A machine-local hook or MCP candidate targeting a shared config file.
struct SharedCandidate {
    kind: ItemKind,
    target: String,
    source: String,
    name: String,
    noun: &'static str,
}

#[derive(Default)]
struct SharedFileInfo {
    has_machine_local: bool,
    has_unshadowed_project: bool,
    candidates: Vec<SharedCandidate>,
}

/// Decide, BEFORE the layer claim rule (`layer::yielded`), which machine-local hooks, MCP servers,
/// and items are withheld so they never displace a project package:
///
/// - A shared config file withholds machine-local entries when git tracks it, or when git does not
///   ignore it and it holds unshadowed project entries or is someone else's.
/// - A machine-local item with a git-tracked output is withheld whole when a project package also
///   claims that name (so the project package wins every target and stays in sync) or when the
///   canonical `.mars/` path itself is tracked. When no project package claims it, the item stays
///   and [`hold_out_tracked_outputs`] holds out only the tracked target output.
#[allow(clippy::too_many_arguments)]
pub(super) fn withhold_before_claim(
    ctx: &Context<'_>,
    collected_items: &mut Vec<TargetItem>,
    hook_claims: &mut Vec<HookClaim>,
    selected_mcp: &mut Vec<SelectedMcp>,
    yielded_hooks: &mut HashSet<(String, String, String)>,
    held_out_outputs: &mut HashSet<(String, String)>,
    project: &ProjectClaims,
    invalid_hooks: &[InvalidDependencyHook],
    mcp_scan_failed: bool,
    diag: &mut DiagnosticCollector,
) -> Vec<crate::lock::YieldedRecord> {
    let own_keys: HashSet<ClaimKey> = project.names().cloned().collect();
    let project_item_keys: HashSet<ClaimKey> = collected_items
        .iter()
        .filter(|item| Layer::of(&item.source_name) == Layer::Project)
        .map(|item| {
            (
                item.id.kind,
                CANONICAL_TARGET_ROOT.to_string(),
                item.dest_path.item_name(item.id.kind),
            )
        })
        .collect();
    let project_hook_keys: HashSet<(String, String)> = hook_claims
        .iter()
        .filter(|claim| Layer::of(&claim.parsed.source_name) == Layer::Project)
        .map(|claim| (claim.target_name.clone(), claim.parsed.def.name.clone()))
        .collect();
    let project_mcp_keys: HashSet<(String, String)> = selected_mcp
        .iter()
        .filter(|selected| Layer::of(&selected.item.source_name) == Layer::Project)
        .map(|selected| {
            (
                selected.dir.target().to_string(),
                selected.item.name.clone(),
            )
        })
        .collect();
    // Project hooks/MCP entries shadowed by UserOwn or Host won't land in the shared file unless
    // the file itself is tracked/foreign; only unshadowed project entries force withholding.
    let higher_ml_hook_keys: HashSet<(String, String)> = hook_claims
        .iter()
        .filter(|claim| {
            matches!(
                Layer::of(&claim.parsed.source_name),
                Layer::UserOwn | Layer::Host
            )
        })
        .map(|claim| (claim.target_name.clone(), claim.parsed.def.name.clone()))
        .collect();
    let higher_ml_mcp_keys: HashSet<(String, String)> = selected_mcp
        .iter()
        .filter(|selected| {
            matches!(
                Layer::of(&selected.item.source_name),
                Layer::UserOwn | Layer::Host
            )
        })
        .map(|selected| {
            (
                selected.dir.target().to_string(),
                selected.item.name.clone(),
            )
        })
        .collect();

    let mut files: BTreeMap<PathBuf, SharedFileInfo> = BTreeMap::new();
    for target_root in ctx.managed_targets {
        let by_prefix = config_files(ctx.layout, target_root);
        let file_for = |prefix: &str| {
            by_prefix
                .iter()
                .find(|(_, prefixes)| prefixes.contains(&prefix))
                .map(|(path, _)| path.clone())
        };
        let target_is_project = ctx.project_targets.contains(target_root);

        // Project-own (`.mars-src`) hooks and MCP servers always win and land in the file.
        if target_is_project {
            if let Some(prefix) = hook_prefix(target_root)
                && let Some(path) = file_for(prefix)
                && own_keys
                    .iter()
                    .any(|(kind, target, _)| *kind == ItemKind::Hook && target == target_root)
            {
                files.entry(path).or_default().has_unshadowed_project = true;
            }
            if let Some(path) = file_for(MCP_KIND.key_prefix)
                && own_keys
                    .iter()
                    .any(|(kind, target, _)| *kind == ItemKind::McpServer && target == target_root)
            {
                files.entry(path).or_default().has_unshadowed_project = true;
            }
        }

        for selected in selected_mcp
            .iter()
            .filter(|selected| selected.dir.belongs_to(target_root))
        {
            let Some(path) = file_for(MCP_KIND.key_prefix) else {
                continue;
            };
            let source = &selected.item.source_name;
            let name = &selected.item.name;
            if ctx.is_machine_local(source, target_root) {
                let info = files.entry(path).or_default();
                info.has_machine_local = true;
                // Already strictly outranked by Own or (for User) Project: let select_and_yield
                // report `provided-shadowed` instead of withholding.
                let key = (ItemKind::McpServer, target_root.clone(), name.clone());
                if own_keys.contains(&key)
                    || (Layer::of(source) == Layer::User
                        && project_mcp_keys.contains(&(target_root.clone(), name.clone())))
                {
                    continue;
                }
                info.candidates.push(SharedCandidate {
                    kind: ItemKind::McpServer,
                    target: target_root.clone(),
                    source: source.clone(),
                    name: name.clone(),
                    noun: "MCP server",
                });
            } else if !higher_ml_mcp_keys.contains(&(target_root.clone(), name.clone())) {
                files.entry(path).or_default().has_unshadowed_project = true;
            }
        }
        if mcp_scan_failed && let Some(path) = file_for(MCP_KIND.key_prefix) {
            files.entry(path).or_default().has_unshadowed_project = true;
        }

        if let Some(prefix) = hook_prefix(target_root)
            && let Some(path) = file_for(prefix)
        {
            for claim in hook_claims
                .iter()
                .filter(|claim| claim.target_name == *target_root)
            {
                let source = &claim.parsed.source_name;
                let name = &claim.parsed.def.name;
                if ctx.is_machine_local(source, target_root) {
                    let info = files.entry(path.clone()).or_default();
                    info.has_machine_local = true;
                    let key = (ItemKind::Hook, target_root.clone(), name.clone());
                    if own_keys.contains(&key)
                        || (Layer::of(source) == Layer::User
                            && project_hook_keys.contains(&(target_root.clone(), name.clone())))
                    {
                        continue;
                    }
                    info.candidates.push(SharedCandidate {
                        kind: ItemKind::Hook,
                        target: target_root.clone(),
                        source: source.clone(),
                        name: name.clone(),
                        noun: "hook",
                    });
                } else if !higher_ml_hook_keys.contains(&(target_root.clone(), name.clone())) {
                    files
                        .entry(path.clone())
                        .or_default()
                        .has_unshadowed_project = true;
                }
            }
        }

        let has_kept_project_hook = invalid_hooks.iter().any(|invalid| {
            !ctx.is_machine_local(&invalid.source_name, target_root)
                && ctx.old_lock.items.values().any(|locked| {
                    locked.kind == ItemKind::Hook
                        && locked.source == invalid.source_name
                        && locked.outputs.iter().any(|out| {
                            out.target_root == CANONICAL_TARGET_ROOT
                                && PackageDir::parse_canonical(ItemKind::Hook, &out.dest_path)
                                    .is_some_and(|dir| dir.belongs_to(target_root))
                        })
                })
        });
        if has_kept_project_hook {
            for prefix in [HOOK_KEY_PREFIX, HOOK_ENTRY_KIND.key_prefix] {
                if let Some(path) = file_for(prefix) {
                    files.entry(path).or_default().has_unshadowed_project = true;
                }
            }
        }

        if let Some(spec) = crate::target::spec(target_root) {
            for (kind, _) in spec.fixed_entries(ctx.layout) {
                if let Some(path) = file_for(kind.key_prefix) {
                    let info = files.entry(path).or_default();
                    if target_is_project {
                        info.has_unshadowed_project = true;
                    } else {
                        info.has_machine_local = true;
                    }
                }
            }
        }
    }
    files.retain(|_, info| info.has_machine_local);

    let candidates: Vec<&PathBuf> = files
        .keys()
        .filter(|path| !ctx.facts.tracked(path))
        .collect();
    let ignored = ignored(ctx.layout, ctx.facts, &candidates);
    let recorded = locked_files(ctx.layout, ctx.old_lock);

    let mut records = Vec::new();
    let mut withheld_hooks: HashSet<(String, String, String)> = HashSet::new();
    let mut withheld_mcp: HashSet<(String, String, String)> = HashSet::new();
    for (path, info) in &files {
        let file = ctx
            .facts
            .relative(path)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let why = if ctx.facts.tracked(path) {
            format!("`{file}` is committed, and an entry in it would be too")
        } else if ignored.contains(path) {
            continue;
        } else if info.has_unshadowed_project {
            format!("`{file}` holds the project's entries too, so it can be committed with them")
        } else if path.symlink_metadata().is_ok()
            && !ctx.facts.listed.contains(path)
            && !recorded.contains(path)
        {
            format!(
                "`{file}` is not Mars's and git does not ignore it, so it can be committed with the entry; add it to `.gitignore` to install it"
            )
        } else {
            continue;
        };
        for cand in &info.candidates {
            let inserted = match cand.kind {
                ItemKind::Hook => withheld_hooks.insert((
                    cand.target.clone(),
                    cand.source.clone(),
                    cand.name.clone(),
                )),
                ItemKind::McpServer => withheld_mcp.insert((
                    cand.target.clone(),
                    cand.source.clone(),
                    cand.name.clone(),
                )),
                _ => false,
            };
            if inserted {
                records.push(leave_out(
                    diag,
                    DiagnosticLevel::Warning,
                    "machine-local-entry-withheld",
                    (cand.kind, cand.target.clone(), cand.name.clone()),
                    &cand.source,
                    format!("{} `{}`", cand.noun, cand.name),
                    why.clone(),
                ));
            }
        }
    }

    hook_claims.retain(|claim| {
        let key = (
            claim.target_name.clone(),
            claim.parsed.source_name.clone(),
            claim.parsed.def.name.clone(),
        );
        if withheld_hooks.contains(&key) {
            yielded_hooks.insert(key);
            false
        } else {
            true
        }
    });
    selected_mcp.retain(|selected| {
        !withheld_mcp.contains(&(
            selected.dir.target().to_string(),
            selected.item.source_name.clone(),
            selected.item.name.clone(),
        ))
    });

    // Tracked outputs: withhold a machine-local item whole before the claim rule when a project
    // package also claims the name (so the project package wins every target) or when the
    // canonical `.mars/` path itself is tracked.
    collected_items.retain(|item| {
        if !crate::layer::is_machine_local(&item.source_name) {
            return true;
        }
        let name = item.dest_path.item_name(item.id.kind);
        let key = (
            item.id.kind,
            CANONICAL_TARGET_ROOT.to_string(),
            name.clone(),
        );
        if own_keys.contains(&key)
            || (Layer::of(&item.source_name) == Layer::User && project_item_keys.contains(&key))
        {
            return true;
        }
        let item_outputs = outputs(
            ctx.layout,
            item.id.kind,
            &item.dest_path,
            &item.source_name,
            ctx.managed_targets,
            ctx.native_agents,
        );
        let Some(tracked) = item_outputs
            .iter()
            .find(|output| ctx.facts.tracked(&output.path))
        else {
            return true;
        };
        let canonical_tracked = item_outputs.iter().any(|output| {
            output.target == CANONICAL_TARGET_ROOT && ctx.facts.tracked(&output.path)
        });
        if !project_item_keys.contains(&key) && !canonical_tracked {
            return true;
        }
        if canonical_tracked {
            held_out_outputs.insert((
                CANONICAL_TARGET_ROOT.to_string(),
                item.dest_path.to_string(),
            ));
        }
        let file = ctx
            .facts
            .relative(&tracked.path)
            .unwrap_or_else(|| tracked.path.to_string_lossy().into_owned());
        records.push(leave_out(
            diag,
            DiagnosticLevel::Warning,
            "machine-local-tracked-target",
            key,
            &item.source_name,
            format!("{} `{name}`", item.id.kind),
            format!("`{file}` is tracked by git"),
        ));
        false
    });

    hook_claims.retain(|claim| {
        if !crate::layer::is_machine_local(&claim.parsed.source_name) {
            return true;
        }
        let name = claim.parsed.def.name.clone();
        let key = (ItemKind::Hook, claim.target_name.clone(), name.clone());
        if own_keys.contains(&key)
            || (Layer::of(&claim.parsed.source_name) == Layer::User
                && project_hook_keys.contains(&(claim.target_name.clone(), name.clone())))
        {
            return true;
        }
        let item_outputs = outputs(
            ctx.layout,
            claim.item.id.kind,
            &claim.item.dest_path,
            &claim.item.source_name,
            ctx.managed_targets,
            ctx.native_agents,
        );
        let Some(tracked) = item_outputs
            .iter()
            .find(|output| ctx.facts.tracked(&output.path))
        else {
            return true;
        };
        let canonical_tracked = item_outputs.iter().any(|output| {
            output.target == CANONICAL_TARGET_ROOT && ctx.facts.tracked(&output.path)
        });
        if !project_hook_keys.contains(&(claim.target_name.clone(), name.clone()))
            && !canonical_tracked
        {
            return true;
        }
        if canonical_tracked {
            held_out_outputs.insert((
                CANONICAL_TARGET_ROOT.to_string(),
                claim.item.dest_path.to_string(),
            ));
        }
        yielded_hooks.insert((
            claim.target_name.clone(),
            claim.parsed.source_name.clone(),
            name.clone(),
        ));
        let file = ctx
            .facts
            .relative(&tracked.path)
            .unwrap_or_else(|| tracked.path.to_string_lossy().into_owned());
        records.push(leave_out(
            diag,
            DiagnosticLevel::Warning,
            "machine-local-tracked-target",
            key,
            &claim.parsed.source_name,
            format!("hook `{name}` on `{}`", claim.target_name),
            format!("`{file}` is tracked by git"),
        ));
        false
    });

    records
}

/// For every surviving item in `target`, hold out any machine-local non-canonical output that git
/// tracks (e.g. a forced-tracked host-only file) so it is neither overwritten nor deleted by
/// target sync or native reconcile, while the rest of the item installs normally.
pub(crate) fn hold_out_tracked_outputs(
    ctx: &Context<'_>,
    target: &mut TargetState,
    diag: &mut DiagnosticCollector,
) {
    let mut records = Vec::new();
    let mut held = Vec::new();
    for item in target.items.values() {
        for output in outputs(
            ctx.layout,
            item.id.kind,
            &item.dest_path,
            &item.source_name,
            ctx.managed_targets,
            ctx.native_agents,
        ) {
            if output.target == CANONICAL_TARGET_ROOT
                || !ctx.is_machine_local(&item.source_name, &output.target)
                || !ctx.facts.tracked(&output.path)
            {
                continue;
            }
            let file = ctx
                .facts
                .relative(&output.path)
                .unwrap_or_else(|| output.path.to_string_lossy().into_owned());
            let name = item.dest_path.item_name(item.id.kind);
            held.push((output.target.clone(), output.dest_rel));
            records.push(leave_out(
                diag,
                DiagnosticLevel::Warning,
                "machine-local-tracked-target",
                (item.id.kind, output.target.clone(), name.clone()),
                &item.source_name,
                format!("{} `{name}` on `{}`", item.id.kind, output.target),
                format!("`{file}` is tracked by git"),
            ));
        }
    }
    for (target_root, dest_rel) in held {
        target.hold_out_output(target_root, dest_rel);
    }
    target.record_yielded(records);
}

/// Every path to list in this work tree's `info/exclude` block before `apply_plan` writes
/// anything. Read-only: withholding already ran before the claim rule.
#[allow(clippy::too_many_arguments)]
pub(crate) fn exclude_paths<'s>(
    layout: &Layout,
    facts: &Facts,
    target: &TargetState,
    rendered: &RenderedHooks,
    managed_targets: &[String],
    project_targets: &BTreeSet<String>,
    native_agents: &crate::compiler::NativeAgentsPolicy,
    sources: impl Iterator<Item = &'s str>,
) -> BTreeSet<PathBuf> {
    let machine_local = |source: &str, target_root: &str| {
        crate::layer::is_machine_local(source) || !project_targets.contains(target_root)
    };

    let mut shared_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut hook_files: Vec<PathBuf> = Vec::new();
    for target_root in managed_targets {
        let by_prefix = config_files(layout, target_root);
        let mut add_shared = |prefix: &str| {
            if let Some((path, _)) = by_prefix
                .iter()
                .find(|(_, prefixes)| prefixes.contains(&prefix))
                && !facts.tracked(path)
            {
                shared_files.insert(path.clone());
            }
        };
        for (_, item) in target.selected_mcp_for_target(target_root) {
            if machine_local(&item.source_name, target_root) {
                add_shared(MCP_KIND.key_prefix);
            }
        }
        for (dir, item) in target.selected_hooks_for_target(target_root) {
            if !machine_local(&item.source_name, target_root) {
                continue;
            }
            let (prefix, written) = match rendered.get(dir) {
                HookOutput::Merge(_) => (Some(HOOK_KEY_PREFIX), Vec::new()),
                HookOutput::Keyed(output) => {
                    (Some(HOOK_ENTRY_KIND.key_prefix), output.files.clone())
                }
                HookOutput::File(output) => (None, output.files.clone()),
            };
            for file in written {
                let path = layout.in_target(target_root, &file.path);
                if !facts.tracked(&path) {
                    hook_files.push(path);
                }
            }
            if let Some(prefix) = prefix {
                add_shared(prefix);
            }
        }
        if !project_targets.contains(target_root)
            && let Some(spec) = crate::target::spec(target_root)
        {
            for (kind, _) in spec.fixed_entries(layout) {
                add_shared(kind.key_prefix);
            }
        }
    }

    // A layer's staged copy, and the lock of what this machine installs, are in the store.
    let mut store: Vec<PathBuf> = sources
        .filter(|source| crate::layer::is_machine_local(source))
        .map(|source| layout.store().join("staging").join(source))
        .collect();
    store.extend(layout.machine_lock());

    let candidates: Vec<&PathBuf> = shared_files
        .iter()
        .chain(&store)
        .filter(|path| !facts.tracked(path))
        .collect();
    let ignored = ignored(layout, facts, &candidates);

    let mut exclude: BTreeSet<PathBuf> = shared_files
        .into_iter()
        .filter(|path| !ignored.contains(path))
        .collect();

    for item in target.items.values() {
        for output in outputs(
            layout,
            item.id.kind,
            &item.dest_path,
            &item.source_name,
            managed_targets,
            native_agents,
        ) {
            if machine_local(&item.source_name, &output.target)
                && !target.is_output_held_out(&output.target, &output.dest_rel)
            {
                exclude.insert(output.path);
            }
        }
    }
    exclude.extend(hook_files);

    // The machine lock holds whatever this sync installs or leaves out for this machine only.
    if store.len() == 1 && exclude.is_empty() && target.yielded_items().is_empty() {
        store.pop();
    }
    exclude.extend(store.into_iter().filter(|path| !ignored.contains(path)));
    exclude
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

/// Which of `paths` the user has git ignore: all of them outside a work tree, where none can be
/// committed. A match in a Mars block of `info/exclude` is Mars's listing, not the user's choice.
fn ignored(layout: &Layout, facts: &Facts, paths: &[&PathBuf]) -> BTreeSet<PathBuf> {
    if !facts.git {
        return paths.iter().map(|path| (*path).clone()).collect();
    }
    let specs: BTreeSet<String> = paths
        .iter()
        .filter_map(|path| facts.relative(path))
        .collect();
    let blocks = crate::sync::exclude::block_lines(layout);
    // `-v` prints source, line number, pattern and path for each ignored path.
    let fields = git_fields(
        &facts.root,
        &["check-ignore", "-z", "-v", "--stdin", "--no-index"],
        &specs,
        Specs::Stdin,
    );
    let (matches, _) = fields.as_chunks::<4>();
    matches
        .iter()
        .filter(|[source, line, _, _]| {
            let Some((exclude, lines)) = &blocks else {
                return true;
            };
            let in_block = line.parse().is_ok_and(|line| lines.contains(&line));
            !(in_block
                && dunce::canonicalize(facts.root.join(source))
                    .is_ok_and(|source| source == *exclude))
        })
        .map(|[_, _, _, path]| facts.root.join(path))
        .collect()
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

/// What a published `lock` says the exclude block holds (`exclude::settle`): every output of its
/// machine-local half, the shared files only machine-local entries are in, and, to check against
/// the other work trees' blocks, every path of its committed half.
pub(crate) fn settled(
    layout: &Layout,
    lock: &LockFile,
    project_targets: &BTreeSet<String>,
) -> crate::sync::exclude::Settled {
    let (committed, local) = crate::lock::machine::split(lock.clone(), project_targets);
    let paths = |lock: &LockFile| -> BTreeSet<PathBuf> {
        lock.items
            .values()
            .flat_map(|item| &item.outputs)
            .map(|output| {
                output
                    .dest_path
                    .resolve(&layout.target(&output.target_root))
            })
            .collect()
    };
    let committed_files = locked_files(layout, &committed);
    let machine = paths(&local);
    // Whether the project commits its store is its own choice, not a path to check.
    // A committed record displaced on this machine by a host item is owned by `machine` here.
    let mut project: BTreeSet<PathBuf> = paths(&committed)
        .into_iter()
        .filter(|path| !path.starts_with(layout.store()) && !machine.contains(path))
        .collect();
    project.extend(committed_files.iter().cloned());
    let mut files: BTreeSet<PathBuf> = locked_files(layout, &local)
        .into_iter()
        .filter(|file| !committed_files.contains(file))
        .collect();
    // A layer's staged copy and the machine lock: listed while listed, since whether git ignores
    // them was decided before the sync wrote (`decide`).
    files.extend(
        local
            .dependencies
            .keys()
            .filter(|source| crate::layer::is_machine_local(source))
            .map(|source| layout.store().join("staging").join(source.as_str())),
    );
    files.extend(layout.machine_lock().filter(|path| path.exists()));
    crate::sync::exclude::Settled {
        machine,
        files,
        project,
    }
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
