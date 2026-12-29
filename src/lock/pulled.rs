//! Files a pull delivered, for a project that commits its target directories. `git` puts a
//! teammate's file or config entry where this machine's was, and `machine.lock` cannot know it;
//! `mars.lock`, pulled with it, does. What is on disk exactly as `mars.lock` records it for that
//! target is Mars's, whoever's Mars wrote it. Anything else is judged by `machine.lock` alone,
//! and so is the `.mars/` store, which nobody commits.
//!
//! A claim covers no more than was checked. A skill directory is the files its checksum reproduces
//! (`hash::files_covered`). An older Mars replaces and removes a hook or MCP server directory
//! whole, so it counts only when those are all the files in it, ignored ones included. Of a hook
//! file it is the groups that are there.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::{
    CANONICAL_TARGET_ROOT, ConfigEntryRecord, InstalledRecords, LockIndex, LockedItemV2,
    OutputRecord, is_generated_hook_file,
};
use crate::hash;
use crate::layout::Layout;
use crate::target::{HookEntry, hook_file, keyed_entries};
use mars_schema::item::ItemKind;

/// Take into `installed` each record of `shared` that describes what is on disk. Only a record
/// `installed` does not hold already is looked at, so a lock with nothing new in it reads no file.
pub(super) fn claim(layout: &Layout, installed: &mut InstalledRecords, shared: &InstalledRecords) {
    claim_outputs(layout, installed, shared);
    let mut sections = keyed_entries::Sections::default();
    for (target, theirs) in &shared.config_entries {
        let mine = installed.config_entries.entry(target.clone()).or_default();
        claim_hooks(layout, target, mine, theirs);
        for (key, record) in theirs {
            if HookEntry::parse_key(key).is_none()
                && mine.get(key) != Some(record)
                && sections.hold(layout, target, key, record)
            {
                mine.insert(key.clone(), record.clone());
            }
        }
    }
    installed
        .config_entries
        .retain(|_, records| !records.is_empty());
}

fn claim_outputs(layout: &Layout, installed: &mut InstalledRecords, shared: &InstalledRecords) {
    let index = LockIndex::new(installed);
    // Each with the item this machine records that path under, whichever it is.
    let claimed: Vec<(&String, &LockedItemV2, &OutputRecord, Option<String>)> = shared
        .items
        .iter()
        .flat_map(|(key, item)| item.outputs.iter().map(move |output| (key, item, output)))
        .filter(|(_, _, output)| output.target_root != CANONICAL_TARGET_ROOT)
        .filter_map(|(key, item, output)| {
            let mine = index.item_for_output(&output.target_root, &output.dest_path);
            (mine.is_none_or(|(_, _, mine)| mine.state != output.state)
                && on_disk(layout, item.kind, output))
            .then(|| (key, item, output, mine.map(|(key, ..)| key.to_string())))
        })
        .collect();
    let mut added = false;
    for (key, item, output, mine) in claimed {
        if let Some(mine) = mine {
            for record in &mut installed.items[&mine].outputs {
                if record.target_root == output.target_root
                    && crate::target::dest_paths_equivalent(
                        record.dest_path.as_str(),
                        output.dest_path.as_str(),
                    )
                {
                    record.state = output.state.clone();
                }
            }
            continue;
        }
        added = true;
        installed
            .items
            .entry(key.clone())
            .or_insert_with(|| LockedItemV2 {
                outputs: Vec::new(),
                ..item.clone()
            })
            .outputs
            .push(output.clone());
    }
    if added {
        installed.items.sort_keys();
    }
}

/// Whether the file or directory `output` names holds what it records. Mars writes no links there,
/// so what one leads to is not looked at.
fn on_disk(layout: &Layout, kind: ItemKind, output: &OutputRecord) -> bool {
    let Some(recorded) = output.installed_checksum() else {
        return false;
    };
    let path = layout.in_target(&output.target_root, output.dest_path.as_str());
    if kind == ItemKind::Skill {
        return hash::files_covered(&path, None, Some(recorded)).is_some();
    }
    let file = kind == ItemKind::Agent || is_generated_hook_file(kind, output.dest_path.as_str());
    let Ok(metadata) = path.symlink_metadata() else {
        return false;
    };
    let actual = if file && metadata.is_file() {
        hash::hash_file(&path)
    } else if !file && metadata.is_dir() {
        hash::compute_dir_hash(&path)
    } else {
        return false;
    };
    actual.is_ok_and(|actual| actual == recorded.as_ref())
}

/// Hooks are array elements, so a merge can leave this machine's groups beside the teammate's. The
/// two differ by path, and the next sync takes out only what is recorded: a record gets both.
fn claim_hooks(
    layout: &Layout,
    target: &str,
    mine: &mut BTreeMap<String, ConfigEntryRecord>,
    theirs: &BTreeMap<String, ConfigEntryRecord>,
) {
    let new: Vec<_> = theirs
        .iter()
        .filter_map(|(key, record)| Some((key, HookEntry::parse_key(key)?.0, record)))
        .filter(|(key, _, record)| mine.get(*key) != Some(*record))
        .collect();
    let Some(file) = mars_schema::hooks::targets::target(target)
        .and_then(|target| target.merge_file())
        .filter(|_| !new.is_empty())
    else {
        return;
    };
    let mut on_disk = hook_file::Groups::load(&layout.in_target(target, file.file));
    // This machine's first, so a group is a teammate's only when this machine's records leave it.
    let mut kept: HashMap<String, Vec<Value>> = HashMap::new();
    for (key, record) in mine.iter() {
        if let Some((event, _)) = HookEntry::parse_key(key) {
            let mut groups = groups(record);
            groups.retain(|group| on_disk.take(event, group));
            kept.insert(key.clone(), groups);
        }
    }
    for (key, event, record) in new {
        let mut all = kept.remove(key).unwrap_or_default();
        let mut unmatched = all.clone();
        let theirs: Vec<Value> = groups(record)
            .into_iter()
            .filter(
                |group| match unmatched.iter().position(|mine| mine == group) {
                    Some(same) => {
                        unmatched.swap_remove(same);
                        false
                    }
                    None => true,
                },
            )
            .collect();
        // Those edited since stay in the record, so that the sync says so.
        let present = theirs.iter().filter(|group| on_disk.take(event, group));
        if present.count() == 0 {
            continue;
        }
        all.extend(theirs);
        mine.insert(
            key.clone(),
            ConfigEntryRecord {
                emitted_json: Value::Array(all).to_string(),
            },
        );
    }
}

fn groups(record: &ConfigEntryRecord) -> Vec<Value> {
    serde_json::from_str(&record.emitted_json).unwrap_or_default()
}
