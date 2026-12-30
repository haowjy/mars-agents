//! Splitting a lock by the target each record serves.
//!
//! A sync holds only the records of the targets it manages, in the lock it reads and the lock it
//! builds. The rest travel beside it and are joined back where the file is written, so no step in
//! between can compare, prune or plan against a record outside its targets.

use std::collections::{BTreeMap, BTreeSet};

use indexmap::IndexMap;

use super::{CANONICAL_TARGET_ROOT, InstalledRecords, LockedItemV2};
use crate::sync::package_dir::PackageDir;

/// The target a per-target item (`hook/guard@claude`) serves, whole: its `.mars` copy, its
/// outputs under the target, and the record that says the target takes none of it.
fn item_target(key: &str, item: &LockedItemV2) -> Option<String> {
    PackageDir::from_lock_key(item.kind, key).map(|dir| dir.target().to_string())
}

/// What goes to the other half of a split.
struct Away<'a> {
    /// A record that serves this target. The canonical store never goes by target.
    pub target: &'a dyn Fn(&str) -> bool,
    /// Every record of this source, the canonical copy included.
    pub source: &'a dyn Fn(&str) -> bool,
    /// A config entry `(target, key)`, and the `provided_entries` mark on it.
    pub entry: &'a dyn Fn(&str, &str) -> bool,
}

impl InstalledRecords {
    /// `(kept, rest)`: `rest` holds every record that serves a target `keep` refuses, and `kept`
    /// everything else. The canonical store always stays in `kept`. [`InstalledRecords::join`] is
    /// the inverse.
    pub fn split_targets(
        self,
        keep: impl Fn(&str) -> bool,
    ) -> (InstalledRecords, InstalledRecords) {
        let target = |target: &str| !keep(target);
        self.split_by(&Away {
            target: &target,
            source: &|_| false,
            entry: &|target, _| !keep(target),
        })
    }

    /// `(the project's, machine-local)`. A record is machine-local when it describes one machine:
    /// content from a layer other than the project's (the user level's `_user-*`, a host's
    /// `_provided-*`; `crate::layer`), or anything that serves a target outside `project_targets`,
    /// the ones `mars.toml` names, because only this machine's `mars.local.toml` asked for it.
    pub(crate) fn split_machine_local(
        self,
        project_targets: &BTreeSet<String>,
    ) -> (InstalledRecords, InstalledRecords) {
        let provided = self.provided_entries.clone();
        let off_project = |target: &str| !project_targets.contains(target);
        let (mut shared, mut local) = self.split_by(&Away {
            target: &off_project,
            source: &crate::layer::is_machine_local,
            entry: &|target, key| {
                off_project(target) || provided.contains(&(target.to_string(), key.to_string()))
            },
        });
        local.yielded = std::mem::take(&mut shared.yielded);
        local.primary = shared.primary.take();
        local
            .created_files
            .extend(std::mem::take(&mut shared.created_files));
        local.stand_ins = std::mem::take(&mut shared.stand_ins);
        (shared, local)
    }

    /// The one split: a per-output and per-entry choice of the half a record goes to.
    fn split_by(mut self, away: &Away) -> (InstalledRecords, InstalledRecords) {
        let target_away = |target: &str| target != CANONICAL_TARGET_ROOT && (away.target)(target);
        let mut rest = InstalledRecords::default();
        let mut kept_items = IndexMap::new();
        for (key, mut item) in std::mem::take(&mut self.items) {
            let source_away = (away.source)(item.source.as_ref());
            if let Some(target) = item_target(&key, &item) {
                if source_away || target_away(&target) {
                    rest.items.insert(key, item);
                } else {
                    kept_items.insert(key, item);
                }
                continue;
            }
            let had_outputs = !item.outputs.is_empty();
            let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut item.outputs)
                .into_iter()
                .partition(|output| source_away || target_away(&output.target_root));
            if !gone.is_empty() || (source_away && !had_outputs) {
                rest.items.insert(
                    key.clone(),
                    LockedItemV2 {
                        outputs: gone,
                        ..item.clone()
                    },
                );
            }
            if !source_away && (!stay.is_empty() || !had_outputs) {
                item.outputs = stay;
                kept_items.insert(key, item);
            }
        }
        self.items = kept_items;
        (rest.layers, self.layers) = std::mem::take(&mut self.layers)
            .into_iter()
            .partition(|(name, _)| (away.source)(name.as_ref()));
        let entry_away =
            |target: &str, key: &str| target != CANONICAL_TARGET_ROOT && (away.entry)(target, key);
        for (target, records) in std::mem::take(&mut self.config_entries) {
            let (gone, stay): (BTreeMap<_, _>, BTreeMap<_, _>) = records
                .into_iter()
                .partition(|(key, _)| entry_away(&target, key));
            for (side, records) in [(&mut self, stay), (&mut rest, gone)] {
                if !records.is_empty() {
                    side.config_entries.insert(target.clone(), records);
                }
            }
        }
        let (gone, stay) = std::mem::take(&mut self.provided_entries)
            .into_iter()
            .partition(|(target, key)| entry_away(target, key));
        self.provided_entries = stay;
        rest.provided_entries = gone;
        (rest.created_files, self.created_files) = std::mem::take(&mut self.created_files)
            .into_iter()
            .partition(|(target, _)| (away.target)(target));
        (self, rest)
    }

    /// Joins `rest` into `self` output by output and entry by entry, so a shared skill keeps its
    /// `.mars` output in one half and its other outputs in the other. A record both hold from the
    /// same source takes the `rest` value, which describes the file written last; an item in
    /// `rest` from a different source never displaces `self`'s record. A record in both halves is
    /// what a crash mid-move leaves, and joining collapses it.
    pub fn join(&mut self, rest: InstalledRecords) {
        for (key, item) in rest.items {
            match self.items.get_mut(&key) {
                Some(mine) if mine.source == item.source => {
                    mine.outputs.retain(|output| {
                        item.outputs.iter().all(|other| {
                            other.target_root != output.target_root
                                || other.dest_path != output.dest_path
                        })
                    });
                    mine.outputs.extend(item.outputs);
                }
                Some(_) => {}
                None => {
                    self.items.insert(key, item);
                }
            }
        }
        self.items.sort_keys();
        self.layers.extend(rest.layers);
        self.stand_ins.extend(rest.stand_ins);
        for (target, records) in rest.config_entries {
            self.config_entries
                .entry(target)
                .or_default()
                .extend(records);
        }
        self.provided_entries.extend(rest.provided_entries);
        self.created_files.extend(rest.created_files);
        self.yielded.extend(rest.yielded);
        if rest.primary.is_some() {
            self.primary = rest.primary;
        }
    }

    /// The targets this lock holds records for, each once.
    pub fn recorded_targets(&self) -> BTreeSet<String> {
        self.items
            .iter()
            .flat_map(|(key, item)| {
                item_target(key, item)
                    .into_iter()
                    .chain(item.outputs.iter().map(|output| output.target_root.clone()))
            })
            .chain(self.config_entries.keys().cloned())
            .filter(|target| target != CANONICAL_TARGET_ROOT)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::OutputRecord;
    use mars_schema::item::ItemKind;

    fn item(kind: ItemKind, outputs: &[(&str, &str)]) -> LockedItemV2 {
        LockedItemV2 {
            source: "_self".into(),
            kind,
            version: None,
            source_checksum: "sha256:src".into(),
            source_path: None,
            append_instructions: None,
            outputs: outputs
                .iter()
                .map(|(root, dest)| {
                    OutputRecord::installed(root.to_string(), (*dest).into(), "sha256:out".into())
                })
                .collect(),
        }
    }

    fn lock() -> InstalledRecords {
        let mut lock = InstalledRecords::default();
        lock.items.insert(
            "hook/audit@claude".into(),
            item(
                ItemKind::Hook,
                &[(".mars", "hooks/claude/audit"), (".claude", "hooks/audit")],
            ),
        );
        lock.items
            .insert("hook/audit@codex".into(), item(ItemKind::Hook, &[]));
        lock.items.insert(
            "skill/plan".into(),
            item(
                ItemKind::Skill,
                &[(".mars", "skills/plan"), (".claude", "skills/plan")],
            ),
        );
        lock
    }

    #[test]
    fn a_per_target_item_goes_whole_to_the_target_it_serves() {
        let (kept, rest) = lock().split_targets(|target| target == ".claude");
        assert!(kept.items.contains_key("hook/audit@claude"));
        assert_eq!(kept.items["hook/audit@claude"].outputs.len(), 2);
        assert!(rest.items.keys().eq(["hook/audit@codex"]));
        assert_eq!(rest.recorded_targets(), BTreeSet::from([".codex".into()]));
        assert_eq!(kept.items["skill/plan"].outputs.len(), 2);
    }

    #[test]
    fn a_shared_item_splits_by_output_and_merges_back() {
        let whole = lock();
        let (kept, rest) = whole.clone().split_targets(|_| false);
        assert!(kept.items.keys().eq(["skill/plan"]));
        assert_eq!(kept.items["skill/plan"].outputs.len(), 1);
        assert_eq!(rest.items.len(), 3);
        let mut joined = kept;
        joined.join(rest);
        assert!(joined.items.keys().eq(whole.items.keys()));
        assert_eq!(joined.items["skill/plan"].outputs.len(), 2);
    }
}

#[cfg(test)]
mod machine_local_tests {
    use super::*;
    use crate::lock::{ConfigEntryRecord, OutputRecord};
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
        let (committed, local) = shared().split_machine_local(&project(&[".claude"]));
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
        let (committed, local) = shared().split_machine_local(&project(&[".claude", ".agy"]));
        assert_eq!(local, InstalledRecords::default());
        assert_eq!(committed.items["skill/plan"].outputs.len(), 3);
    }

    #[test]
    fn join_inverts_split_and_the_machine_output_wins_a_duplicate() {
        let mut whole = shared();
        whole
            .created_files
            .insert((".claude".into(), ".mcp.json".into()));
        whole
            .created_files
            .insert((".agy".into(), ".agy/mcp_config.json".into()));
        let (committed, local) = whole.clone().split_machine_local(&project(&[".claude"]));
        assert!(committed.created_files.is_empty());
        assert_eq!(local.created_files, whole.created_files);
        let mut joined = committed.clone();
        joined.join(local.clone());
        assert_eq!(joined.items["skill/plan"].outputs.len(), 3);
        assert_eq!(joined.config_entries, whole.config_entries);
        assert_eq!(joined.created_files, whole.created_files);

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
        let (committed, _) = shared().split_machine_local(&project(&[]));
        assert!(
            committed.items["skill/plan"]
                .outputs
                .iter()
                .any(|output| output.target_root == CANONICAL_TARGET_ROOT)
        );
    }
}
