//! Write the lock and build the `SyncReport`.

use std::collections::BTreeMap;

use indexmap::IndexMap;
use mars_schema::item::ItemKind;
use mars_schema::names::ItemName;

use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::layer::{ClaimOrder, Layer};
use crate::lock::{LockFile, PrimaryRecord};
use crate::sync::kept_hooks;
use crate::sync::{ResolvedState, SyncReport, SyncRequest, SyncedState, TargetedState, recovery};
use crate::types::{MarsContext, SourceName, SourceOrigin};

pub(crate) fn finalize(
    ctx: &MarsContext,
    state: SyncedState,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<SyncReport, MarsError> {
    let layout = &ctx.layout;
    let old_lock = &state.applied.planned.targeted.resolved.loaded.old_lock;
    let graph = &state.applied.planned.targeted.resolved.graph;
    // Native-agent surface deltas for the summary: removals are unambiguous; emits
    // are filtered to new/changed outputs so steady-state re-emits stay quiet.
    let native_removed: Vec<(String, String)> = state.native_removals.deleted.clone();
    let native_emitted: Vec<(String, String, crate::lock::NativeOutputChange)> = state
        .compiled_native_outputs
        .iter()
        .filter_map(|out| {
            crate::lock::native_output_change(old_lock, out)
                .map(|change| (out.target_root.clone(), out.dest_path.clone(), change))
        })
        .collect();

    let dropped = &state.applied.planned.targeted.resolved.loaded.dropped;
    let mut dropped_targets: Vec<String> = dropped.recorded_targets().into_iter().collect();
    let mut pending_targets = Vec::new();
    // A dry run names what a real run would delete; a real run, what it did.
    let mut dropped_outputs = Vec::new();
    if request.options.dry_run {
        let preview = crate::target_sync::removal::preview_removal(layout, dropped);
        dropped_outputs = preview.removed;
        if request.options.preview_warnings {
            for (root, dest_path) in &preview.kept {
                crate::target_sync::removal::report_kept(root, dest_path, diag);
            }
        }
    }

    let mut dep_model_aliases = crate::models::dependency_aliases(
        graph,
        &state.applied.planned.targeted.resolved.loaded.effective,
    );
    dep_model_aliases.sort_keys();
    let locked_dependencies_changed =
        crate::lock::dependencies_change(old_lock, graph, &dep_model_aliases)
            || agent_instructions_change(old_lock, &state.applied.planned.targeted.target);

    let primary_agents = primary_agents(&state.applied.planned.targeted);

    // Write lock file (regardless of target sync outcome).
    if !request.options.dry_run {
        let provided_entries = provided_entries(
            &state.applied.planned.targeted.target,
            old_lock,
            &state.config_entries,
        );
        let mut new_lock = crate::lock::build(
            graph,
            &state.applied.applied,
            old_lock,
            state.config_entries,
            provided_entries,
            &state.applied.planned.targeted.resolved.loaded.hosts,
        )?;
        new_lock.dependency_model_aliases = dep_model_aliases;
        new_lock.displaced_committed =
            displaced_committed_records(&state.applied.planned.targeted.target, graph)?;
        new_lock.yielded = state
            .applied
            .planned
            .targeted
            .target
            .yielded_items()
            .to_vec();
        new_lock.primary = default_primary(&state.applied.planned.targeted, &primary_agents);
        record_hook_source_paths(&mut new_lock, &state.applied.planned.targeted.target, graph);
        record_agent_instructions(&mut new_lock, &state.applied.planned.targeted.target);
        let mut confirmed_output_removals: Vec<(String, String)> = state
            .target_outcomes
            .iter()
            .flat_map(|outcome| {
                outcome
                    .removed_dest_paths
                    .iter()
                    .map(|dest_path| (outcome.target.clone(), dest_path.clone()))
            })
            .collect();
        confirmed_output_removals.extend(state.removed_config_entry_outputs.iter().cloned());
        confirmed_output_removals.extend(state.native_removals.dropped_records().cloned());
        crate::lock::apply_target_sync_outputs(&mut new_lock, &state.target_outcomes);
        crate::lock::apply_removed_native_outputs(
            &mut new_lock,
            &state.removed_config_entry_outputs,
        );
        crate::lock::apply_compiled_native_outputs(&mut new_lock, &state.config_entry_outputs)?;
        crate::lock::apply_removed_native_outputs(
            &mut new_lock,
            state.native_removals.dropped_records(),
        );
        crate::lock::apply_compiled_native_outputs(&mut new_lock, &state.compiled_native_outputs)?;
        confirmed_output_removals.extend(retry_tombstone_removals(
            layout,
            old_lock,
            &new_lock,
            &state.applied.ignore_rules,
            diag,
        ));
        crate::lock::retain_unremoved_noncanonical_outputs(
            &mut new_lock,
            old_lock,
            &confirmed_output_removals,
        );
        new_lock.finish(unplaced_hook_records(
            &state.applied.planned.targeted,
            &crate::config::targets::managed_targets(
                &state
                    .applied
                    .planned
                    .targeted
                    .resolved
                    .loaded
                    .effective
                    .project
                    .settings,
            ),
        )?);
        diag.settle(old_lock, &new_lock);
        let loaded = &state.applied.planned.targeted.resolved.loaded;
        new_lock.join(loaded.carried.clone());
        let removed = crate::target_sync::removal::remove_served(
            layout,
            &mut new_lock,
            loaded.dropped.clone(),
        )?;
        diag.extend(removed.diagnostics);
        dropped_outputs = removed.outputs;
        // A target whose removal failed keeps its records, and the next sync retries it.
        let remaining = new_lock.recorded_targets();
        (pending_targets, dropped_targets) = dropped_targets
            .into_iter()
            .partition(|target| remaining.contains(target));
        let project_targets = crate::config::targets::project_targets(&loaded.config);
        let completed: Vec<(String, String)> = state
            .target_outcomes
            .iter()
            .flat_map(|outcome| {
                outcome
                    .synced_outputs
                    .iter()
                    .map(|synced| (outcome.target.clone(), synced.dest_path.clone()))
            })
            .collect();
        diag.extend(recovery::publish(
            layout,
            &new_lock,
            &project_targets,
            &completed,
        )?);
        save_installed_ignore_rules(layout.store(), &new_lock, &state.applied.ignore_rules)?;
    }

    dropped_outputs.retain(|(root, _)| root != crate::lock::CANONICAL_TARGET_ROOT);

    let dependency_changes = state
        .applied
        .planned
        .targeted
        .resolved
        .loaded
        .dependency_changes;
    let dependency_moves = state.applied.planned.targeted.resolved.dependency_moves;

    let diagnostics = diag.drain();

    Ok(SyncReport {
        applied: state.applied.applied,
        diagnostics,
        dependency_changes,
        dependency_moves,
        locked_dependencies_changed,
        target_outcomes: state.target_outcomes,
        dry_run: request.options.dry_run,
        dropped_targets,
        pending_targets,
        dropped_outputs,
        native_emitted,
        native_removed,
        hook_files_rewritten: state.rewritten_hook_files,
        config_files_changed: state.config_files_changed,
        recovery_halt: None,
        config_saved: Vec::new(),
        engine_fallbacks: diag.take_engine_fallbacks(),
        primary_agents,
        user_level: ctx.layout.kind() == crate::layout::RootKind::User,
    })
}

/// The installed name of the agent each package names, the project's own package included. The
/// user's own agent of that name stands in for the package's: whoever customizes the agent still
/// starts in it. Another package's does not, and neither does an agent the user filtered out.
fn primary_agents(targeted: &TargetedState) -> BTreeMap<SourceName, ItemName> {
    let ResolvedState { loaded, graph, .. } = &targeted.resolved;
    let installs = |source: &SourceName, name: &str| {
        targeted.target.agents().any(|item| {
            item.id.name.as_str() == name
                && (item.source_name == *source
                    || matches!(Layer::of(&item.source_name), Layer::Own | Layer::UserOwn))
        })
    };
    let packages = graph.selection.items.iter().filter_map(|item| {
        let source = SourceName::from(item.package.as_deref()?);
        let package = &graph.nodes.get(&source)?.manifest.as_ref()?.package;
        (item.kind == ItemKind::Agent && package.primary_agent() == Some(&item.slug))
            .then(|| (source, item.installed_name()))
    });
    let own = (loaded.config.package.as_ref())
        .and_then(|package| package.primary_agent())
        .map(|name| (SourceOrigin::LocalPackage.to_string().into(), name));
    packages
        .chain(own)
        .filter(|(source, name)| installs(source, name))
        .map(|(source, name)| (source, name.into()))
        .collect()
}

/// The project's default agent: of the packages the project or the user level declares, the first
/// in claim order that has one in `primary_agents`. What only another package depends on never
/// supplies it.
fn default_primary(
    targeted: &TargetedState,
    primary_agents: &BTreeMap<SourceName, ItemName>,
) -> Option<PrimaryRecord> {
    let own = SourceOrigin::LocalPackage.to_string();
    let order = ClaimOrder::new(
        &targeted.resolved.graph,
        &targeted.resolved.loaded.effective.dependencies,
        &own,
    );
    primary_agents
        .iter()
        .filter(|(source, _)| order.depth(source.as_str()) <= 1)
        .min_by_key(|(source, _)| order.rank(source.as_str()))
        .map(|(source, agent)| PrimaryRecord {
            agent: agent.clone(),
            source: source.clone(),
        })
}

/// Build the committed `mars.lock` records for project-package items displaced on this machine
/// by a machine-local layer, with their canonical `.mars` output only.
fn displaced_committed_records(
    target: &crate::sync::target::TargetState,
    graph: &crate::resolve::ResolvedGraph,
) -> Result<IndexMap<String, crate::lock::LockedItemV2>, MarsError> {
    let mut displaced = IndexMap::new();
    for item in target.displaced_items() {
        let key = crate::lock::item_key(&item.id);
        let installed_checksum = item.expected_installed_hash()?;
        let version = graph
            .nodes
            .get(&item.source_name)
            .and_then(|node| node.resolved_ref.version_tag.clone());
        let source_path = (item.id.kind == ItemKind::Hook)
            .then(|| {
                graph.nodes.get(&item.source_name).and_then(|node| {
                    kept_hooks::lock_source_path(&node.rooted_ref.package_root, &item.source_path)
                })
            })
            .flatten();
        displaced.insert(
            key,
            crate::lock::LockedItemV2 {
                source: item.source_name.clone(),
                kind: item.id.kind,
                version,
                source_checksum: item.source_hash.clone(),
                source_path,
                append_instructions: item.packages_add.append_instructions.clone(),
                outputs: vec![crate::lock::OutputRecord::installed(
                    crate::lock::CANONICAL_TARGET_ROOT.to_string(),
                    item.dest_path.clone(),
                    installed_checksum,
                )],
            },
        );
    }
    Ok(displaced)
}

/// Record what the packages append for each installed agent. No file of `.mars/` holds it, so a
/// sync that changes nothing else writes it too.
fn record_agent_instructions(lock: &mut LockFile, target: &crate::sync::target::TargetState) {
    for item in target.agents() {
        if let Some(locked) = lock.items.get_mut(&crate::lock::item_key(&item.id))
            && locked.source == item.source_name
        {
            locked.append_instructions = item.packages_add.append_instructions.clone();
        }
    }
}

/// Whether the sync changes what `mars.lock` says the packages append for an agent, including a
/// project agent displaced on this machine by a user-level or host agent.
pub(super) fn agent_instructions_change(
    old: &LockFile,
    target: &crate::sync::target::TargetState,
) -> bool {
    target
        .with_displaced()
        .filter(|item| {
            item.id.kind == ItemKind::Agent
                && !crate::layer::is_machine_local(item.source_name.as_str())
        })
        .any(|item| {
            let key = crate::lock::item_key(&item.id);
            let previous = old
                .displaced_committed
                .get(&key)
                .or_else(|| {
                    old.items
                        .get(&key)
                        .filter(|locked| !crate::layer::is_machine_local(locked.source.as_str()))
                })
                .and_then(|locked| locked.append_instructions.as_ref());
            previous != item.packages_add.append_instructions.as_ref()
        })
}

/// Record where each hook directory sits in its package, so a later sync finds the install
/// of a hook whose `hook.toml` stops reading (`kept_hooks::settle`). Every sync stamps them,
/// which also upgrades a lock that has none.
fn record_hook_source_paths(
    lock: &mut LockFile,
    target: &crate::sync::target::TargetState,
    graph: &crate::resolve::ResolvedGraph,
) {
    for item in target
        .items
        .values()
        .filter(|item| item.id.kind == ItemKind::Hook)
    {
        let Some(node) = graph.nodes.get(&item.source_name) else {
            continue;
        };
        let source_path =
            kept_hooks::lock_source_path(&node.rooted_ref.package_root, &item.source_path);
        if let Some(locked) = lock.items.get_mut(&crate::lock::item_key(&item.id))
            && locked.source == item.source_name
        {
            locked.source_path = source_path;
        }
    }
}

/// The config entries the user level's or a host's content wrote, which the lock saves in
/// `machine.lock`. A record carries no source, so this reads the selection: an entry is
/// machine-local when a selected hook or MCP server of such a source (`layer::is_machine_local`)
/// has its key. One no
/// selection names (a hook kept as the last sync installed it) stays where the last sync had it.
fn provided_entries(
    target: &crate::sync::target::TargetState,
    old_lock: &LockFile,
    records: &BTreeMap<String, BTreeMap<String, crate::lock::ConfigEntryRecord>>,
) -> std::collections::BTreeSet<(String, String)> {
    use crate::target::HookEntry;
    use crate::target::mcp_file::MCP_KIND;
    use crate::target::plugin::HOOK_ENTRY_KIND;

    let hooks = target.selected_hooks().map(|selected| {
        let (dir, hook) = (&selected.dir, &selected.item);
        let keys: Vec<String> = records
            .get(dir.target())
            .into_iter()
            .flat_map(|records| records.keys())
            .filter(|key| {
                **key == HOOK_ENTRY_KIND.key(&hook.def.name)
                    || HookEntry::parse_key(key).is_some_and(|(_, name)| name == hook.def.name)
            })
            .cloned()
            .collect();
        (dir.target(), hook.source_name.as_str(), keys)
    });
    let servers = target.selected_mcp().map(|(dir, server)| {
        (
            dir.target(),
            server.source_name.as_str(),
            vec![MCP_KIND.key(&server.name)],
        )
    });
    let mut provided = std::collections::BTreeSet::new();
    let mut claimed = std::collections::BTreeSet::new();
    for (target_root, source, keys) in hooks.chain(servers) {
        for key in keys {
            let owner = (target_root.to_string(), key);
            if crate::layer::is_machine_local(source) {
                provided.insert(owner);
            } else {
                claimed.insert(owner);
            }
        }
    }
    provided.extend(
        old_lock
            .provided_entries
            .iter()
            .filter(|entry| !claimed.contains(*entry))
            .cloned(),
    );
    provided.retain(|(target_root, key)| {
        records
            .get(target_root)
            .is_some_and(|records| records.contains_key(key))
    });
    provided
}

/// A hook on a target that takes none of it has no output to hang an item on. Its record has
/// none either, and `LockFile::finish` keeps it: the next sync tells a new or changed hook, or
/// a new target, from a loss it has already reported by this record.
fn unplaced_hook_records(
    targeted: &crate::sync::TargetedState,
    managed_targets: &[String],
) -> Result<IndexMap<String, crate::lock::LockedItemV2>, MarsError> {
    let graph = &targeted.resolved.graph;
    targeted
        .target
        .unplaced_hook_losses(managed_targets)
        .map(|(hook, target)| {
            let source = SourceName::from(hook.source_name.as_str());
            let item = crate::lock::LockedItemV2 {
                source_path: graph.nodes.get(&source).and_then(|node| {
                    kept_hooks::lock_source_path(&node.rooted_ref.package_root, &hook.hook_dir)
                }),
                append_instructions: None,
                source,
                kind: ItemKind::Hook,
                version: None,
                source_checksum: crate::sync::target::hook_checksum(hook)?,
                outputs: Vec::new(),
            };
            Ok((crate::lock::unplaced_hook_key(&hook.def.name, target), item))
        })
        .collect()
}

fn retry_tombstone_removals(
    layout: &crate::layout::Layout,
    old_lock: &crate::lock::LockFile,
    current_lock: &crate::lock::LockFile,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    diag: &mut DiagnosticCollector,
) -> Vec<(String, String)> {
    use crate::target_sync::removal::{self, Removal};

    let mut removed = Vec::new();
    let pending = match crate::target_sync::pending_targets::PendingTargets::load(layout) {
        Ok(pending) => pending,
        Err(error) => {
            diag.error("output-remove-failed", error.to_string());
            return removed;
        }
    };
    for item in old_lock.items.values().filter(|item| {
        !item
            .outputs
            .iter()
            .any(|output| output.target_root == crate::lock::CANONICAL_TARGET_ROOT)
    }) {
        for output in &item.outputs {
            // A tombstone is an output marked pending deletion; one with a checksum is installed.
            if output.installed_checksum().is_some() {
                continue;
            }
            let current_pass_owns_output = current_lock.items.values().any(|current_item| {
                current_item.outputs.iter().any(|current_output| {
                    current_output.installed_checksum().is_some()
                        && current_output.target_root == output.target_root
                        && crate::target::dest_paths_equivalent(
                            current_output.dest_path.as_str(),
                            output.dest_path.as_str(),
                        )
                })
            });
            if output.target_root == crate::lock::CANONICAL_TARGET_ROOT || current_pass_owns_output
            {
                continue;
            }

            let path = layout.in_target(&output.target_root, output.dest_path.as_str());
            if item.kind == ItemKind::Skill {
                // A skill loses only the files it shipped, as any removal of one does, and one
                // Mars was already removing keeps a file the user changed since.
                let judged = removal::judge(
                    layout.store(),
                    &layout.target(&output.target_root),
                    &output.target_root,
                    item.kind,
                    output,
                    &pending,
                    ignore_rules,
                );
                match judged.remove() {
                    Removal::Absent | Removal::Removed => {}
                    Removal::Kept => {
                        removal::report_kept(&output.target_root, output.dest_path.as_str(), diag)
                    }
                    Removal::Failed(error) => {
                        removal::report_failed(&output.target_root, &error, diag);
                        continue;
                    }
                }
                removed.push((
                    output.target_root.clone(),
                    output.dest_path.as_str().to_string(),
                ));
                continue;
            }
            let result = if matches!(item.kind, ItemKind::Agent)
                || crate::lock::is_generated_hook_file(item.kind, output.dest_path.as_str())
            {
                match std::fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(MarsError::io("remove file", &path, error)),
                }
            } else {
                crate::platform::fs::safe_remove(&path)
            };

            match result {
                Ok(()) => removed.push((
                    output.target_root.clone(),
                    output.dest_path.as_str().to_string(),
                )),
                Err(error) => removal::report_failed(&output.target_root, &error, diag),
            }
        }
    }
    removed
}

fn save_installed_ignore_rules(
    mars_dir: &std::path::Path,
    new_lock: &LockFile,
    in_memory_rules: &crate::fs::ignore::InstalledIgnoreRules,
) -> Result<(), MarsError> {
    let mut new_rules = crate::fs::ignore::InstalledIgnoreRules::default();
    for (dest_path, locked) in new_lock.canonical_flat_items() {
        if locked.kind == ItemKind::Agent {
            continue;
        }
        if let Some(meta) = in_memory_rules.get(dest_path.as_str()) {
            new_rules
                .items
                .insert(dest_path.as_str().to_owned(), meta.clone());
        }
    }
    new_rules.save(mars_dir)
}
