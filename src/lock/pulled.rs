//! Files a pull delivered, for a project that commits its target directories. `git` puts a
//! teammate's file or config entry where this machine's was, and `machine.lock` cannot know it;
//! `mars.lock`, pulled with it, does. What is on disk exactly as `mars.lock` records it for that
//! target is Mars's, whoever's Mars wrote it. Anything else is judged by `machine.lock` alone,
//! and so is the `.mars/` store, which nobody commits.

use serde_json::Value;

use super::{
    CANONICAL_TARGET_ROOT, ConfigEntryRecord, InstalledRecords, LockedItemV2, OutputRecord,
    is_generated_hook_file, normalize_dest_path,
};
use crate::hash;
use crate::layout::Layout;
use crate::target::{HookEntry, hook_file, keyed_entries};
use crate::types::ContentHash;
use mars_schema::item::ItemKind;

/// Take into `installed` each record of `shared` that describes what is on disk. Only a record
/// `installed` does not hold already is looked at, so a lock with nothing new in it reads no file.
pub(super) fn claim(layout: &Layout, installed: &mut InstalledRecords, shared: &InstalledRecords) {
    for (key, item) in &shared.items {
        for output in &item.outputs {
            if output.target_root != CANONICAL_TARGET_ROOT
                && installed.recorded(output) != Some(output)
                && on_disk(layout, item.kind, output)
            {
                installed.take_output(key, item, output);
            }
        }
    }
    for (target, records) in &shared.config_entries {
        for (key, record) in records {
            let mine = installed
                .config_entries
                .get(target)
                .and_then(|records| records.get(key));
            if mine == Some(record) {
                continue;
            }
            if let Some(claimed) = claimed_entry(layout, target, key, mine, record) {
                installed
                    .config_entries
                    .entry(target.clone())
                    .or_default()
                    .insert(key.clone(), claimed);
            }
        }
    }
}

impl InstalledRecords {
    fn recorded(&self, output: &OutputRecord) -> Option<&OutputRecord> {
        self.items
            .values()
            .flat_map(|item| &item.outputs)
            .find(|mine| same_place(mine, output))
    }

    /// Records `output` where this machine records that path, whichever item it is under; else
    /// under `key`, which is `item` without its other outputs when it is new here.
    fn take_output(&mut self, key: &str, item: &LockedItemV2, output: &OutputRecord) {
        let mine = self
            .items
            .values_mut()
            .flat_map(|item| &mut item.outputs)
            .find(|mine| same_place(mine, output));
        if let Some(mine) = mine {
            mine.state = output.state.clone();
            return;
        }
        self.items
            .entry(key.to_string())
            .or_insert_with(|| LockedItemV2 {
                outputs: Vec::new(),
                ..item.clone()
            })
            .outputs
            .push(output.clone());
        self.items.sort_keys();
    }
}

fn same_place(a: &OutputRecord, b: &OutputRecord) -> bool {
    a.target_root == b.target_root
        && normalize_dest_path(a.dest_path.as_str()) == normalize_dest_path(b.dest_path.as_str())
}

/// Whether the file or directory `output` names holds what it records. Mars writes no links there,
/// so what one leads to is not looked at.
fn on_disk(layout: &Layout, kind: ItemKind, output: &OutputRecord) -> bool {
    let Some(recorded) = output.installed_checksum() else {
        return false;
    };
    let dest = output.dest_path.as_str();
    let path = layout.in_target(&output.target_root, dest);
    let Ok(metadata) = path.symlink_metadata() else {
        return false;
    };
    let actual = if metadata.is_dir() {
        let dir = hash::normalize_item_dir(&path, kind);
        hash::compute_installed_dir_hash(dir, None, Some(recorded))
    } else if metadata.is_file() && (kind == ItemKind::Agent || is_generated_hook_file(kind, dest))
    {
        hash::hash_file(&path).map(ContentHash::from)
    } else {
        return false;
    };
    actual.is_ok_and(|actual| actual == *recorded)
}

/// The record to keep for a config entry when the file holds `shared` exactly.
fn claimed_entry(
    layout: &Layout,
    target: &str,
    key: &str,
    mine: Option<&ConfigEntryRecord>,
    shared: &ConfigEntryRecord,
) -> Option<ConfigEntryRecord> {
    let Some((event, name)) = HookEntry::parse_key(key) else {
        return keyed_entries::holds(layout, target, key, shared).then(|| shared.clone());
    };
    let file = mars_schema::hooks::targets::target(target)?
        .merge_file()?
        .file;
    let path = layout.in_target(target, file);
    let groups = |record: &ConfigEntryRecord| {
        let entries: Vec<Value> = serde_json::from_str(&record.emitted_json).ok()?;
        let hook = HookEntry {
            name: name.to_string(),
            native_event: event.to_string(),
            entries: entries.clone(),
        };
        (!entries.is_empty() && hook_file::holds_recorded(&path, &[hook])).then_some(entries)
    };
    let theirs = groups(shared)?;
    // Hooks are array elements, so a merge can leave this machine's beside the teammate's. Both
    // are Mars's, and the next sync replaces the two with one.
    let mut all = mine.and_then(groups).unwrap_or_default();
    all.extend(
        theirs
            .into_iter()
            .filter(|entry| !all.contains(entry))
            .collect::<Vec<_>>(),
    );
    Some(ConfigEntryRecord {
        emitted_json: Value::Array(all).to_string(),
    })
}
