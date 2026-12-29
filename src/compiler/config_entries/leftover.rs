//! Decide, before anything is written, which entries already in a portable project's shared files
//! are Mars's. The writers know an entry by comparing it with this machine's record, and a pull can
//! change the file under that record: this brings the records in line with the file, so the
//! writers need no case for it.
//!
//! - The file already holds what Mars would write: a record of the form this machine wrote before
//!   the pull is dropped, not reported as edited.
//! - An entry runs a hook or server out of a target folder by absolute path, and no record is of
//!   it. Someone's older Mars wrote it, or a person did, and nothing tells which: it is a leftover,
//!   reported once and left alone. Mars adds no second copy of that hook beside it.
//! - An entry in the portable form runs a folder that is not here: a teammate committed a hook or
//!   server of their own user level or host. It fails here, so it is reported the same way.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::DesiredKeyed;
use crate::conflict_saves::ConflictSaves;
use crate::diagnostic::DiagnosticCollector;
use crate::layout::{Layout, root_cmd};
use crate::lock::{ConfigEntryRecord, RecordRef};
use crate::target::hook_file::Groups;
use crate::target::keyed_entries::{self, Ownership};
use crate::target::mcp_file::MCP_KIND;
use crate::target::{DirForm, HOOK_KEY_PREFIX, HookEntry};

pub(super) type Records = BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>;

/// What a sync says once about a shared file and has no record of its own for. Each is kept among
/// the target's entry records, under a key no entry has, so that it is news only when it changes
/// (`RecordRef::Entry`).
#[derive(Default)]
pub(super) struct Notes(Records);

impl Notes {
    pub(super) fn add(
        &mut self,
        target: &str,
        about: &str,
        state: &Value,
        code: &'static str,
        message: String,
        diag: &mut DiagnosticCollector,
    ) {
        let key = format!("note:{about}");
        diag.hold_warning(
            RecordRef::Entry {
                target_root: target.to_owned(),
                key: key.clone(),
            },
            code,
            message,
        );
        self.0
            .entry(target.to_owned())
            .or_default()
            .insert(key, record(state));
    }

    pub(super) fn into_records(self) -> Records {
        self.0
    }
}

/// What a sync is about to do with the entries of its targets.
pub(super) struct Plan<'a> {
    pub previous: &'a mut Records,
    pub desired: &'a mut Records,
    pub hooks: &'a mut BTreeMap<String, Vec<HookEntry>>,
    pub keyed: &'a mut DesiredKeyed,
    /// What other machines write where this one cannot: an entry equal to it is Mars's.
    pub elsewhere: &'a Records,
}

pub(super) fn settle(
    layout: &Layout,
    targets: &[String],
    mut plan: Plan<'_>,
    force: bool,
    saves: &ConflictSaves,
    notes: &mut Notes,
    diag: &mut DiagnosticCollector,
) {
    for target in targets {
        let Some(spec) = crate::target::spec(target) else {
            continue;
        };
        if spec.hook_dir != DirForm::Absolute
            && let Some(merge) = super::merge_file(target)
        {
            settle_hooks(
                layout, target, merge.file, &mut plan, force, saves, notes, diag,
            );
        }
        if spec.mcp_dir != DirForm::Absolute
            && let Some(file) = spec.mcp
        {
            settle_servers(layout, target, file.at, &mut plan, force, notes, diag);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn settle_hooks(
    layout: &Layout,
    target: &str,
    file: &str,
    plan: &mut Plan<'_>,
    force: bool,
    saves: &ConflictSaves,
    notes: &mut Notes,
    diag: &mut DiagnosticCollector,
) {
    let path = layout.in_target(target, file);
    let mut disk = Groups::load(&path);
    if disk.is_empty() {
        return;
    }
    let previous = plan.previous.entry(target.to_owned()).or_default();
    // This machine's records first: a group is a leftover only when they leave it.
    let mut recorded: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut pulled = BTreeSet::new();
    let elsewhere = plan.elsewhere.get(target).into_iter().flatten();
    for (local, (key, record)) in previous
        .iter()
        .map(|entry| (true, entry))
        .chain(elsewhere.map(|entry| (false, entry)))
    {
        let Some((event, _)) = HookEntry::parse_key(key) else {
            continue;
        };
        let mut groups = groups(record);
        groups.retain(|group| disk.take(event, group));
        if !local && !groups.is_empty() {
            pulled.insert(key.clone());
        }
        recorded.entry(key.clone()).or_default().extend(groups);
    }
    let hooks = plan.hooks.get_mut(target);
    // The hooks whose every group the file already holds.
    let mut current = Vec::new();
    for hook in hooks.iter().flat_map(|hooks| hooks.iter()) {
        let mine = recorded.get(&hook.key());
        let held = hook.entries.iter().filter(|group| {
            mine.is_some_and(|mine| mine.contains(group)) || disk.take(&hook.native_event, group)
        });
        if held.count() == hook.entries.len() {
            current.push(hook.key());
        }
    }
    let mut leftovers: BTreeMap<String, Leftover> = BTreeMap::new();
    let surface = format!("/{target}/hooks/");
    let ends_name = |c: char| c == '/' || c == '"' || c == '\'' || c == ')' || c.is_whitespace();
    for (event, group) in disk.rest() {
        let wanted = hooks
            .iter()
            .flat_map(|hooks| hooks.iter())
            .filter(|hook| hook.native_event == event);
        // A second copy of what Mars wants is the writer's to take out.
        if wanted.clone().any(|hook| hook.entries.contains(&group)) {
            continue;
        }
        let Some(found) = find(
            &group,
            &surface,
            wanted.map(|hook| hook.name.as_str()),
            layout,
        )
        .or_else(|| find_absent(&group, &surface, ends_name, layout)) else {
            continue;
        };
        leftovers
            .entry(format!("{HOOK_KEY_PREFIX}{event}:{}", found.name))
            .and_modify(|same| same.groups.push(group.clone()))
            .or_insert(Leftover {
                groups: vec![group],
                found,
            });
    }

    for (key, held) in &recorded {
        let known = previous.get(key).map_or(0, |record| groups(record).len());
        let explained = current.contains(key) || leftovers.contains_key(key);
        if pulled.contains(key) || (held.len() < known && explained) {
            if held.is_empty() {
                previous.remove(key);
            } else {
                previous.insert(key.clone(), record(&Value::Array(held.clone())));
            }
        }
    }
    let takes_over = force
        && leftovers.values().any(|leftover| leftover.found.wanted)
        && super::save_config(saves, target, file, &path, diag);
    for (key, leftover) in leftovers {
        let (event, name) = HookEntry::parse_key(&key).expect("made as a hook's key above");
        if leftover.found.wanted && takes_over {
            let mut all = recorded.remove(&key).unwrap_or_default();
            all.extend(leftover.groups);
            previous.insert(key, record(&Value::Array(all)));
            continue;
        }
        let mine = current.contains(&key) || recorded.get(&key).is_some_and(|g| !g.is_empty());
        if leftover.found.wanted && !mine {
            if let Some(hooks) = plan.hooks.get_mut(target) {
                hooks.retain(|hook| hook.key() != key);
            }
            if let Some(records) = plan.desired.get_mut(target) {
                records.remove(&key);
            }
            previous.remove(&key);
        }
        let entry = format!("a `{event}` hook that runs `{}`", leftover.found.path);
        let message = leftover.found.message(
            &format!("{target}/{file}"),
            &entry,
            &format!("hook `{name}`"),
            "it fails, and a failing hook can block every tool call",
            mine,
        );
        notes.add(
            target,
            &key,
            &Value::Array(leftover.groups),
            "config-entry-leftover",
            message,
            diag,
        );
    }
}

fn settle_servers(
    layout: &Layout,
    target: &str,
    at: keyed_entries::KeyedSection,
    plan: &mut Plan<'_>,
    force: bool,
    notes: &mut Notes,
    diag: &mut DiagnosticCollector,
) {
    let previous = plan.previous.entry(target.to_owned()).or_default();
    let elsewhere = plan.elsewhere.get(target);
    let surface = format!("/{target}/mcp/");
    for (name, value) in keyed_entries::entries(layout, at) {
        let key = MCP_KIND.key(&name);
        let owned = |record: Option<&ConfigEntryRecord>| {
            matches!(keyed_entries::ownership(record, &value), Ownership::Owned)
        };
        if owned(elsewhere.and_then(|records| records.get(&key))) {
            previous.insert(key, record(&value));
            continue;
        }
        let wanted = plan.keyed.get(target).and_then(|entries| {
            entries
                .iter()
                .find(|(kind, entry)| *kind == MCP_KIND && entry.name == name)
        });
        if owned(previous.get(&key)) || wanted.is_some_and(|(_, entry)| entry.value == value) {
            continue;
        }
        // The writer takes over what `--force` asks for, whatever the entry is.
        if force && wanted.is_some() {
            continue;
        }
        let Some(found) = find(
            &value,
            &surface,
            wanted.map(|_| name.as_str()).into_iter(),
            layout,
        )
        .or_else(|| find_absent(&value, &surface, |c| c == '/', layout)) else {
            continue;
        };
        // A wanted server's name with another server's folder is the user's own entry.
        if wanted.is_some() && !found.wanted {
            continue;
        }
        previous.remove(&key);
        if let Some(records) = plan.desired.get_mut(target) {
            records.remove(&key);
        }
        if let Some(entries) = plan.keyed.get_mut(target) {
            entries.retain(|(kind, entry)| *kind != MCP_KIND || entry.name != name);
        }
        let entry = format!("MCP server `{name}`, which runs `{}`", found.path);
        let message = found.message(
            at.path,
            &entry,
            &format!("server `{name}`"),
            "the server does not start",
            false,
        );
        notes.add(target, &key, &value, "config-entry-leftover", message, diag);
    }
}

struct Leftover {
    groups: Vec<Value>,
    found: Found,
}

/// A target folder an entry names by absolute path.
struct Found {
    /// The hook or server the folder is named after.
    name: String,
    path: String,
    /// Whether Mars installs that hook or server here.
    wanted: bool,
    /// The entry finds the folder at start, and it is not in this project.
    absent: bool,
}

impl Found {
    /// `failing`: what follows when the entry's folder is missing. `beside`: Mars's own copy is
    /// there too.
    fn message(&self, file: &str, entry: &str, what: &str, failing: &str, beside: bool) -> String {
        if self.absent {
            return format!(
                "`{file}` has {entry}, but that folder is not in this project, so {failing}. Someone probably committed {what} of their own user level or host. Delete the entry and ask them to leave it out of commits"
            );
        }
        let outcome = match (self.wanted, beside) {
            (true, false) => format!(
                "did not add its own {what} beside it. Run `{}` to replace it; the file is saved first",
                root_cmd("sync --force")
            ),
            (true, true) => format!(
                "its own {what} is there too, so both run. Run `{}` to take the other out; the file is saved first",
                root_cmd("sync --force")
            ),
            (false, _) => {
                "installs nothing of that name here. Delete the entry if nobody needs it".to_owned()
            }
        };
        format!(
            "`{file}` has {entry}. Mars has no record of writing it, so it left it alone, and {outcome}"
        )
    }
}

/// The installed folder that a string of `value` names by absolute path: `surface` is
/// `/.codex/hooks/`. A folder of a `wanted` name counts wherever it is. Any other counts only under
/// another root: under this one it can be a hook the user keeps in that folder.
fn find<'a>(
    value: &Value,
    surface: &str,
    wanted: impl Iterator<Item = &'a str> + Clone,
    layout: &Layout,
) -> Option<Found> {
    match value {
        Value::String(text) => text.match_indices(surface).find_map(|(at, _)| {
            let root = absolute_root(&text[..at])?;
            let rest = &text[at + surface.len()..];
            let ends = |c: char| c == '/' || c == '"' || c == '\'' || c.is_whitespace();
            let known = wanted.clone().find(|name| {
                rest.strip_prefix(name)
                    .is_some_and(|after| after.is_empty() || after.starts_with(ends))
            });
            let name = known.unwrap_or_else(|| rest.split(ends).next().unwrap_or(rest));
            let here = layout.root().to_string_lossy().replace('\\', "/");
            (!name.is_empty() && (known.is_some() || root != here)).then(|| Found {
                name: name.to_owned(),
                path: format!("{root}{surface}{name}"),
                wanted: known.is_some(),
                absent: false,
            })
        }),
        Value::Array(values) => values
            .iter()
            .find_map(|value| find(value, surface, wanted.clone(), layout)),
        Value::Object(fields) => fields
            .values()
            .find_map(|value| find(value, surface, wanted.clone(), layout)),
        _ => None,
    }
}

/// The folder that a string of `value` names from the project root (`.codex/hooks/guard`), when it is
/// not there. `ends_name` is what cannot be in a name written without quotes.
fn find_absent(
    value: &Value,
    surface: &str,
    ends_name: impl Fn(char) -> bool + Copy,
    layout: &Layout,
) -> Option<Found> {
    match value {
        Value::String(text) => {
            let relative = &surface[1..];
            text.match_indices(relative).find_map(|(at, _)| {
                let before = &text[..at];
                if !before.is_empty() && !before.ends_with([' ', '\'', '"', '=']) {
                    return None;
                }
                let rest = &text[at + relative.len()..];
                let name = if before.ends_with('\'') {
                    // As `install_dir::shell_word` quotes it.
                    let text = rest.replace(r"'\''", "\0");
                    let end = text.find(['\'', '/']).unwrap_or(text.len());
                    text[..end].replace('\0', "'")
                } else {
                    rest.split(ends_name).next().unwrap_or(rest).to_owned()
                };
                let path = format!("{relative}{name}");
                (!name.is_empty() && !layout.root().join(&path).exists()).then_some(Found {
                    name,
                    path,
                    wanted: false,
                    absent: true,
                })
            })
        }
        Value::Array(values) => values
            .iter()
            .find_map(|value| find_absent(value, surface, ends_name, layout)),
        Value::Object(fields) => fields
            .values()
            .find_map(|value| find_absent(value, surface, ends_name, layout)),
        _ => None,
    }
}

/// The absolute path `before` ends with; it may hold spaces. `None` for a path that is relative or
/// that a shell still has to expand.
fn absolute_root(before: &str) -> Option<&str> {
    let starts_word = |c: char| c.is_whitespace() || "\"'=(;|&<>`".contains(c);
    let start = before
        .match_indices('/')
        .map(|(slash, _)| slash)
        .filter_map(|slash| {
            let head = &before[..slash];
            let drive = head
                .strip_suffix(':')
                .and_then(|head| head.strip_suffix(|c: char| c.is_ascii_alphabetic()))
                .map(str::len);
            let start = drive.unwrap_or(slash);
            (start == 0 || before[..start].ends_with(starts_word)).then_some(start)
        })
        .next_back()?;
    let root = &before[start..];
    // A tilde inside an absolute path (including a Windows short name) is literal.
    let relative = root.ends_with([' ', '.']) || root.contains(['$', '`']);
    (!relative).then_some(root)
}

fn groups(record: &ConfigEntryRecord) -> Vec<Value> {
    serde_json::from_str(&record.emitted_json).unwrap_or_default()
}

fn record(value: &Value) -> ConfigEntryRecord {
    ConfigEntryRecord {
        emitted_json: value.to_string(),
    }
}
