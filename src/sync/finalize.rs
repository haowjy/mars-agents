//! Write the lock and build the `SyncReport`.

use std::collections::BTreeMap;

use indexmap::IndexMap;
use mars_schema::item::ItemKind;
use mars_schema::names::ItemName;

use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::layer::{ClaimOrder, Layer};
use crate::lock::{InstalledRecords, PrimaryRecord};
use crate::sync::kept_hooks;
use crate::sync::{ResolvedState, SyncReport, SyncRequest, SyncedState, TargetedState, recovery};
use crate::types::{MarsContext, SourceName, SourceOrigin};

pub(crate) fn finalize(
    ctx: &MarsContext,
    mut state: SyncedState,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
) -> Result<SyncReport, MarsError> {
    let layout = &ctx.layout;
    // Only `--diff` and a real sync report on the files in the targets.
    let mut muted = DiagnosticCollector::new();
    let reports = !request.options.dry_run || request.options.preview_warnings;
    let old_lock = &state.applied.planned.targeted.resolved.loaded.old_lock;
    let owned = &old_lock.installed;
    let graph = &state.applied.planned.targeted.resolved.graph;
    let dry_run = request.options.dry_run;
    let native_removed: Vec<(String, String)> = state.native_removals.deleted.clone();
    let native_emitted: Vec<(String, String, crate::lock::NativeOutputChange)> = state
        .native
        .written
        .iter()
        .map(|((root, dest_path), change)| (root.clone(), dest_path.clone(), *change))
        .collect();

    let dropped = &state.applied.planned.targeted.resolved.loaded.dropped;
    let dropped_targets = dropped.installed.recorded_targets();

    let mut dep_model_aliases = crate::models::dependency_aliases(
        graph,
        &state.applied.planned.targeted.resolved.loaded.effective,
    );
    dep_model_aliases.sort_keys();
    let primary_agents = primary_agents(&state.applied.planned.targeted);

    // The lock is built (and, but for a dry run, written) whatever target sync could not do.
    let provided_entries = provided_entries(
        &state.applied.planned.targeted.target,
        owned,
        &state.config_entries,
    );
    let mut new_lock = crate::lock::build(
        graph,
        &state.applied.applied,
        owned,
        state.config_entries,
        provided_entries,
        &state.applied.planned.targeted.resolved.loaded.hosts,
    )?;
    new_lock.installed.dependency_model_aliases = dep_model_aliases;
    new_lock.installed.yielded = state
        .applied
        .planned
        .targeted
        .target
        .yielded_items()
        .to_vec();
    new_lock.installed.primary = default_primary(&state.applied.planned.targeted, &primary_agents);
    record_hook_source_paths(
        &mut new_lock.installed,
        &state.applied.planned.targeted.target,
        graph,
    );
    record_agent_instructions(
        &mut new_lock.installed,
        &state.applied.planned.targeted.target,
    );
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
    crate::lock::apply_target_sync_outputs(&mut new_lock.installed, &state.target_outcomes);
    crate::lock::apply_removed_native_outputs(
        &mut new_lock.installed,
        &state.removed_config_entry_outputs,
    );
    crate::lock::apply_compiled_native_outputs(
        &mut new_lock.installed,
        &state.config_entry_outputs,
    )?;
    crate::lock::apply_removed_native_outputs(
        &mut new_lock.installed,
        state.native_removals.dropped_records(),
    );
    crate::lock::apply_compiled_native_outputs(&mut new_lock.installed, &state.native.outputs)?;
    let saves = crate::conflict_saves::ConflictSaves::new(layout, dry_run);
    let files_diag = if reports { &mut *diag } else { &mut muted };
    confirmed_output_removals.extend(retry_tombstone_removals(
        layout,
        owned,
        &new_lock.installed,
        &state.applied.pending,
        &state.applied.ignore_rules,
        &saves,
        dry_run,
        files_diag,
    ));
    crate::lock::retain_unremoved_noncanonical_outputs(
        &mut new_lock.installed,
        owned,
        &confirmed_output_removals,
    );
    new_lock.installed.finish(unplaced_hook_records(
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
    new_lock.installed.join(loaded.carried.installed.clone());
    let removed = crate::target_sync::removal::remove_served(
        layout,
        &mut new_lock.installed,
        loaded.dropped.installed.clone(),
        &mut state.applied.pending,
        &saves,
        dry_run,
    )?;
    if reports {
        diag.extend(removed.diagnostics);
    }
    let mut dropped_outputs = removed.outputs;
    // A target whose removal failed keeps its records, and the next sync retries it.
    let remaining = new_lock.installed.recorded_targets();
    let (pending_targets, dropped_targets): (Vec<_>, Vec<_>) = dropped_targets
        .into_iter()
        .partition(|target| remaining.contains(target));
    let project_targets = crate::config::targets::project_targets(&loaded.config);
    new_lock.shared = shared_records(
        &new_lock.installed,
        displaced_records(&state.applied.planned.targeted.target, graph)?,
        loaded.carried.shared.clone(),
        &project_targets,
    );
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
    let recovery::Published {
        changed: mut records_changed,
        diagnostics,
    } = recovery::publish(layout, &new_lock, &project_targets, &completed, dry_run)?;
    if reports {
        diag.extend(diagnostics);
    }
    let rules = installed_ignore_rules(&new_lock.installed, &state.applied.ignore_rules);
    if rules.save(layout.store(), dry_run)? {
        records_changed.push(
            layout
                .store()
                .join(crate::fs::ignore::IGNORE_RULES_FILENAME),
        );
    }
    records_changed.extend(loaded.store_gitignore_missing.clone());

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
        records_changed: records_changed
            .iter()
            .map(|path| {
                let shown = path.strip_prefix(layout.root()).unwrap_or(path);
                shown.to_string_lossy().replace('\\', "/")
            })
            .collect(),
        target_outcomes: state.target_outcomes,
        dry_run,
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

/// The records `mars.lock` gets: what is installed here for the project, the project-package items
/// this machine's layers displaced, and what the file already said of a target the config names
/// and the sync does not manage (`carried`). Without the displaced ones `mars.lock` would lack an
/// item every other machine installs, and `mars sync --frozen` would fail there.
fn shared_records(
    installed: &InstalledRecords,
    displaced: IndexMap<String, crate::lock::LockedItemV2>,
    carried: InstalledRecords,
    project_targets: &std::collections::BTreeSet<String>,
) -> InstalledRecords {
    let (mut shared, _) = crate::lock::machine::split(installed.clone(), project_targets);
    for (key, item) in displaced {
        shared.items.entry(key).or_insert(item);
    }
    let (carried, _) = carried.split_targets(|target| project_targets.contains(target));
    shared.join(carried);
    shared
}

/// The records of the project-package items displaced on this machine by a machine-local layer,
/// with their canonical `.mars` output only: their other outputs were never written.
fn displaced_records(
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
fn record_agent_instructions(
    lock: &mut InstalledRecords,
    target: &crate::sync::target::TargetState,
) {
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
    shared: &InstalledRecords,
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
            let previous = shared
                .items
                .get(&key)
                .and_then(|locked| locked.append_instructions.as_ref());
            previous != item.packages_add.append_instructions.as_ref()
        })
}

/// Record where each hook directory sits in its package, so a later sync finds the install
/// of a hook whose `hook.toml` stops reading (`kept_hooks::settle`). Every sync stamps them,
/// which also upgrades a lock that has none.
fn record_hook_source_paths(
    lock: &mut InstalledRecords,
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
    old_lock: &InstalledRecords,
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
/// none either, and `InstalledRecords::finish` keeps it: the next sync tells a new or changed hook, or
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

#[allow(clippy::too_many_arguments)]
fn retry_tombstone_removals(
    layout: &crate::layout::Layout,
    old_lock: &crate::lock::InstalledRecords,
    current_lock: &crate::lock::InstalledRecords,
    pending: &crate::target_sync::pending_targets::PendingTargets,
    ignore_rules: &crate::fs::ignore::InstalledIgnoreRules,
    saves: &crate::conflict_saves::ConflictSaves,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> Vec<(String, String)> {
    use crate::target_sync::removal::{self, Removal};

    let mut removed = Vec::new();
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
            let is_file = item.kind == ItemKind::Agent
                || crate::lock::is_generated_hook_file(item.kind, output.dest_path.as_str());
            if !is_file {
                // As any removal of one: a skill loses only the files it shipped. No checksum is left
                // to tell whose files a hook or MCP server directory holds, so it is moved.
                let judged = removal::judge(
                    layout.store(),
                    &layout.target(&output.target_root),
                    &output.target_root,
                    item.kind,
                    output,
                    pending,
                    ignore_rules,
                );
                match judged.remove(dry_run, saves, diag) {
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
            let result = if dry_run {
                Ok(())
            } else {
                match std::fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(MarsError::io("remove file", &path, error)),
                }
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

/// The ignore rules of the directories `new_lock` records.
fn installed_ignore_rules(
    new_lock: &InstalledRecords,
    in_memory_rules: &crate::fs::ignore::InstalledIgnoreRules,
) -> crate::fs::ignore::InstalledIgnoreRules {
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
    new_rules
}
