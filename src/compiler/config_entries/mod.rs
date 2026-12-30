//! Config-entry compiler lane for MCP servers and hooks.
//!
//! This module owns config-entry lowering and writes. MCP and hook selection
//! come from the target build that also selects installed content.

pub(crate) mod file_hooks;
mod install_dir;
mod leftover;
pub(crate) mod render;
use crate::layout::Layout;
use crate::sync::target::SelectedHook;
use std::collections::{BTreeMap, BTreeSet};

use crate::compiler::mcp::{ParsedMcpItem, lower_transport};
use crate::conflict_saves::ConflictSaves;
use crate::diagnostic::DiagnosticCollector;
use crate::lock::{ConfigEntryRecord, CreatedFiles};
use crate::surface_ownership::retention::{RemovalOperation, RemovalReport};
use crate::sync::AppliedState;
use crate::sync::package_dir::PackageDir;
use crate::target::keyed_entries::{self, KeyedKind};
use crate::target::mcp_file::{self, MCP_KIND};
use crate::target::plugin::HOOK_ENTRY_KIND;
use crate::target::{HOOK_KEY_PREFIX, HookEntry, McpDirs, McpServerEntry};
use crate::target_sync::removal::Removal;
use crate::types::MarsContext;
use file_hooks::{file_hook_output_preserve_paths, kept_file_outputs, write_file_hook_outputs};
use install_dir::InstallDirs;
use leftover::Notes;
use mars_schema::hooks::HookOutput;
use render::{RenderedHooks, lower_keyed_output, lower_merge_outputs};

pub(crate) struct ConfigEntryCompilation {
    pub records: BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    pub emitted_outputs: Vec<crate::lock::CompiledNativeOutput>,
    pub rewritten_outputs: Vec<(String, String)>,
    /// Keyed-entry config files this run wrote or deleted, as `(target_root, file path, what
    /// it holds)`.
    pub config_files_changed: Vec<(String, String, crate::target::KeyedKind)>,
    /// Generated hook files that lost their record: deleted, already gone, or kept as edited.
    pub removed_outputs: Vec<(String, String)>,
    /// Those of them this run deleted.
    pub deleted_outputs: Vec<(String, String)>,
    /// The config files of the managed targets that are Mars's after this run.
    pub created_files: CreatedFiles,
}

/// The caller owns eligibility checks, including whether an installed MCP
/// directory is current, and supplies each item's directory tokens with it: the
/// replacements for `${MARS_MCP_DIR}` in a server's command and arguments.
pub(crate) fn lower_mcp_servers(mcp: &[(McpDirs, &ParsedMcpItem)]) -> Vec<McpServerEntry> {
    mcp.iter()
        .map(|(dir, parsed)| McpServerEntry {
            name: parsed.name.clone(),
            transport: lower_transport(parsed, dir),
            eager_tools: parsed.def.eager_tools.clone(),
            source: parsed.source_name.clone(),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_config_entries(
    ctx: &MarsContext,
    applied: &AppliedState,
    ownership_lock: &mut crate::lock::InstalledRecords,
    target_outcomes: &[crate::target_sync::TargetSyncOutcome],
    rendered_hooks: &RenderedHooks,
    saves: &ConflictSaves,
    dry_run: bool,
    force: bool,
    preview_warnings: bool,
    diag: &mut DiagnosticCollector,
) -> ConfigEntryCompilation {
    use crate::compiler::mcp::check_env_refs;

    let effective = &applied.planned.targeted.resolved.loaded.effective;
    let target_roots: Vec<String> =
        crate::config::targets::managed_targets(&effective.project.settings);
    let old_lock = &applied.planned.targeted.resolved.loaded.old_lock.installed;
    let dirs = InstallDirs::new(
        &ctx.layout,
        &applied.planned.targeted.resolved.loaded.config,
    );
    let mut notes = Notes::default();
    let mut elsewhere = leftover::Records::new();

    // Env ref preflight (non-strict by default). A server selected for several
    // targets is one server to check.
    let mut checked_mcp = std::collections::HashSet::new();
    let selected_mcp = applied
        .planned
        .targeted
        .target
        .selected_mcp()
        .map(|(_, item)| item)
        .filter(|item| checked_mcp.insert((&item.source_name, &item.source_path)))
        .cloned()
        .collect::<Vec<_>>();
    if let Err(e) = check_env_refs(&selected_mcp, false, diag) {
        diag.warn_advisory("mcp-env", format!("MCP env check failed: {e}"));
    }

    let mut desired_records: BTreeMap<String, BTreeMap<String, ConfigEntryRecord>> =
        BTreeMap::new();
    let mut desired_keyed: DesiredKeyed = BTreeMap::new();
    let mut pending_hooks: BTreeMap<String, Vec<HookEntry>> = BTreeMap::new();
    let mut pending_file_writes: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
    let mut desired_file_outputs = std::collections::BTreeSet::new();
    let emitted_outputs = Vec::new();
    let mut removed_outputs = Vec::new();
    let mut deleted_outputs = Vec::new();
    let mut merged = MergedHooks::new();

    // First lower every target without mutating its config. Stale hook removal
    // is name-based across native events, so it must run before replacement
    // bindings with the same name are written.
    for target_root in &target_roots {
        let Some(spec) = crate::target::spec(target_root) else {
            continue;
        };
        let installed_hooks = applied
            .planned
            .targeted
            .target
            .selected_hooks_for_target(target_root)
            .filter(|hook| emits_installed_copy(&hook.dir, target_outcomes))
            .collect::<Vec<_>>();
        let selected_mcp = applied
            .planned
            .targeted
            .target
            .selected_mcp_for_target(target_root)
            .filter(|(dir, item)| {
                // A server whose `command`/`args` name no directory has nothing
                // to wait for: its entry is all it installs.
                !item.uses_dir_token() || emits_installed_copy(dir, target_outcomes)
            })
            .collect::<Vec<_>>();
        let mcp_servers = selected_mcp
            .iter()
            .map(|(dir, item)| dirs.server(spec, target_root, &dir.native(), item))
            .collect::<Vec<_>>();
        let servers_elsewhere = selected_mcp
            .iter()
            .filter_map(|(dir, item)| dirs.server_elsewhere(spec, target_root, &dir.native(), item))
            .collect::<Vec<_>>();

        let mut merge_outputs = Vec::new();
        let mut outputs_elsewhere = Vec::new();
        let mut keyed_hooks = Vec::new();
        let mut file_writes = Vec::new();
        for hook in &installed_hooks {
            let SelectedHook { dir, item, .. } = hook;
            let placed = rendered_hooks.get(dir);
            for machine_path in &placed.machine_paths {
                notes.add(
                    target_root,
                    &format!("machine-path:{}", item.def.name),
                    &serde_json::json!(placed.machine_paths),
                    "hook-machine-path",
                    format!(
                        "hook `{}`{}: the files Mars writes in `{target_root}` still name a folder of this machine, so a committed copy fails elsewhere: {machine_path}",
                        item.def.name,
                        render::from_source(item),
                    ),
                    diag,
                );
            }
            if let Some(HookOutput::Merge(output)) = &placed.elsewhere {
                outputs_elsewhere.push((*hook, output));
            }
            match &placed.output {
                HookOutput::Merge(output) => merge_outputs.push((*hook, output)),
                HookOutput::Keyed(output) => {
                    keyed_hooks.push(lower_keyed_output(item, output));
                    for file in &output.files {
                        desired_file_outputs.insert((target_root.clone(), file.path.clone()));
                        file_writes.push((
                            dir.canonical().as_str().to_string(),
                            file.path.clone(),
                            file.content.clone(),
                        ));
                    }
                }
                HookOutput::File(output) => {
                    for file in &output.files {
                        desired_file_outputs.insert((target_root.clone(), file.path.clone()));
                        file_writes.push((
                            dir.canonical().as_str().to_string(),
                            file.path.clone(),
                            file.content.clone(),
                        ));
                    }
                }
            }
        }

        let mut kept_records = BTreeMap::new();
        let mut kept_entries = Vec::new();
        for kept in applied.planned.targeted.target.kept_hooks() {
            let Some(dir) = kept.dirs.iter().find(|dir| dir.belongs_to(target_root)) else {
                continue;
            };
            desired_file_outputs.extend(
                kept_file_outputs(old_lock, dir)
                    .into_iter()
                    .map(|path| (target_root.clone(), path)),
            );
            // A keyed hook is one entry named after the hook; the old record is its value.
            if let Some(record) = old_lock
                .config_entries
                .get(target_root)
                .and_then(|records| records.get(&HOOK_ENTRY_KIND.key(&kept.name)))
            {
                match serde_json::from_str(&record.emitted_json) {
                    Ok(value) => keyed_hooks.push(keyed_entries::Rendered {
                        name: kept.name.clone(),
                        value,
                    }),
                    Err(error) => diag.warn(
                        "hook-invalid-kept",
                        format!("cannot keep hook `{}` for `{target_root}`: its record is unreadable ({error})", kept.name),
                    ),
                }
            }
            for (key, record) in old_lock
                .config_entries
                .get(target_root)
                .into_iter()
                .flatten()
            {
                let Some((event, name)) =
                    HookEntry::parse_key(key).filter(|(_, name)| *name == kept.name)
                else {
                    continue;
                };
                match serde_json::from_str(&record.emitted_json) {
                    Ok(entries) => {
                        kept_entries.push((
                            kept.rank,
                            HookEntry {
                                name: name.to_string(),
                                native_event: event.to_string(),
                                entries,
                            },
                        ));
                        kept_records.insert(key.clone(), record.clone());
                    }
                    Err(error) => diag.warn(
                        "hook-invalid-kept",
                        format!("cannot keep `{key}` for `{target_root}`: its record is unreadable ({error})"),
                    ),
                }
            }
        }

        let hooks = lower_merge_outputs(&merge_outputs, kept_entries);

        // Render each server once. Lossiness warnings come with the render, so
        // they run even on dry runs.
        let rendered = spec
            .mcp
            .map(|file| mcp_file::render_all(&file, target_root, &mcp_servers, diag))
            .unwrap_or_default();
        let mut rendered = rendered;
        if let Some(file) = spec.mcp {
            let mut muted = DiagnosticCollector::new();
            let servers = mcp_file::render_all(&file, target_root, &servers_elsewhere, &mut muted);
            let hooks = lower_merge_outputs(&outputs_elsewhere, Vec::new());
            elsewhere.insert(
                target_root.clone(),
                servers
                    .iter()
                    .map(|server| (server.key(&MCP_KIND), server.record()))
                    .chain(hooks.iter().map(|hook| (hook.key(), hook.record())))
                    .collect(),
            );
        }
        if let Some(file) = spec.mcp
            && applied.planned.targeted.target.mcp_scan_failed()
        {
            // Which source a recorded server came from is not recorded, so every server the
            // last sync installed and this one did not select stays.
            for (key, record) in old_lock
                .config_entries
                .get(target_root)
                .into_iter()
                .flatten()
            {
                let Some(name) = key.strip_prefix(MCP_KIND.key_prefix) else {
                    continue;
                };
                if rendered
                    .iter()
                    .all(|server| server.name != file.server_name(name))
                    && let Ok(value) = serde_json::from_str(&record.emitted_json)
                {
                    rendered.push(keyed_entries::Rendered {
                        name: name.to_string(),
                        value,
                    });
                }
            }
        }
        let keyed: Vec<(KeyedKind, keyed_entries::Rendered)> = rendered
            .into_iter()
            .map(|server| (MCP_KIND, server))
            .chain(spec.fixed_entries(&ctx.layout))
            .chain(keyed_hooks.into_iter().map(|hook| (HOOK_ENTRY_KIND, hook)))
            .collect();
        let target_records: BTreeMap<_, _> = keyed
            .iter()
            .map(|(kind, entry)| (entry.key(kind), entry.record()))
            .chain(hooks.iter().map(|hook| {
                let key = hook.key();
                let record = kept_records
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| hook.record());
                (key, record)
            }))
            .collect();
        if !target_records.is_empty() {
            desired_records.insert(target_root.clone(), target_records);
        }
        if !keyed.is_empty() {
            desired_keyed.insert(target_root.clone(), keyed);
        }
        if !hooks.is_empty() {
            pending_hooks.insert(target_root.clone(), hooks);
        }
        if !file_writes.is_empty() {
            pending_file_writes.insert(target_root.clone(), file_writes);
        }
    }

    // What follows is about the files in the targets. Only `--diff` and a real sync report on
    // those; another dry run (`mars validate`) goes through the same steps without a word.
    let mut muted = DiagnosticCollector::new();
    let muted_run = dry_run && !preview_warnings;
    let files_diag = if muted_run { &mut muted } else { &mut *diag };

    let mut previous_records = old_lock.config_entries.clone();
    if dirs.is_portable() {
        leftover::settle(
            &ctx.layout,
            &target_roots,
            leftover::Plan {
                previous: &mut previous_records,
                desired: &mut desired_records,
                hooks: &mut pending_hooks,
                keyed: &mut desired_keyed,
                elsewhere: &elsewhere,
            },
            force,
            saves,
            &mut notes,
            files_diag,
        );
    }
    let previous_records = &previous_records;

    // Codex skips a hook it has not been told to trust, keyed on its position in the file;
    // `hooks.json` before this sync is what the user last reviewed.
    let trust_before = trust_snapshots(ctx, &target_roots);

    let created_before = &old_lock.created_files;
    let mut created_files = CreatedFiles::new();
    let retention =
        crate::surface_ownership::retention::RemovalPlan::build(previous_records, &desired_records)
            .execute(
                |operation, diag| {
                    // A target with desired hooks is reconciled there, in one
                    // load-and-save; removing it here too would save the file twice.
                    if pending_hooks.contains_key(operation.target_root()) {
                        return RemovalReport::confirmed();
                    }
                    remove_hooks(
                        operation,
                        &ctx.layout,
                        (created_before, &mut created_files),
                        dry_run,
                        &mut merged,
                        diag,
                    )
                },
                files_diag,
            );

    for (target_root, paths) in file_hook_output_preserve_paths(old_lock) {
        for dest_path in paths {
            let pair = (target_root.clone(), dest_path.clone());
            if desired_file_outputs.contains(&pair) {
                continue;
            }
            let Some((kind, record)) =
                old_lock
                    .output_records_for_target(&target_root)
                    .find(|(_, record)| {
                        crate::target::dest_paths_equivalent(record.dest_path.as_str(), &dest_path)
                    })
            else {
                continue;
            };
            let path = ctx.layout.in_target(&target_root, &dest_path);
            match crate::target_sync::removal::remove_recorded(&path, kind, record, dry_run) {
                Removal::Absent => removed_outputs.push(pair),
                Removal::Removed => {
                    deleted_outputs.push(pair.clone());
                    removed_outputs.push(pair);
                }
                Removal::Kept => {
                    crate::target_sync::removal::report_kept(&target_root, &dest_path, files_diag);
                    removed_outputs.push(pair);
                }
                Removal::Failed(error) => {
                    crate::target_sync::removal::report_failed(&target_root, &error, files_diag);
                }
            }
        }
    }

    let KeyedReconciliation {
        records: keyed_records,
        removed: keyed_removed,
        files_changed: config_files_changed,
        created: keyed_created,
    } = reconcile_all_keyed(
        &ctx.layout,
        previous_records,
        &desired_keyed,
        created_before,
        force.then_some(saves),
        dry_run,
        files_diag,
    );
    created_files.extend(keyed_created);
    let (mut compiled, removed_hooks) = apply_replacement_writes(
        ctx,
        old_lock,
        ownership_lock,
        retention,
        pending_hooks,
        previous_records,
        pending_file_writes,
        &desired_records,
        force,
        dry_run,
        files_diag,
        emitted_outputs,
        removed_outputs,
        &mut merged,
        (created_before, &mut created_files),
    );
    warn_untrusted(&trust_before, &merged, files_diag);
    compiled.config_files_changed = config_files_changed;
    compiled.deleted_outputs = deleted_outputs;
    compiled.created_files = created_files;
    report_removed(&removed_hooks, &keyed_removed, dry_run, diag);
    for (target_root, records) in keyed_records.into_iter().chain(notes.into_records()) {
        compiled
            .records
            .entry(target_root)
            .or_default()
            .extend(records);
    }
    compiled
}

/// Each merged hook file a run changed, by target root, with where its handlers sit now.
pub(crate) type MergedHooks = BTreeMap<String, crate::target::hook_file::TrustPositions>;

fn trust_snapshots(ctx: &MarsContext, target_roots: &[String]) -> MergedHooks {
    target_roots
        .iter()
        .filter_map(|root| {
            let file = merge_file(root).filter(|merge| merge.trust_gated)?.file;
            let path = ctx.layout.in_target(root, file);
            Some((
                root.clone(),
                crate::target::hook_file::trust_positions(&path),
            ))
        })
        .collect()
}

/// Say which handlers of the trust-gated files in `before` need a review now that the files hold
/// what `merged` says.
fn warn_untrusted(before: &MergedHooks, merged: &MergedHooks, diag: &mut DiagnosticCollector) {
    for (root, previous) in before {
        let (Some(positions), Some(target)) =
            (merged.get(root), mars_schema::hooks::targets::target(root))
        else {
            continue;
        };
        let Some(merge) = target.merge_file() else {
            continue;
        };
        let changed = crate::target::hook_file::untrusted_positions(previous, positions, |event| {
            target.reads(event)
        });
        if changed.is_empty() {
            continue;
        }
        diag.warn_advisory(
            "codex-hooks-need-trust",
            format!(
                "`{root}/{}` has {} new or moved hook handler(s) ({}); open Codex and run `/hooks` to review and trust them. Codex skips them until then",
                merge.file,
                changed.len(),
                changed.join(", ")
            ),
        );
    }
}

/// `(target, file)` of `target_root`'s hook file in [`CreatedFiles`].
fn hook_file_key(target_root: &str, file: &str) -> (String, String) {
    (target_root.to_owned(), format!("{target_root}/{file}"))
}

/// Remove one target's recorded hook entries from the file they merge into, adding it to `merged`
/// when it changes. `created` is the files Mars created before, and the ones it has after.
pub(crate) fn remove_hooks(
    operation: RemovalOperation<'_>,
    layout: &Layout,
    created: (&CreatedFiles, &mut CreatedFiles),
    dry_run: bool,
    merged: &mut MergedHooks,
    diag: &mut DiagnosticCollector,
) -> RemovalReport {
    let target_root = operation.target_root().to_owned();
    let (target_dir, removal) = operation.into_parts(layout);
    let (before, after) = created;
    let report = match hook_file(&target_root) {
        Some(file) => {
            let key = hook_file_key(&target_root, file);
            let was = before.contains(&key);
            let removed = crate::target::hook_file::remove_recorded(
                &target_dir.join(file),
                &removal.prior_records,
                &target_root,
                was,
                dry_run,
                diag,
            );
            if removed.as_ref().map_or(was, |removed| removed.created) {
                after.insert(key);
            }
            removed.map_or_else(
                |error| RemovalReport::failed(error, removal.prior_records.clone()),
                |removed| {
                    merged.extend(
                        removed
                            .positions
                            .map(|positions| (target_root.clone(), positions)),
                    );
                    RemovalReport::confirmed()
                },
            )
        }
        None => RemovalReport::confirmed(),
    };
    report.context(format!("hooks in `{target_root}` were not removed"))
}

pub(crate) fn report_removed(
    hooks: &BTreeMap<String, Vec<String>>,
    keyed: &BTreeMap<String, Vec<String>>,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) {
    let removed = if dry_run { "would remove" } else { "removed" };
    for target_root in hooks.keys().chain(keyed.keys()).collect::<BTreeSet<_>>() {
        let keys: Vec<&str> = [hooks.get(target_root), keyed.get(target_root)]
            .into_iter()
            .flatten()
            .flatten()
            .map(String::as_str)
            .collect();
        if keys.is_empty() {
            continue;
        }
        diag.info(
            "stale-config-entry",
            format!(
                "{removed} stale config entries from `{target_root}`: {}",
                keys.join(", ")
            ),
        );
    }
}

/// What each target wants in its keyed files, by target root.
type DesiredKeyed = BTreeMap<String, Vec<(KeyedKind, keyed_entries::Rendered)>>;

pub(crate) struct KeyedReconciliation {
    pub records: BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    pub removed: BTreeMap<String, Vec<String>>,
    /// `(target_root, file path, what the file holds)` of each file written or deleted (or, in
    /// a dry run, to be).
    pub files_changed: Vec<(String, String, crate::target::KeyedKind)>,
    /// The files Mars created, of those it reconciled, that are still its own.
    pub created: CreatedFiles,
}

fn save_config(
    saves: &ConflictSaves,
    target: &str,
    file: &str,
    path: &std::path::Path,
    diag: &mut DiagnosticCollector,
) -> bool {
    match crate::target::config_destination(path) {
        Ok(destination) => saves.save_or_keep(target, file, &destination, diag),
        Err(error) => {
            diag.error(
                "conflict-save-failed",
                format!("could not save `{file}`: {error}"),
            );
            false
        }
    }
}

/// Reconcile every keyed section each target's adapter declares: a target no longer managed
/// still gets its recorded entries removed. `force` also takes over an entry that is not Mars's or
/// was edited, once the file is in its save folder. `created_before` is the files Mars created.
pub(crate) fn reconcile_all_keyed(
    layout: &Layout,
    previous_records: &BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    desired: &DesiredKeyed,
    created_before: &CreatedFiles,
    force: Option<&ConflictSaves>,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> KeyedReconciliation {
    let mut out = KeyedReconciliation {
        records: BTreeMap::new(),
        removed: BTreeMap::new(),
        files_changed: Vec::new(),
        created: CreatedFiles::new(),
    };
    let no_records = BTreeMap::new();
    for target_root in previous_records
        .keys()
        .chain(desired.keys())
        .collect::<BTreeSet<_>>()
    {
        let previous = previous_records.get(target_root).unwrap_or(&no_records);
        for (kind, section) in crate::target::keyed_sections(target_root) {
            let wanted: Vec<_> = desired
                .get(target_root)
                .into_iter()
                .flatten()
                .filter(|(wanted_kind, _)| *wanted_kind == kind)
                .map(|(_, entry)| entry.clone())
                .collect();
            let force = force.is_some_and(|saves| {
                let inside = section.path.strip_prefix(&format!("{target_root}/"));
                !keyed_entries::takes_over(&kind, &section, layout, previous, &wanted)
                    || save_config(
                        saves,
                        target_root,
                        inside.unwrap_or(section.path),
                        &layout.file(section.path),
                        diag,
                    )
            });
            let file = (target_root.clone(), section.path.to_owned());
            let reconciled = keyed_entries::reconcile(
                &kind,
                &section,
                layout,
                target_root,
                previous,
                &wanted,
                force,
                created_before.contains(&file),
                dry_run,
                diag,
            );
            if reconciled.created {
                out.created.insert(file);
            }
            if !reconciled.records.is_empty() {
                out.records
                    .entry(target_root.clone())
                    .or_default()
                    .extend(reconciled.records);
            }
            out.removed
                .entry(target_root.clone())
                .or_default()
                .extend(reconciled.removed);
            if reconciled.changed {
                out.files_changed
                    .push((target_root.clone(), section.path.to_string(), kind));
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn apply_replacement_writes(
    ctx: &MarsContext,
    old_lock: &crate::lock::InstalledRecords,
    ownership_lock: &mut crate::lock::InstalledRecords,
    retention: crate::surface_ownership::retention::RetentionPlan,
    pending_hooks: BTreeMap<String, Vec<HookEntry>>,
    prior_records: &BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    pending_file_writes: BTreeMap<String, Vec<(String, String, String)>>,
    desired_records: &BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    force: bool,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
    mut emitted_outputs: Vec<crate::lock::CompiledNativeOutput>,
    removed_outputs: Vec<(String, String)>,
    merged: &mut MergedHooks,
    created: (&CreatedFiles, &mut CreatedFiles),
) -> (ConfigEntryCompilation, BTreeMap<String, Vec<String>>) {
    let (created_before, created_after) = created;
    // A target's recorded and desired hooks are reconciled in `hook_file::replace`,
    // after keyed-entry reconcile, so the file is loaded after every other writer of it is done. A failed
    // write leaves the file as it was, so the target keeps its prior records.
    let mut written_records = BTreeMap::<String, BTreeMap<String, ConfigEntryRecord>>::new();
    let mut failed_targets = BTreeSet::new();
    for (target_root, hooks) in pending_hooks {
        let Some(permit) = retention.write_permit(&target_root) else {
            diag.info(
                "config-entry-suppressed",
                format!("not writing Hook entries to `{target_root}`: prior removal unconfirmed"),
            );
            continue;
        };
        let write = permit.bind_hooks(hooks);
        let keys: Vec<String> = write.hooks().iter().map(HookEntry::key).collect();
        let Some(merge) = merge_file(write.target_root()) else {
            continue;
        };
        let (target_dir, hooks) = write.into_parts(&ctx.layout);
        let prior = prior_records.get(&target_root);
        let file = hook_file_key(&target_root, merge.file);
        let was = created_before.contains(&file);
        let written = crate::target::hook_file::replace(
            &target_dir.join(merge.file),
            prior.unwrap_or(&BTreeMap::new()),
            &target_root,
            &hooks,
            was,
            dry_run,
            diag,
        );
        if written.as_ref().map_or(was, |written| written.created) {
            created_after.insert(file);
        }
        let positions = match written {
            Ok(written) => written.positions,
            Err(error) => {
                diag.error(
                    "config-entry-write",
                    format!("hooks in `{target_root}` were not written: {error}"),
                );
                written_records
                    .entry(target_root.clone())
                    .or_default()
                    .extend(
                        prior
                            .into_iter()
                            .flatten()
                            .filter(|(key, _)| key.starts_with(HOOK_KEY_PREFIX))
                            .map(|(key, record)| (key.clone(), record.clone())),
                    );
                failed_targets.insert(target_root);
                continue;
            }
        };
        merged.extend(positions.map(|positions| (target_root.clone(), positions)));
        written_records
            .entry(target_root.clone())
            .or_default()
            .extend(
                desired_records
                    .get(&target_root)
                    .into_iter()
                    .flatten()
                    .filter(|(key, _)| keys.contains(key))
                    .map(|(key, record)| (key.clone(), record.clone())),
            );
    }

    let mut rewritten_outputs: Vec<(String, String)> = merged
        .keys()
        .filter_map(|root| Some((root.clone(), hook_file(root)?.to_string())))
        .collect();
    for (target_root, files) in pending_file_writes {
        let Some(permit) = retention.write_permit(&target_root) else {
            diag.info(
                "config-entry-suppressed",
                format!("not writing Hook entries to `{target_root}`: prior removal unconfirmed"),
            );
            continue;
        };
        let write = permit.bind_file_hooks(files);
        write_file_hook_outputs(
            write,
            ctx,
            old_lock,
            ownership_lock,
            force,
            dry_run,
            diag,
            &mut emitted_outputs,
            &mut rewritten_outputs,
        );
    }

    let mut removed_hooks = retention.removed_keys().clone();
    removed_hooks.retain(|target_root, _| !failed_targets.contains(target_root));

    let mut records = retention.into_retained_records();
    for (target_root, target_records) in written_records {
        records
            .entry(target_root)
            .or_default()
            .extend(target_records);
    }
    let compiled = ConfigEntryCompilation {
        records,
        emitted_outputs,
        rewritten_outputs,
        config_files_changed: Vec::new(),
        removed_outputs,
        deleted_outputs: Vec::new(),
        created_files: CreatedFiles::new(),
    };
    (compiled, removed_hooks)
}

/// Whether target sync installed `dir`'s copy; without one the caller withholds the config entry
/// that would name a missing path. Target sync has said why there is none (an unmanaged path, an
/// edited copy, a failed write), so this says nothing.
fn emits_installed_copy(
    dir: &PackageDir,
    target_outcomes: &[crate::target_sync::TargetSyncOutcome],
) -> bool {
    target_outcomes.iter().any(|outcome| {
        outcome.target == dir.target()
            && outcome.synced_outputs.iter().any(|output| {
                crate::target::dest_paths_equivalent(&output.dest_path, &dir.native())
            })
    })
}

/// The file `target_root`'s hook entries merge into, for a target Mars writes or one it
/// retired.
pub(crate) fn hook_file(target_root: &str) -> Option<&'static str> {
    merge_file(target_root).map(|merge| merge.file).or_else(|| {
        mars_schema::retired::retired_target(target_root).map(|retired| retired.hook_file)
    })
}

fn merge_file(target_root: &str) -> Option<&'static mars_schema::hooks::targets::MergeFile> {
    mars_schema::hooks::targets::target(target_root)?.merge_file()
}
