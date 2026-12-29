//! Which of this machine's records a project shares through `mars.lock`, and how the records of the
//! two files are joined when `machine.lock` does not hold them all.
//!
//! A record is machine-local when it describes one machine: content from a layer other than the
//! project's (the user level's `_user-*`, a host's `_provided-*`; `crate::layer`), or anything that
//! serves a target `mars.toml` does not name, because only this machine's `mars.local.toml` asked
//! for it. Everything else is shared, and both files hold it.

use std::collections::BTreeSet;

use super::InstalledRecords;
use super::targets::Away;
use crate::layer::is_machine_local;

/// `(shared, machine-local)`. `project_targets` are the targets `mars.toml` names.
pub(crate) fn split(
    records: InstalledRecords,
    project_targets: &BTreeSet<String>,
) -> (InstalledRecords, InstalledRecords) {
    let provided = records.provided_entries.clone();
    let off_project = |target: &str| !project_targets.contains(target);
    let (mut shared, mut local) = records.split_by(&Away {
        target: &off_project,
        source: &is_machine_local,
        entry: &|target, key| {
            off_project(target) || provided.contains(&(target.to_string(), key.to_string()))
        },
    });
    local.yielded = std::mem::take(&mut shared.yielded);
    local.primary = shared.primary.take();
    (shared, local)
}

/// What is installed here, from `mars.lock`'s records and a `machine.lock` that may hold only the
/// machine-local ones. A record both hold takes the machine's value. An item of a machine-local
/// source (a host's or the user's own) that took a project package's name replaces that package's:
/// it is the one installed.
pub(super) fn join(mut shared: InstalledRecords, machine: InstalledRecords) -> InstalledRecords {
    shared.items.retain(|key, mine| {
        machine
            .items
            .get(key)
            .is_none_or(|item| item.source == mine.source || !is_machine_local(&item.source))
    });
    shared.join(machine);
    shared
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::{CANONICAL_TARGET_ROOT, ConfigEntryRecord, LockedItemV2, OutputRecord};
    use mars_schema::item::ItemKind;

    fn item(source: &str, kind: ItemKind, outputs: &[(&str, &str, &str)]) -> LockedItemV2 {
        LockedItemV2 {
            source: source.into(),
            kind,
            version: None,
            source_checksum: "sha256:src".into(),
            source_path: None,
            append_instructions: None,
            outputs: outputs
                .iter()
                .map(|(root, dest, sum)| {
                    OutputRecord::installed(root.to_string(), (*dest).into(), (*sum).into())
                })
                .collect(),
        }
    }

    fn project(targets: &[&str]) -> BTreeSet<String> {
        targets.iter().map(|target| target.to_string()).collect()
    }

    fn shared() -> InstalledRecords {
        let mut lock = InstalledRecords::default();
        lock.items.insert(
            "skill/plan".into(),
            item(
                "_self",
                ItemKind::Skill,
                &[
                    (".mars", "skills/plan", "sha256:a"),
                    (".claude", "skills/plan", "sha256:a"),
                    (".agy", "skills/plan", "sha256:a"),
                ],
            ),
        );
        lock.config_entries
            .entry(".agy".into())
            .or_default()
            .insert(
                "mcp:srv".into(),
                ConfigEntryRecord {
                    emitted_json: "{}".into(),
                },
            );
        lock
    }

    #[test]
    fn a_shared_item_keeps_its_project_outputs_in_the_committed_lock() {
        let (committed, local) = split(shared(), &project(&[".claude"]));
        let outputs = |lock: &InstalledRecords| {
            lock.items["skill/plan"]
                .outputs
                .iter()
                .map(|output| output.target_root.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(outputs(&committed), [".mars", ".claude"]);
        assert_eq!(outputs(&local), [".agy"]);
        assert!(committed.config_entries.is_empty());
        assert!(local.config_entries.contains_key(".agy"));
    }

    #[test]
    fn a_target_the_project_names_has_only_shared_records() {
        let (committed, local) = split(shared(), &project(&[".claude", ".agy"]));
        assert_eq!(local, InstalledRecords::default());
        assert_eq!(committed.items["skill/plan"].outputs.len(), 3);
    }

    #[test]
    fn join_inverts_split_and_the_machine_output_wins_a_duplicate() {
        let whole = shared();
        let (committed, local) = split(whole.clone(), &project(&[".claude"]));
        let mut joined = committed.clone();
        joined.join(local.clone());
        assert_eq!(joined.items["skill/plan"].outputs.len(), 3);
        assert_eq!(joined.config_entries, whole.config_entries);

        // The same `.agy` output in both files, as after a crash mid-move: one copy, the
        // machine's.
        let mut duplicate = committed;
        duplicate
            .items
            .get_mut("skill/plan")
            .unwrap()
            .outputs
            .push(OutputRecord::installed(
                ".agy".into(),
                "skills/plan".into(),
                "sha256:stale".into(),
            ));
        duplicate.join(local);
        let agy: Vec<_> = duplicate.items["skill/plan"]
            .outputs
            .iter()
            .filter(|output| output.target_root == ".agy")
            .collect();
        assert_eq!(agy.len(), 1);
        assert_eq!(agy[0].installed_checksum().unwrap().as_ref(), "sha256:a");
    }

    #[test]
    fn the_canonical_store_stays_committed_while_no_target_takes_it_away() {
        let (committed, _) = split(shared(), &project(&[]));
        assert!(
            committed.items["skill/plan"]
                .outputs
                .iter()
                .any(|output| output.target_root == CANONICAL_TARGET_ROOT)
        );
    }
}
