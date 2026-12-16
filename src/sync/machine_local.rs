//! The one decision for what a sync writes on behalf of this machine only: the content of a
//! layer other than the project's (`crate::layer`: the user level's `_user-*`, a host's
//! `_provided-*`), and whatever serves a target only `mars.local.toml` names. None of it may reach
//! a commit, and none of it may take a path the project holds. For every such output (an item's
//! folder or file, an entry in a shared config file, a file made only to hold such entries) the
//! sync computes one [`Decision`] before layer ranking ([`decide`]), choosing exactly one of:
//!
//! - **withhold**: removed before `layer::yielded` so a withheld machine-local item never
//!   displaces a project package and needs no undo/restore. A shared config file withholds when
//!   git tracks it, or when git does not ignore it and it holds unshadowed project entries or is
//!   someone else's. A machine-local item with a git-tracked output is withheld whole when a
//!   project package also claims that name, when `.mars/` itself is tracked, or when the item is
//!   per-target (a hook or directory-backed MCP server); when no project package claims a
//!   multi-target item and `.mars/` is untracked, only the tracked target output is held out
//!   (dropped from the pipeline's `old_lock` and taken out of the item's targets). Machine-local
//!   items that collide with an unmanaged `.mars/` path are also pruned before ranking so they
//!   never displace a project package.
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
use crate::lock::{CANONICAL_TARGET_ROOT, LockFile, LockIndex, RecordRef};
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

/// Inputs needed to compute the one machine-local [`Decision`] before the claim rule runs.
pub(crate) struct Context<'a, 'b> {
    pub layout: &'a Layout,
    pub facts: &'a Facts,
    pub managed_targets: &'a [String],
    pub project_targets: &'a BTreeSet<String>,
    pub native_agents: &'a crate::compiler::NativeAgentsPolicy,
    pub model_router: Option<&'a mut crate::compiler::native_agents::NativeModelRoutingRuntime<'b>>,
    pub old_lock: &'a LockFile,
    pub force: bool,
}

impl Context<'_, '_> {
    fn is_machine_local(&self, source: &str, target_root: &str) -> bool {
        is_machine_local(self.project_targets, source, target_root)
    }
}

/// Whether `source`'s output on `target_root` is for this machine only: a layer's content, or
/// anything on a target only `mars.local.toml` names (the canonical `.mars` store is not one).
fn is_machine_local(project_targets: &BTreeSet<String>, source: &str, target_root: &str) -> bool {
    crate::layer::is_machine_local(source)
        || (target_root != CANONICAL_TARGET_ROOT && !project_targets.contains(target_root))
}

/// The one machine-local decision for a sync, computed once before layer ranking:
/// - withheld candidates have already been removed from the candidate lists,
/// - `held_out_outputs` are git-tracked outputs whose records are dropped from `old_lock` (with
///   non-agent folder records carried on `loaded.carried` so `info/exclude` keeps hiding Mars's
///   untracked files in those folders) and whose writes are skipped (via `adopted_paths` and
///   `TargetItem::skip_targets`),
/// - `shared_exclude_files` are unignored, untracked shared config files holding only
///   machine-local entries, read directly by [`exclude_paths`].
#[derive(Debug, Default)]
pub(crate) struct Decision {
    pub held_out_outputs: HashSet<(String, String)>,
    pub shared_exclude_files: BTreeSet<PathBuf>,
    pub held_back_skills: HashSet<String>,
}

struct Output {
    target: String,
    dest_rel: String,
    path: PathBuf,
}

#[allow(clippy::too_many_arguments)]
fn outputs(
    layout: &Layout,
    kind: ItemKind,
    dest: &DestPath,
    source: &str,
    item: Option<&TargetItem>,
    managed_targets: &[String],
    native_agents: &crate::compiler::NativeAgentsPolicy,
    model_router: Option<&mut crate::compiler::native_agents::NativeModelRoutingRuntime<'_>>,
) -> Vec<Output> {
    let mut out = vec![Output {
        target: CANONICAL_TARGET_ROOT.to_string(),
        dest_rel: dest.to_string(),
        path: dest.resolve(layout.store()),
    }];
    let agent_harnesses: Vec<mars_schema::HarnessId> = if kind == ItemKind::Agent {
        let offered: Vec<mars_schema::HarnessId> = managed_targets
            .iter()
            .filter(|target| crate::layer::offered_to(source, kind, target))
            .filter_map(|target| crate::harness::registry::harness_for_target(target))
            .collect();
        match item {
            Some(item) => crate::compiler::native_agents::qualifying_agent_harnesses_for_item(
                item,
                native_agents,
                &offered,
                model_router,
            ),
            None => native_agents.partition_harnesses(&offered).0,
        }
    } else {
        Vec::new()
    };
    for target in managed_targets {
        if !crate::layer::offered_to(source, kind, target) {
            continue;
        }
        let relative = match PackageDir::parse_canonical(kind, dest) {
            Some(dir) if dir.belongs_to(target) => dir.native(),
            Some(_) => continue,
            None => dest.to_string(),
        };
        let mut push = |rel: &str| {
            out.push(Output {
                path: layout.in_target(target, rel),
                dest_rel: rel.to_string(),
                target: target.clone(),
            })
        };
        if kind == ItemKind::Agent {
            if let Some(harness) = crate::harness::registry::harness_for_target(target) {
                if agent_harnesses.contains(&harness) {
                    let ext = crate::compiler::lowering::lowering(harness)
                        .agent
                        .extension();
                    push(&format!("agents/{}.{ext}", dest.item_name(kind)));
                }
            } else if native_agents.every_agent {
                push(&relative);
            }
        } else {
            push(&relative);
        }
    }
    out
}

fn tracked_outputs(
    ctx: &mut Context<'_, '_>,
    kind: ItemKind,
    dest: &DestPath,
    source: &str,
    item: Option<&TargetItem>,
) -> Vec<Output> {
    outputs(
        ctx.layout,
        kind,
        dest,
        source,
        item,
        ctx.managed_targets,
        ctx.native_agents,
        ctx.model_router.as_deref_mut(),
    )
    .into_iter()
    .filter(|out| {
        is_machine_local(ctx.project_targets, source, &out.target) && ctx.facts.tracked(&out.path)
    })
    .collect()
}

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

#[derive(Default)]
struct SharedFileInfo {
    has_machine_local: bool,
    has_unshadowed_project: bool,
    candidates: Vec<(ItemKind, String, String, String, &'static str)>,
}

fn display_path(facts: &Facts, path: &Path) -> String {
    facts
        .relative(path)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

#[allow(clippy::too_many_arguments)]
fn record_tracked_leave_out(
    ctx: &Context<'_, '_>,
    decision: &mut Decision,
    records: &mut Vec<crate::lock::YieldedRecord>,
    diag: &mut DiagnosticCollector,
    key: ClaimKey,
    source: &str,
    what: String,
    tracked: &[Output],
    project_claims: bool,
) {
    if !project_claims {
        for out in tracked {
            decision
                .held_out_outputs
                .insert((out.target.clone(), out.dest_rel.clone()));
        }
    }
    records.push(leave_out(
        diag,
        DiagnosticLevel::Warning,
        "machine-local-tracked-target",
        key,
        source,
        what,
        format!(
            "`{}` is tracked by git",
            display_path(ctx.facts, &tracked[0].path)
        ),
    ));
}

/// Compute the one machine-local [`Decision`] BEFORE the layer claim rule (`layer::yielded`).
#[allow(clippy::too_many_arguments)]
pub(super) fn decide(
    ctx: &mut Context<'_, '_>,
    collected_items: &mut Vec<TargetItem>,
    hook_claims: &mut Vec<HookClaim>,
    selected_mcp: &mut Vec<SelectedMcp>,
    yielded_hooks: &mut HashSet<(String, String, String)>,
    project: &ProjectClaims,
    invalid_hooks: &[InvalidDependencyHook],
    mcp_scan_failed: bool,
    diag: &mut DiagnosticCollector,
) -> (Decision, Vec<crate::lock::YieldedRecord>) {
    let mut non_ml: Vec<(ClaimKey, Layer)> =
        project.names().cloned().map(|k| (k, Layer::Own)).collect();
    let mut ml_candidates: Vec<(ClaimKey, Layer)> = Vec::new();
    let mut project_keys: HashSet<ClaimKey> = HashSet::new();
    let mut classify = |key: ClaimKey, source: &str, target: &str| {
        let layer = Layer::of(source);
        if ctx.is_machine_local(source, target) {
            ml_candidates.push((key, layer));
        } else {
            project_keys.insert(key.clone());
            non_ml.push((key, layer));
        }
    };
    for item in collected_items.iter() {
        let key = (
            item.id.kind,
            CANONICAL_TARGET_ROOT.to_string(),
            item.dest_path.item_name(item.id.kind),
        );
        classify(key, &item.source_name, CANONICAL_TARGET_ROOT);
    }
    for claim in hook_claims.iter() {
        let key = (
            ItemKind::Hook,
            claim.target_name.clone(),
            claim.parsed.def.name.clone(),
        );
        classify(key, &claim.parsed.source_name, &claim.target_name);
    }
    for sel in selected_mcp.iter() {
        let key = (
            ItemKind::McpServer,
            sel.dir.target().to_string(),
            sel.item.name.clone(),
        );
        classify(key, &sel.item.source_name, sel.dir.target());
    }

    // Use `layer::yielded` one layer at a time so an unwithholdable claim (`Own`, or `Project` on
    // a project target) shadows worse layers without letting one machine-local layer mask another.
    let mut shadowed = HashSet::new();
    for layer in [Layer::UserOwn, Layer::Host, Layer::Project, Layer::User] {
        shadowed.extend(crate::layer::yielded(
            non_ml
                .iter()
                .cloned()
                .chain(ml_candidates.iter().filter(|(_, l)| *l == layer).cloned()),
        ));
    }

    let owns = LockIndex::new(ctx.old_lock);
    let mars_dir = ctx.layout.store();
    let mut decision = Decision::default();
    let mut records = Vec::new();

    // 1. Tracked outputs and unmanaged `.mars/` collisions.
    collected_items.retain_mut(|item| {
        let name = item.dest_path.item_name(item.id.kind);
        let key = (
            item.id.kind,
            CANONICAL_TARGET_ROOT.to_string(),
            name.clone(),
        );
        if shadowed.contains(&(key.clone(), Layer::of(&item.source_name))) {
            return true;
        }
        let tracked = tracked_outputs(
            ctx,
            item.id.kind,
            &item.dest_path,
            &item.source_name,
            Some(item),
        );
        if !tracked.is_empty() {
            let canonical_tracked = tracked.iter().any(|o| o.target == CANONICAL_TARGET_ROOT);
            let project_claims = project_keys.contains(&key);
            if crate::layer::is_machine_local(&item.source_name)
                && (project_claims || canonical_tracked)
            {
                record_tracked_leave_out(
                    ctx,
                    &mut decision,
                    &mut records,
                    diag,
                    key,
                    &item.source_name,
                    format!("{} `{name}`", item.id.kind),
                    &tracked,
                    project_claims,
                );
                return false;
            }
            for out in tracked
                .into_iter()
                .filter(|o| o.target != CANONICAL_TARGET_ROOT)
            {
                let target = out.target.clone();
                item.skip_targets.push(target.clone());
                record_tracked_leave_out(
                    ctx,
                    &mut decision,
                    &mut records,
                    diag,
                    (item.id.kind, target.clone(), name.clone()),
                    &item.source_name,
                    format!("{} `{name}` on `{target}`", item.id.kind),
                    &[out],
                    false,
                );
            }
        }
        if crate::layer::is_machine_local(&item.source_name)
            && crate::sync::target::unmanaged_collision(mars_dir, &owns, item, ctx.force)
        {
            crate::sync::report_unmanaged_collision(mars_dir, item, diag);
            if item.id.kind == ItemKind::Skill {
                decision.held_back_skills.insert(item.id.name.to_string());
            }
            return false;
        }
        true
    });

    // Per-target items (hooks, dir-backed MCP): hold-out unit is the item on that target.
    hook_claims.retain(|claim| {
        let source = &claim.parsed.source_name;
        if !ctx.is_machine_local(source, &claim.target_name) {
            return true;
        }
        let name = &claim.parsed.def.name;
        let key = (ItemKind::Hook, claim.target_name.clone(), name.clone());
        if shadowed.contains(&(key.clone(), Layer::of(source))) {
            return true;
        }
        let tracked = tracked_outputs(
            ctx,
            ItemKind::Hook,
            &claim.item.dest_path,
            source,
            Some(&claim.item),
        );
        if !tracked.is_empty() {
            let project_claims = project_keys.contains(&key);
            record_tracked_leave_out(
                ctx,
                &mut decision,
                &mut records,
                diag,
                key,
                source,
                format!("hook `{name}` on `{}`", claim.target_name),
                &tracked,
                project_claims,
            );
            yielded_hooks.insert((claim.target_name.clone(), source.clone(), name.clone()));
            return false;
        }
        if crate::sync::target::unmanaged_collision(mars_dir, &owns, &claim.item, ctx.force) {
            crate::sync::report_unmanaged_collision(mars_dir, &claim.item, diag);
            yielded_hooks.insert((claim.target_name.clone(), source.clone(), name.clone()));
            return false;
        }
        true
    });

    selected_mcp.retain(|sel| {
        let target = sel.dir.target();
        let source = &sel.item.source_name;
        if !sel.item.uses_dir_token() || !ctx.is_machine_local(source, target) {
            return true;
        }
        let name = &sel.item.name;
        let key = (ItemKind::McpServer, target.to_string(), name.clone());
        if shadowed.contains(&(key.clone(), Layer::of(source))) {
            return true;
        }
        let canonical = sel.dir.canonical();
        let tracked = tracked_outputs(ctx, ItemKind::McpServer, &canonical, source, None);
        if !tracked.is_empty() {
            let project_claims = project_keys.contains(&key);
            record_tracked_leave_out(
                ctx,
                &mut decision,
                &mut records,
                diag,
                key,
                source,
                format!("MCP server `{name}` on `{target}`"),
                &tracked,
                project_claims,
            );
            return false;
        }
        let disk_path = canonical.resolve(mars_dir);
        if !ctx.force
            && !owns.contains_installed_output(CANONICAL_TARGET_ROOT, &canonical)
            && disk_path.exists()
            && !crate::hash::compute_hash(&disk_path, ItemKind::McpServer)
                .ok()
                .zip(crate::hash::compute_hash(sel.item.server_dir(), ItemKind::McpServer).ok())
                .is_some_and(|(disk, src)| disk == src)
        {
            crate::sync::report_unmanaged_collision_path(source, &canonical, true, diag);
            return false;
        }
        true
    });

    // 2. Shared config files: use `layer::yielded` on surviving claims so only unshadowed
    //    project entries force withholding.
    let post_tracked_yielded = crate::layer::yielded(
        project
            .names()
            .cloned()
            .map(|k| (k, Layer::Own))
            .chain(hook_claims.iter().map(|c| {
                (
                    (
                        ItemKind::Hook,
                        c.target_name.clone(),
                        c.parsed.def.name.clone(),
                    ),
                    Layer::of(&c.parsed.source_name),
                )
            }))
            .chain(selected_mcp.iter().map(|s| {
                (
                    (
                        ItemKind::McpServer,
                        s.dir.target().to_string(),
                        s.item.name.clone(),
                    ),
                    Layer::of(&s.item.source_name),
                )
            })),
    );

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
        let add_shared = |files: &mut BTreeMap<PathBuf, SharedFileInfo>,
                          path: PathBuf,
                          kind: ItemKind,
                          source: &str,
                          name: &str,
                          noun: &'static str| {
            let key = (kind, target_root.clone(), name.to_string());
            let layer = Layer::of(source);
            if ctx.is_machine_local(source, target_root) {
                let info = files.entry(path).or_default();
                info.has_machine_local = true;
                if !shadowed.contains(&(key, layer)) {
                    info.candidates.push((
                        kind,
                        target_root.clone(),
                        source.to_string(),
                        name.to_string(),
                        noun,
                    ));
                }
            } else if !post_tracked_yielded.contains(&(key, layer)) {
                files.entry(path).or_default().has_unshadowed_project = true;
            }
        };

        if target_is_project {
            for (kind, prefix) in [
                (ItemKind::McpServer, Some(MCP_KIND.key_prefix)),
                (ItemKind::Hook, hook_prefix(target_root)),
            ] {
                if let Some(path) = prefix.and_then(file_for)
                    && project
                        .names()
                        .any(|(k, t, _)| *k == kind && t == target_root)
                {
                    files.entry(path).or_default().has_unshadowed_project = true;
                }
            }
        }
        if let Some(path) = file_for(MCP_KIND.key_prefix) {
            for sel in selected_mcp
                .iter()
                .filter(|s| s.dir.belongs_to(target_root))
            {
                add_shared(
                    &mut files,
                    path.clone(),
                    ItemKind::McpServer,
                    &sel.item.source_name,
                    &sel.item.name,
                    "MCP server",
                );
            }
            if mcp_scan_failed {
                files.entry(path).or_default().has_unshadowed_project = true;
            }
        }
        if let Some(path) = hook_prefix(target_root).and_then(file_for) {
            for claim in hook_claims.iter().filter(|c| c.target_name == *target_root) {
                add_shared(
                    &mut files,
                    path.clone(),
                    ItemKind::Hook,
                    &claim.parsed.source_name,
                    &claim.parsed.def.name,
                    "hook",
                );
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

    let untracked: Vec<&PathBuf> = files.keys().filter(|p| !ctx.facts.tracked(p)).collect();
    let ignored = ignored(ctx.layout, ctx.facts, &untracked);
    let recorded = locked_files(ctx.layout, ctx.old_lock);

    let mut withheld: HashSet<(ItemKind, String, String, String)> = HashSet::new();
    for (path, info) in &files {
        let file = display_path(ctx.facts, path);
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
            decision.shared_exclude_files.insert(path.clone());
            continue;
        };
        for (kind, target, source, name, noun) in &info.candidates {
            if withheld.insert((*kind, target.clone(), source.clone(), name.clone())) {
                records.push(leave_out(
                    diag,
                    DiagnosticLevel::Warning,
                    "machine-local-entry-withheld",
                    (*kind, target.clone(), name.clone()),
                    source,
                    format!("{noun} `{name}`"),
                    why.clone(),
                ));
            }
        }
    }

    hook_claims.retain(|c| {
        let key = (
            ItemKind::Hook,
            c.target_name.clone(),
            c.parsed.source_name.clone(),
            c.parsed.def.name.clone(),
        );
        if withheld.contains(&key) {
            yielded_hooks.insert((key.1, key.2, key.3));
            false
        } else {
            true
        }
    });
    selected_mcp.retain(|s| {
        !withheld.contains(&(
            ItemKind::McpServer,
            s.dir.target().to_string(),
            s.item.source_name.clone(),
            s.item.name.clone(),
        ))
    });

    (decision, records)
}

/// Drop any previously-recorded machine-local output that git now tracks (even when the source
/// no longer offers the item, e.g. `--exclude-provided`), so removal passes never delete it.
pub(crate) fn hold_out_tracked_old_records(
    ctx: &mut Context<'_, '_>,
    target: &TargetState,
    decision: &mut Decision,
) {
    let mut project_owned: HashSet<(String, String)> = HashSet::new();
    for i in target
        .items
        .values()
        .filter(|i| !crate::layer::is_machine_local(&i.source_name))
    {
        for o in outputs(
            ctx.layout,
            i.id.kind,
            &i.dest_path,
            &i.source_name,
            Some(i),
            ctx.managed_targets,
            ctx.native_agents,
            ctx.model_router.as_deref_mut(),
        ) {
            if !is_machine_local(ctx.project_targets, &i.source_name, &o.target) {
                project_owned.insert((o.target, o.dest_rel));
            }
        }
    }
    for item in ctx.old_lock.items.values() {
        for out in &item.outputs {
            let key = (out.target_root.clone(), out.dest_path.as_str().to_string());
            if ctx.is_machine_local(&item.source, &out.target_root)
                && !decision.held_out_outputs.contains(&key)
                && !project_owned.contains(&key)
                && ctx
                    .facts
                    .tracked(&out.dest_path.resolve(&ctx.layout.target(&out.target_root)))
            {
                decision.held_out_outputs.insert(key);
            }
        }
    }
}

/// Every path to list in this work tree's `info/exclude` block before `apply_plan` writes
/// anything. Read-only: reads [`Decision`] and adds rendered hook files and store paths.
#[allow(clippy::too_many_arguments)]
pub(crate) fn exclude_paths<'s>(
    layout: &Layout,
    facts: &Facts,
    decision: &Decision,
    carried: &LockFile,
    target: &TargetState,
    rendered: &RenderedHooks,
    managed_targets: &[String],
    project_targets: &BTreeSet<String>,
    native_agents: &crate::compiler::NativeAgentsPolicy,
    mut model_router: Option<&mut crate::compiler::native_agents::NativeModelRoutingRuntime<'_>>,
    sources: impl Iterator<Item = &'s str>,
) -> BTreeSet<PathBuf> {
    let machine_local =
        |source: &str, target_root: &str| is_machine_local(project_targets, source, target_root);

    let mut exclude = decision.shared_exclude_files.clone();
    for target_root in managed_targets {
        for (dir, item) in target.selected_hooks_for_target(target_root) {
            if !machine_local(&item.source_name, target_root) {
                continue;
            }
            let written = match rendered.get(dir) {
                HookOutput::Merge(_) => &[][..],
                HookOutput::Keyed(output) => &output.files,
                HookOutput::File(output) => &output.files,
            };
            for file in written {
                let path = layout.in_target(target_root, &file.path);
                if !facts.tracked(&path) {
                    exclude.insert(path);
                }
            }
        }
    }
    for item in target.items.values() {
        for out in outputs(
            layout,
            item.id.kind,
            &item.dest_path,
            &item.source_name,
            Some(item),
            managed_targets,
            native_agents,
            model_router.as_deref_mut(),
        ) {
            if machine_local(&item.source_name, &out.target)
                && !decision
                    .held_out_outputs
                    .contains(&(out.target, out.dest_rel))
            {
                exclude.insert(out.path);
            }
        }
    }
    for kept in carried.items.values() {
        for out in &kept.outputs {
            if machine_local(&kept.source, &out.target_root) {
                exclude.insert(out.dest_path.resolve(&layout.target(&out.target_root)));
            }
        }
    }

    let mut store: Vec<PathBuf> = sources
        .filter(|source| crate::layer::is_machine_local(source))
        .map(|source| layout.store().join("staging").join(source))
        .collect();
    store.extend(layout.machine_lock());
    if store.len() == 1 && exclude.is_empty() && target.yielded_items().is_empty() {
        store.pop();
    }
    let store_candidates: Vec<&PathBuf> =
        store.iter().filter(|path| !facts.tracked(path)).collect();
    let ignored = ignored(layout, facts, &store_candidates);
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
