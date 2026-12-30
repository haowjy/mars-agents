//! The one reconcile engine for named entries Mars owns in one section of a
//! config file the user may share.
//!
//! A user of the engine declares a [`KeyedSection`] (file and section shape)
//! and a [`KeyedKind`] (lock record key prefix and the words and diagnostic
//! codes of its messages). Ownership follows the lock: an entry still equal to
//! its record is Mars's; an edited one is kept unless forced; an unrecorded one
//! collides unless identical or forced. Hooks are not keyed entries: their
//! event-array semantics differ.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::config_doc::{Doc, SectionFormat};
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::layout::Layout;
use crate::lock::ConfigEntryRecord;

/// Where a kind's entries live: a root-relative file ([`Layout::file`]) and the section in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyedSection {
    pub path: &'static str,
    pub format: SectionFormat,
}

/// What differs between users of the engine. Diagnostic codes are
/// `<code>-divergent`, `<code>-unmanaged-adopted` and `<code>-unmanaged-collision`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyedKind {
    /// Lock record key prefix; the record key is `<prefix><name>`.
    pub key_prefix: &'static str,
    pub code: &'static str,
    /// Singular and plural nouns for messages, e.g. "MCP server" / "MCP servers".
    pub noun: &'static str,
    pub plural: &'static str,
}

impl KeyedKind {
    pub(crate) fn key(&self, name: &str) -> String {
        format!("{}{name}", self.key_prefix)
    }

    fn diagnostic(&self, suffix: &str) -> String {
        format!("{}-{suffix}", self.code)
    }
}

/// An entry Mars wants in the section.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub name: String,
    pub value: Value,
}

impl Rendered {
    pub(crate) fn key(&self, kind: &KeyedKind) -> String {
        kind.key(&self.name)
    }

    pub(crate) fn record(&self) -> ConfigEntryRecord {
        ConfigEntryRecord {
            emitted_json: self.value.to_string(),
        }
    }
}

pub(crate) enum Ownership {
    Unowned,
    Owned,
    Edited,
}

pub(crate) fn ownership(record: Option<&ConfigEntryRecord>, current: &Value) -> Ownership {
    let Some(record) = record else {
        return Ownership::Unowned;
    };
    if serde_json::from_str::<Value>(&record.emitted_json).is_ok_and(|v| v == *current) {
        Ownership::Owned
    } else {
        Ownership::Edited
    }
}

pub(crate) fn validate(section: &KeyedSection, path: &Path) -> Result<(), MarsError> {
    Doc::load(path, section.format).map(|_| ())
}

/// Every entry of the section at `at`, by name; none when the file cannot be read.
pub(crate) fn entries(layout: &Layout, at: KeyedSection) -> Vec<(String, Value)> {
    let Ok(Some(doc)) = Doc::load(&layout.file(at.path), at.format) else {
        return Vec::new();
    };
    doc.names()
        .into_iter()
        .filter_map(|name| Some((doc.get(&name)?, name)))
        .map(|(value, name)| (name, value))
        .collect()
}

/// Whether [`reconcile`] with `force` writes over an entry that Mars did not write or that was
/// edited since.
pub(crate) fn takes_over(
    kind: &KeyedKind,
    section: &KeyedSection,
    layout: &Layout,
    previous: &BTreeMap<String, ConfigEntryRecord>,
    desired: &[Rendered],
) -> bool {
    let current: BTreeMap<_, _> = entries(layout, *section).into_iter().collect();
    desired.iter().any(|entry| {
        current.get(&entry.name).is_some_and(|current| {
            *current != entry.value
                && !matches!(
                    ownership(previous.get(&entry.key(kind)), current),
                    Ownership::Owned
                )
        })
    })
}

/// The sections looked into so far, each read once.
#[derive(Default)]
pub(crate) struct Sections(Vec<(KeyedSection, Option<Doc>)>);

impl Sections {
    /// Whether `target`'s file holds the entry `key` names exactly as `record` has it. A file that
    /// cannot be read holds nothing.
    pub(crate) fn hold(
        &mut self,
        layout: &Layout,
        target: &str,
        key: &str,
        record: &ConfigEntryRecord,
    ) -> bool {
        super::keyed_sections(target)
            .into_iter()
            .filter_map(|(kind, section)| Some((key.strip_prefix(kind.key_prefix)?, section)))
            .any(|(name, section)| {
                self.doc(layout, section)
                    .and_then(|doc| doc.get(name))
                    .is_some_and(|current| {
                        matches!(ownership(Some(record), &current), Ownership::Owned)
                    })
            })
    }

    fn doc(&mut self, layout: &Layout, at: KeyedSection) -> Option<&Doc> {
        let index = self
            .0
            .iter()
            .position(|(section, _)| *section == at)
            .unwrap_or_else(|| {
                let doc = Doc::load(&layout.file(at.path), at.format).ok().flatten();
                self.0.push((at, doc));
                self.0.len() - 1
            });
        self.0[index].1.as_ref()
    }
}

/// Whether the file at `rel_path` (project-relative) holds nothing but entries Mars recorded
/// in `lock` and that still equal what it wrote. A user's entry, an edited one or an
/// unreadable file make it the user's.
pub(crate) fn holds_only_owned(
    layout: &Layout,
    rel_path: &str,
    lock: &crate::lock::InstalledRecords,
) -> bool {
    let mut sections = Vec::new();
    for (target, records) in &lock.config_entries {
        let Some(spec) = super::spec(target) else {
            continue;
        };
        for (kind, section) in spec.keyed_sections() {
            if section.path == rel_path {
                sections.push((kind, section, records));
            }
        }
    }
    let Some((_, first, _)) = sections.first() else {
        return false;
    };
    let Ok(Some(mut doc)) = Doc::load(&layout.file(rel_path), first.format) else {
        return false;
    };
    for (kind, _, records) in sections {
        for (key, record) in records {
            let Some(name) = key.strip_prefix(kind.key_prefix) else {
                continue;
            };
            let owned = doc.get(name).is_some_and(|current| {
                matches!(ownership(Some(record), &current), Ownership::Owned)
            });
            if owned {
                doc.remove(name);
            }
        }
    }
    doc.is_empty()
}

struct Open {
    path: PathBuf,
    doc: Doc,
    existed: bool,
    changed: bool,
}

impl Open {
    fn load(layout: &Layout, at: KeyedSection) -> Result<Self, MarsError> {
        let path = layout.file(at.path);
        let loaded = Doc::load(&path, at.format)?;
        Ok(Self {
            path,
            existed: loaded.is_some(),
            doc: loaded.unwrap_or_else(|| Doc::new(at.format)),
            changed: false,
        })
    }

    fn remove(&mut self, name: &str) {
        self.changed |= self.doc.remove(name);
    }

    fn insert(&mut self, name: &str, value: Value) {
        self.doc.insert(name, value);
        self.changed = true;
    }
}

#[derive(Default)]
pub(crate) struct Reconciled {
    pub records: BTreeMap<String, ConfigEntryRecord>,
    pub removed: Vec<String>,
    /// Whether this reconcile wrote or deleted the file (or, in a dry run, would).
    pub changed: bool,
    /// Whether the file is one Mars created and still holds an entry of
    /// ([`crate::lock::InstalledRecords::created_files`]).
    pub created: bool,
}

/// On failure nothing is retired: the result is `previous`'s records of this
/// kind, so the next sync retries.
///
/// `created` says whether Mars created the file: only then is a file this change leaves empty
/// deleted. A `dry_run` computes the same result and `changed` without saving or deleting the file.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reconcile(
    kind: &KeyedKind,
    section: &KeyedSection,
    layout: &Layout,
    target: &str,
    previous: &BTreeMap<String, ConfigEntryRecord>,
    desired: &[Rendered],
    force: bool,
    created: bool,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> Reconciled {
    let prior: BTreeMap<&str, &ConfigEntryRecord> = previous
        .iter()
        .filter_map(|(key, record)| Some((key.strip_prefix(kind.key_prefix)?, record)))
        .collect();
    // Nothing to write or remove: the user's file is not opened, so a broken one fails nothing.
    if prior.is_empty() && desired.is_empty() {
        return Reconciled::default();
    }
    match try_reconcile(
        kind, section, layout, target, &prior, desired, force, created, dry_run, diag,
    ) {
        Ok(reconciled) => reconciled,
        Err(error) => {
            diag.error(
                "config-entry-write",
                format!("{} in `{target}` were not updated: {error}", kind.plural),
            );
            Reconciled {
                records: prior
                    .into_iter()
                    .map(|(name, record)| (kind.key(name), record.clone()))
                    .collect(),
                removed: Vec::new(),
                changed: false,
                created,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn try_reconcile(
    kind: &KeyedKind,
    section: &KeyedSection,
    layout: &Layout,
    target: &str,
    prior: &BTreeMap<&str, &ConfigEntryRecord>,
    desired: &[Rendered],
    force: bool,
    created: bool,
    dry_run: bool,
    diag: &mut DiagnosticCollector,
) -> Result<Reconciled, MarsError> {
    let noun = kind.noun;
    let mut open = Open::load(layout, *section)?;
    let created = super::still_created(
        &open.path,
        created,
        open.existed,
        prior.keys().any(|name| open.doc.get(name).is_some()),
    );
    let wanted: BTreeSet<&str> = desired.iter().map(|entry| entry.name.as_str()).collect();
    let mut kept = BTreeSet::new();

    for (&name, &record) in prior {
        if wanted.contains(name) {
            continue;
        }
        let Some(current) = open.doc.get(name) else {
            continue;
        };
        match ownership(Some(record), &current) {
            Ownership::Owned => open.remove(name),
            _ => {
                diag.warn(
                    kind.diagnostic("divergent"),
                    format!(
                        "target `{target}` {noun} `{name}` in `{}` was edited after mars wrote it (left in place; delete it by hand if unwanted)",
                        section.path
                    ),
                );
                kept.insert(name);
            }
        }
    }

    let mut records = BTreeMap::new();
    for entry in desired {
        let name = entry.name.as_str();
        let recorded = prior.get(name).copied();
        let existing = open.doc.get(name);
        let write = match &existing {
            Some(existing) if *existing == entry.value => true,
            Some(existing) => match ownership(recorded, existing) {
                Ownership::Owned => true,
                Ownership::Edited if force => true,
                Ownership::Edited => {
                    diag.warn(
                        kind.diagnostic("divergent"),
                        format!(
                            "target `{target}` {noun} `{name}` in `{}` was edited after mars wrote it (preserved; run `{}` to take it over)",
                            section.path,
                            crate::layout::root_cmd("sync --force")
                        ),
                    );
                    false
                }
                Ownership::Unowned if force => {
                    diag.warn(
                        kind.diagnostic("unmanaged-adopted"),
                        format!(
                            "target `{target}` {noun} `{name}` in `{}` was not owned by mars; adopting with `--force`",
                            section.path
                        ),
                    );
                    true
                }
                Ownership::Unowned => {
                    diag.warn(
                        kind.diagnostic("unmanaged-collision"),
                        format!(
                            "target `{target}` {noun} `{name}` in `{}` exists but mars does not own it (preserved; run `{}` to take it over)",
                            section.path,
                            crate::layout::root_cmd("sync --force")
                        ),
                    );
                    false
                }
            },
            None => true,
        };
        if write {
            if existing.as_ref() != Some(&entry.value) {
                open.insert(name, entry.value.clone());
            }
            records.insert(entry.key(kind), entry.record());
        } else if let Some(record) = recorded {
            records.insert(entry.key(kind), record.clone());
        }
    }

    // Only a file Mars created and this reconcile emptied is deleted: any other was there first.
    let changed = open.changed;
    let delete = changed && created && open.existed && open.doc.is_empty();
    if changed && !dry_run {
        if delete {
            crate::target::remove_emptied_file(&open.path)?;
        } else {
            open.doc.save(&open.path)?;
        }
    }
    let exists = if changed { !delete } else { open.existed };

    let removed = prior
        .keys()
        .filter(|name| !wanted.contains(*name) && !kept.contains(*name))
        .map(|name| kind.key(name))
        .collect();
    Ok(Reconciled {
        created: created && exists && !records.is_empty(),
        records,
        removed,
        changed,
    })
}
