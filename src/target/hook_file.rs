//! Hook config files: a JSON file whose `hooks` object maps a native event to
//! an array of entries (Claude `settings.local.json` and Codex
//! `hooks.json`, the plugin tree's `hooks/hooks.json`).
//!
//! Loaded, edited and saved through [`JsonDoc`], so a rewrite keeps the file's
//! symlink, permissions and key order. Hook entries are unkeyed array
//! elements, so reconciliation adopts and removes whole groups by equality.
//! MCP servers are keyed by name and go through `keyed_entries`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use indexmap::IndexMap;
use mars_schema::ordered::OrderedValue;
use serde_json::Value;

use super::HookEntry;
use super::config_doc::{JsonDoc, to_ordered};
use crate::diagnostic::DiagnosticCollector;
use crate::error::{ConfigError, MarsError};
use crate::lock::ConfigEntryRecord;

const SECTION: &str = "hooks";

fn invalid(message: String) -> MarsError {
    MarsError::Config(ConfigError::Invalid { message })
}

/// Read `path`; `None` when it does not exist. Anything but an object whose
/// `hooks` maps events to arrays is an error, so nothing is written over it.
fn load(path: &Path) -> Result<Option<JsonDoc>, MarsError> {
    let Some(doc) = JsonDoc::load(path, SECTION)? else {
        return Ok(None);
    };
    if let Some((event, _)) = doc.section().and_then(|section| {
        section
            .iter()
            .find(|(_, v)| !matches!(v, OrderedValue::Array(_)))
    }) {
        return Err(invalid(format!(
            "{}: hooks.{event} is not an array",
            path.display()
        )));
    }
    Ok(Some(doc))
}

pub(crate) fn validate(path: &Path) -> Result<(), MarsError> {
    load(path).map(|_| ())
}

/// Append `hooks` to the file at `path`, creating it if needed.
pub(crate) fn write(path: &Path, hooks: &[HookEntry]) -> Result<(), MarsError> {
    let mut doc = load(path)?.unwrap_or_else(|| JsonDoc::new(SECTION));
    append(&mut doc, path, hooks)?;
    doc.save(path)
}

/// What reconciling a hook file did.
pub(crate) struct Reconciled {
    /// The new handler positions, only when the file changed (or would in a dry run).
    pub positions: Option<TrustPositions>,
    /// Whether the file is one Mars created and still holds an entry of
    /// ([`crate::lock::InstalledRecords::created_files`]).
    pub created: bool,
}

/// Reconcile the desired and recorded entries in one load and at most one save.
pub(crate) fn replace(
    path: &Path,
    records: &BTreeMap<String, ConfigEntryRecord>,
    target: &str,
    hooks: &[HookEntry],
    created: bool,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> Result<Reconciled, MarsError> {
    reconcile(path, records, target, hooks, created, dry_run, diag)
}

fn append(doc: &mut JsonDoc, path: &Path, hooks: &[HookEntry]) -> Result<(), MarsError> {
    let section = doc.section_mut();
    for hook in hooks.iter().filter(|hook| !hook.entries.is_empty()) {
        let slot = section
            .entry(hook.native_event.clone())
            .or_insert_with(|| OrderedValue::Array(Vec::new()));
        let OrderedValue::Array(events) = slot else {
            return Err(invalid(format!(
                "{}: hooks.{} is not an array",
                path.display(),
                hook.native_event
            )));
        };
        events.extend(hook.entries.iter().cloned().map(to_ordered));
    }
    Ok(())
}

/// Take one copy of `group` in `current` that no index of `taken` names: groups have no key, so a
/// recorded one is the copy equal to it, and two equal records need two copies. Mars once appended,
/// so the last copy is the likelier one of its own.
fn take_copy(current: &[OrderedValue], group: &OrderedValue, taken: &mut BTreeSet<usize>) -> bool {
    let copy = (0..current.len()).rfind(|i| current[*i] == *group && !taken.contains(i));
    copy.is_some_and(|index| taken.insert(index))
}

/// The matcher groups of one hook file, each to be matched with at most one recorded group.
pub(crate) struct Groups {
    events: IndexMap<String, OrderedValue>,
    taken: BTreeMap<String, BTreeSet<usize>>,
}

impl Groups {
    /// None when the file is missing or unreadable.
    pub(crate) fn load(path: &Path) -> Self {
        let doc = load(path).ok().flatten();
        Self {
            events: doc
                .and_then(|doc| doc.section().cloned())
                .unwrap_or_default(),
            taken: BTreeMap::new(),
        }
    }

    /// Take the copy of `group` the file holds under `event`; whether there was one left.
    pub(crate) fn take(&mut self, event: &str, group: &Value) -> bool {
        let Some(OrderedValue::Array(current)) = self.events.get(event) else {
            return false;
        };
        let taken = self.taken.entry(event.to_string()).or_default();
        take_copy(current, &to_ordered(group.clone()), taken)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// The groups nothing took, each with its event.
    pub(crate) fn rest(&self) -> Vec<(&str, Value)> {
        let mut rest = Vec::new();
        for (event, groups) in &self.events {
            let OrderedValue::Array(groups) = groups else {
                continue;
            };
            let taken = self.taken.get(event);
            for (index, group) in groups.iter().enumerate() {
                if taken.is_none_or(|taken| !taken.contains(&index)) {
                    rest.push((event.as_str(), group.to_json()));
                }
            }
        }
        rest
    }
}

pub(crate) type TrustPositions = BTreeMap<(String, usize, usize), Value>;

/// Where a handler sits in a hook file and what it is: `(event, matcher group, handler)` →
/// the group's matcher and the handler. Codex keys its trust on exactly this, so an entry
/// that moves or changes must be reviewed again. Empty when the file is missing or unreadable.
pub(crate) fn trust_positions(path: &Path) -> TrustPositions {
    match load(path) {
        Ok(Some(doc)) => positions(&doc),
        _ => BTreeMap::new(),
    }
}

fn positions(doc: &JsonDoc) -> TrustPositions {
    let mut positions = BTreeMap::new();
    for (event, groups) in doc.section().into_iter().flatten() {
        let OrderedValue::Array(groups) = groups else {
            continue;
        };
        for (g, group) in groups.iter().enumerate() {
            let group = group.to_json();
            let handlers = group.get("hooks").and_then(Value::as_array);
            for (h, handler) in handlers.into_iter().flatten().enumerate() {
                positions.insert(
                    (event.clone(), g, h),
                    serde_json::json!([group.get("matcher"), handler]),
                );
            }
        }
    }
    positions
}

/// The positions in `after` that hold something `before` did not: a new handler, or one that
/// moved or changed. A handler that only went away needs no new trust. Only events `reads` accepts
/// count: Codex ignores any other key, so a handler there needs no review.
pub(crate) fn untrusted_positions(
    before: &TrustPositions,
    after: &TrustPositions,
    reads: impl Fn(&str) -> bool,
) -> Vec<String> {
    after
        .iter()
        .filter(|((event, _, _), _)| reads(event))
        .filter(|(position, content)| before.get(*position) != Some(*content))
        .map(|((event, group, handler), _)| format!("{event}[{group}][{handler}]"))
        .collect()
}

/// Remove the entries `records` say mars wrote, wherever they still equal what
/// was recorded. The file is saved only if something went, and deleted if Mars `created` it and
/// nothing else is left. A `dry_run` answers without saving.
pub(crate) fn remove_recorded(
    path: &Path,
    records: &BTreeMap<String, ConfigEntryRecord>,
    target: &str,
    created: bool,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> Result<Reconciled, MarsError> {
    reconcile(path, records, target, &[], created, dry_run, diag)
}

#[derive(Default)]
struct EventMerge {
    desired: Vec<OrderedValue>,
    recorded: BTreeSet<usize>,
}

fn reconcile(
    path: &Path,
    records: &BTreeMap<String, ConfigEntryRecord>,
    target: &str,
    hooks: &[HookEntry],
    created: bool,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> Result<Reconciled, MarsError> {
    let loaded = load(path)?;
    let existed = loaded.is_some();
    let writes_any = hooks.iter().any(|hook| !hook.entries.is_empty());
    let unchanged = |created: bool| Reconciled {
        positions: None,
        created: created && existed && writes_any,
    };
    if !existed && hooks.is_empty() {
        return Ok(unchanged(false));
    }
    let mut doc = loaded.unwrap_or_else(|| JsonDoc::new(SECTION));
    let mut events = IndexMap::<&str, EventMerge>::new();
    for hook in hooks.iter().filter(|hook| !hook.entries.is_empty()) {
        events
            .entry(&hook.native_event)
            .or_default()
            .desired
            .extend(hook.entries.iter().cloned().map(to_ordered));
    }
    if let Some(section) = doc.section() {
        match_records(section, records, &mut events, path, target, diag);
    }
    let created = super::still_created(
        path,
        created,
        existed,
        events.values().any(|merge| !merge.recorded.is_empty()),
    );
    if events.is_empty() {
        return Ok(unchanged(created));
    }
    let section = doc.section_mut();
    let mut changed = false;
    for (event, merge) in events {
        let current = section
            .entry(event.to_owned())
            .or_insert_with(|| OrderedValue::Array(Vec::new()));
        let OrderedValue::Array(current) = current else {
            unreachable!("validated on load");
        };
        if merge.apply(current) {
            changed = true;
            if current.is_empty() {
                section.shift_remove(event);
            }
        }
    }
    if !changed {
        return Ok(unchanged(created));
    }
    doc.drop_section_if_empty();
    // Only a file Mars created is deleted when this change empties it: any other was there first
    // and may be the user's, empty on purpose.
    let delete = created && doc.is_empty();
    if !dry_run {
        if delete {
            crate::target::remove_emptied_file(path)?;
        } else {
            doc.save(path)?;
        }
    }
    Ok(Reconciled {
        positions: Some(positions(&doc)),
        created: created && !delete && writes_any,
    })
}

fn match_records<'a>(
    section: &IndexMap<String, OrderedValue>,
    records: &'a BTreeMap<String, ConfigEntryRecord>,
    events: &mut IndexMap<&'a str, EventMerge>,
    path: &Path,
    target: &str,
    diag: &mut DiagnosticCollector,
) {
    for (key, record) in records {
        let Some((event, name)) = HookEntry::parse_key(key) else {
            continue;
        };
        let Ok(expected) = serde_json::from_str::<Vec<Value>>(&record.emitted_json) else {
            continue;
        };
        let mut missing = false;
        for entry in expected.into_iter().map(to_ordered) {
            let Some(OrderedValue::Array(current)) = section.get(event) else {
                missing = true;
                break;
            };
            let recorded = &mut events.entry(event).or_default().recorded;
            missing |= !take_copy(current, &entry, recorded);
        }
        if missing {
            diag.warn(
                "config-divergence",
                format!(
                    "config-divergence: managed hook `{name}` diverged in target `{target}` at `{}`: an entry Mars wrote was edited or deleted; any edited version stays",
                    path.display()
                ),
            );
        }
    }
}

impl EventMerge {
    fn apply(self, current: &mut Vec<OrderedValue>) -> bool {
        let before = current.len();
        let mut next = 0;
        let mut index = 0;
        // Keep the longest prefix of the desired sequence already in order. Re-appending
        // those groups would move handlers Codex may already have trusted.
        current.retain(|group| {
            let recorded = self.recorded.contains(&index);
            index += 1;
            if self.desired.get(next) == Some(group) {
                next += 1;
                true
            } else {
                !recorded && !self.desired.contains(group)
            }
        });
        let changed = current.len() != before || next != self.desired.len();
        current.extend(self.desired.into_iter().skip(next));
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn record(event: &str, command: &str) -> BTreeMap<String, ConfigEntryRecord> {
        BTreeMap::from([(
            format!("hook:{event}:audit"),
            ConfigEntryRecord {
                emitted_json: serde_json::json!([{"hooks": [{"command": command}]}]).to_string(),
            },
        )])
    }

    #[test]
    fn removal_leaves_a_diverged_file_untouched() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("hooks.json");
        let original =
            br#"{"hooks":{"SessionStart":[{"hooks":[{"command":"edited"}]}]},"keep":true}"#;
        std::fs::write(&path, original).unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));

        remove_recorded(
            &path,
            &record("SessionStart", "original"),
            ".codex",
            true,
            false,
            &mut DiagnosticCollector::new(),
        )
        .unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
    }

    #[test]
    fn removal_deletes_a_created_file_it_empties_and_keeps_one_with_a_user_key() {
        let tmp = TempDir::new().unwrap();
        // The directory stays: a deleted file takes only an empty directory with it.
        std::fs::write(tmp.path().join("other"), "").unwrap();
        let hook = r#"{"hooks":{"SessionStart":[{"hooks":[{"command":"original"}]}]}"#;
        for (name, user_key, left) in [
            ("owned.json", "", false),
            ("shared.json", r#","keep":1"#, true),
        ] {
            let path = tmp.path().join(name);
            std::fs::write(&path, format!("{hook}{user_key}}}")).unwrap();
            remove_recorded(
                &path,
                &record("SessionStart", "original"),
                ".claude",
                true,
                false,
                &mut DiagnosticCollector::new(),
            )
            .unwrap();
            assert_eq!(path.exists(), left, "{name}");
        }
    }
}
