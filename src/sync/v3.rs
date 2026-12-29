//! What a sync does with the records in a version 3 `mars.lock` (`lock::v3`): a Mars older than
//! 0.56.12 finds there what it installed, so a sync writes them, and `--frozen` compares them.
//! Nothing here decides which files on this machine are Mars's.

use std::collections::{BTreeSet, HashSet};

use indexmap::IndexMap;
use mars_schema::item::ItemKind;

use crate::error::MarsError;
use crate::lock::InstalledRecords;
use crate::resolve::ResolvedGraph;
use crate::sync::package_dir::PackageDir;
use crate::sync::target::TargetState;
use crate::sync::{PlannedState, TargetedState, kept_hooks, plan};

/// The records `mars.lock` holds, split by target as this machine's own are
/// (`LoadedConfig::carried`, `LoadedConfig::dropped`).
#[derive(Debug, Default)]
pub(crate) struct Shared {
    managed: InstalledRecords,
    carried: InstalledRecords,
    dropped: InstalledRecords,
}

impl Shared {
    pub(crate) fn new(
        records: InstalledRecords,
        managed: impl Fn(&str) -> bool,
        named: impl Fn(&str) -> bool,
    ) -> Self {
        let (managed, rest) = records.split_targets(managed);
        let (carried, dropped) = rest.split_targets(named);
        Self {
            managed,
            carried,
            dropped,
        }
    }

    /// Refuses a sync that would add, change or remove an item in `mars.lock`, so it asks what
    /// that file records and not what is installed here: a fresh clone, a deleted `.mars/`, and
    /// files behind a pulled lock are brought up to it.
    ///
    /// An item that never goes into `mars.lock` does not count: a host's or the user level's, or
    /// a hook or MCP server in a target only `mars.local.toml` names.
    pub(crate) fn check_frozen(&self, planned: &PlannedState) -> Result<(), MarsError> {
        let TargetedState {
            resolved, target, ..
        } = &planned.targeted;
        let loaded = &resolved.loaded;
        if !self.dropped.recorded_targets().is_empty() {
            return Err(MarsError::FrozenViolation {
                message: "sync would remove what Mars installed in a target `targets` no longer names, but --frozen is set".into(),
            });
        }
        let shared = &self.managed;
        let project_targets = crate::config::targets::project_targets(&loaded.config);
        let recorded_targets = shared.recorded_targets();
        let recorded = crate::lock::LockIndex::new(shared);
        let installed = crate::lock::LockIndex::new(&loaded.old_lock.installed);
        let kept: HashSet<_> = target.kept_dirs().map(|dir| dir.canonical()).collect();
        let kept_edits: HashSet<_> = planned
            .plan
            .actions
            .iter()
            .filter(|action| matches!(action, plan::PlannedAction::KeepLocal { .. }))
            .map(|action| action.dest().0)
            .collect();
        let adds_or_changes = target
            .items
            .values()
            .filter(|item| {
                !crate::layer::is_machine_local(item.source_name.as_ref())
                    && !kept_edits.contains(&item.dest_path)
            })
            .any(|item| {
                let own_target = PackageDir::parse_canonical(item.id.kind, &item.dest_path)
                    .map(|dir| dir.target().to_string());
                if own_target
                    .as_ref()
                    .is_some_and(|target| !project_targets.contains(target))
                {
                    return false;
                }
                // A target that moved from `mars.local.toml` to `mars.toml` has its records here
                // only.
                let moved = own_target.is_some_and(|target| !recorded_targets.contains(&target));
                let locked = if moved { &installed } else { &recorded }
                    .find_output(crate::lock::CANONICAL_TARGET_ROOT, &item.dest_path)
                    .zip(item.expected_installed_hash().ok());
                !locked.is_some_and(|(locked, installed)| {
                    locked.source == item.source_name
                        && locked.source_checksum == item.source_hash
                        && locked.installed_checksum == installed
                })
            });
        let removes = shared
            .canonical_flat_items()
            .iter()
            .any(|(dest, _)| !target.items.contains_key(dest) && !kept.contains(dest));
        if adds_or_changes || removes || agent_instructions_change(shared, target) {
            return Err(MarsError::FrozenViolation {
                message: "lock file would change but --frozen is set".into(),
            });
        }
        Ok(())
    }

    /// The records `mars.lock` gets: what is installed here for the project, the project-package
    /// items this machine's layers displaced, and what the file already said of a target the
    /// config names and the sync does not manage (`carried`). Without the displaced ones
    /// `mars.lock` would lack an item every other machine installs, and `mars sync --frozen` would
    /// fail there.
    pub(crate) fn records_to_write(
        &self,
        installed: &InstalledRecords,
        target: &TargetState,
        graph: &ResolvedGraph,
        project_targets: &BTreeSet<String>,
    ) -> Result<InstalledRecords, MarsError> {
        let (mut shared, _) = installed.clone().split_machine_local(project_targets);
        for (key, item) in displaced_records(target, graph)? {
            shared.items.entry(key).or_insert(item);
        }
        let (carried, _) =
            (self.carried.clone()).split_targets(|target| project_targets.contains(target));
        shared.join(carried);
        Ok(shared)
    }
}

/// The records of the project-package items displaced on this machine by a machine-local layer,
/// with their canonical `.mars` output only: their other outputs were never written.
fn displaced_records(
    target: &TargetState,
    graph: &ResolvedGraph,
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

/// Whether the sync changes what `mars.lock` says the packages append for an agent, including a
/// project agent displaced on this machine by a user-level or host agent.
fn agent_instructions_change(shared: &InstalledRecords, target: &TargetState) -> bool {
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
