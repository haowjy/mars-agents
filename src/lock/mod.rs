use mars_schema::append_instructions::AppendInstructions;
use mars_schema::item::ItemKind;
use mars_schema::names::ItemName;
use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::diagnostic::Diagnostic;
use crate::error::{LockError, MarsError};
use crate::models::ModelAlias;
use crate::types::{ContentHash, DestPath, SourceName, SourceOrigin};

mod targets;
pub(crate) mod v3;

/// Each package's version, as `[dependencies.*]` of `mars.lock` records it: the same for everyone
/// who shares the project. A package a machine-local layer brings is not here but in
/// [`InstalledRecords::layers`].
pub type Versions = IndexMap<SourceName, LockedDependency>;

/// What a root's lock files say. Versions come from `mars.lock` and ownership from this machine's
/// record, so a pulled `mars.lock` moves the versions and says nothing about the files here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LockFile {
    /// What `mars.lock` holds of them. What is installed here can differ
    /// ([`InstalledRecords::stand_ins`]).
    pub versions: Versions,
    /// What Mars installed on this machine: the only proof that a file is Mars's.
    pub installed: InstalledRecords,
}

/// The files and config entries Mars installed, and what else it worked out as it did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InstalledRecords {
    /// The rows of the packages a machine-local layer brings (`_user-*`, `_provided-*`).
    pub layers: IndexMap<SourceName, LockedDependency>,
    /// The project's packages that are installed here from somewhere else than the row in a
    /// `mars.lock` of version 4 says: from an override, at an older version this Mars can run, or
    /// at another commit because the locked one is gone. The next sync prefers them only where it
    /// still can't follow the row.
    pub stand_ins: IndexMap<SourceName, LockedDependency>,
    pub items: IndexMap<String, LockedItemV2>,
    pub config_entries: BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    /// Dependency model alias winners (declaration-order merged, dependency-only).
    pub dependency_model_aliases: IndexMap<String, ModelAlias>,
    /// `(target, record key)` of the config entries a layer other than the project's wrote (the
    /// user level's, a host's; the wire name predates the user level). Only
    /// `machine.lock` holds the field: a provided entry stays there when its target joins
    /// `mars.toml`, and a local-only target's own entries are not in it. Only a hook or MCP key
    /// can be provided ([`can_be_provided`]).
    pub provided_entries: std::collections::BTreeSet<(String, String)>,
    /// What this project does not install, with why (`sync::machine_local::leave_out`): an item
    /// whose name another source won, the project's packages included, a reserved host suffix, or
    /// a machine-local remote MCP server with a literal header value. What
    /// `mars list` and `mars why` show of them, and the record whose change makes the warning
    /// news. Never in a project's `mars.lock`, because this machine's layers take part.
    pub yielded: Vec<YieldedRecord>,
    /// The agent this project starts in when no setting names one. Kept out of a project's
    /// `mars.lock` like `yielded`, because the user level's packages can supply it and its layers
    /// can take its name.
    pub primary: Option<PrimaryRecord>,
    /// `(target, file)` of each config file Mars created and still holds an entry of, `file` as
    /// the target's keyed section or hook file names it. Only a file in it is deleted when Mars's
    /// change leaves it empty: any other was there first and may be the user's, empty on purpose.
    /// Only `machine.lock` (and the user level's one file) holds it: whether Mars made a file is
    /// true of this machine. An older Mars drops it when it rewrites the file, and then the files
    /// count as the user's.
    pub created_files: CreatedFiles,
}

/// See [`InstalledRecords::created_files`].
pub type CreatedFiles = std::collections::BTreeSet<(String, String)>;

/// One thing a sync left out for the project's sake, as `machine.lock` records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YieldedRecord {
    pub kind: ItemKind,
    /// `.mars` for an agent, skill or bootstrap doc, which yields on every target; the target
    /// for a hook or MCP server.
    pub target: String,
    pub name: String,
    pub source: SourceName,
    /// Why, as the sync's warning says it.
    pub why: String,
}

/// The default agent a package's `[package.primary]` supplies (`sync::finalize::default_primary`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimaryRecord {
    /// The name it is installed under.
    pub agent: ItemName,
    pub source: SourceName,
}

impl LockFile {
    /// The row of `name` as installed here, whichever layer brings it.
    pub(crate) fn dependency(&self, name: &str) -> Option<&LockedDependency> {
        (self.installed.stand_ins.get(name))
            .or_else(|| self.versions.get(name))
            .or_else(|| self.installed.layers.get(name))
    }
}

impl InstalledRecords {
    /// What the packages append for the installed agent `name`.
    pub(crate) fn agent_instructions(&self, name: &str) -> Option<&AppendInstructions> {
        self.items
            .get(&format!("{}/{name}", ItemKind::Agent))?
            .append_instructions
            .as_ref()
    }

    /// The item installed at `dest_path` in the store.
    pub fn find_canonical(&self, dest_path: &DestPath) -> Option<LockedItem> {
        find_canonical_item(&self.items, dest_path)
    }

    /// The record of the store path `dest_path`, and its item's kind.
    pub(crate) fn canonical_output_mut(
        &mut self,
        dest_path: &DestPath,
    ) -> Option<(ItemKind, &mut OutputRecord)> {
        self.items.values_mut().find_map(|item| {
            let kind = item.kind;
            item.outputs
                .iter_mut()
                .find(|output| {
                    output.target_root == CANONICAL_TARGET_ROOT && output.dest_path == *dest_path
                })
                .map(|output| (kind, output))
        })
    }

    pub fn contains_dest_path(&self, dest_path: &DestPath) -> bool {
        self.items.values().any(|item| {
            item.outputs.iter().any(|o| {
                crate::target::dest_paths_equivalent(o.dest_path.as_str(), dest_path.as_str())
            })
        })
    }

    pub fn all_output_dest_paths(&self) -> impl Iterator<Item = &DestPath> {
        self.items
            .values()
            .flat_map(|item| item.outputs.iter().map(|o| &o.dest_path))
    }

    pub fn output_dest_paths_for_target(&self, target_root: &str) -> HashSet<String> {
        self.items
            .values()
            .flat_map(|item| item.outputs.iter())
            .filter(|output| output.target_root == target_root)
            .map(|output| output.dest_path.to_string())
            .collect()
    }

    /// Every record under `target_root`, with the kind of the item it belongs to.
    pub(crate) fn output_records_for_target<'a>(
        &'a self,
        target_root: &'a str,
    ) -> impl Iterator<Item = (ItemKind, &'a OutputRecord)> {
        self.items.values().flat_map(move |item| {
            item.outputs
                .iter()
                .filter(move |output| output.target_root == target_root)
                .map(move |output| (item.kind, output))
        })
    }

    pub fn contains_output(&self, target_root: &str, dest_path: &str) -> bool {
        self.items.values().any(|item| {
            item.outputs.iter().any(|output| {
                output.target_root == target_root
                    && crate::target::dest_paths_equivalent(output.dest_path.as_str(), dest_path)
            })
        })
    }

    /// The installed checksum claimed for `dest_path` under `target_root`.
    ///
    /// Pending-deletion records intentionally return `None`: they authorize a
    /// removal retry, but do not authorize treating whatever is currently at
    /// the path as Mars-installed content.
    pub(crate) fn installed_checksum_for_output(
        &self,
        target_root: &str,
        dest_path: &str,
    ) -> Option<&ContentHash> {
        self.items.values().find_map(|item| {
            item.outputs.iter().find_map(|output| {
                (output.target_root == target_root
                    && crate::target::dest_paths_equivalent(output.dest_path.as_str(), dest_path))
                .then(|| output.installed_checksum())
                .flatten()
            })
        })
    }

    pub fn canonical_flat_items(&self) -> Vec<(DestPath, LockedItem)> {
        self.flat_items_for_target(CANONICAL_TARGET_ROOT)
    }

    pub fn flat_items_for_target(&self, target_root: &str) -> Vec<(DestPath, LockedItem)> {
        self.items
            .values()
            .flat_map(|item_v2| {
                item_v2.outputs.iter().filter_map(|output| {
                    if output.target_root != target_root {
                        return None;
                    }
                    let installed_checksum = output.installed_checksum()?;
                    Some((
                        output.dest_path.clone(),
                        LockedItem {
                            source: item_v2.source.clone(),
                            kind: item_v2.kind,
                            version: item_v2.version.clone(),
                            source_checksum: item_v2.source_checksum.clone(),
                            installed_checksum: installed_checksum.clone(),
                            dest_path: output.dest_path.clone(),
                        },
                    ))
                })
            })
            .collect()
    }
}

fn find_canonical_item(
    items: &IndexMap<String, LockedItemV2>,
    dest_path: &DestPath,
) -> Option<LockedItem> {
    for item_v2 in items.values() {
        for output in &item_v2.outputs {
            if output.target_root == CANONICAL_TARGET_ROOT
                && crate::target::dest_paths_equivalent(
                    output.dest_path.as_str(),
                    dest_path.as_str(),
                )
                && let Some(installed_checksum) = output.installed_checksum()
            {
                return Some(LockedItem {
                    source: item_v2.source.clone(),
                    kind: item_v2.kind,
                    version: item_v2.version.clone(),
                    source_checksum: item_v2.source_checksum.clone(),
                    installed_checksum: installed_checksum.clone(),
                    dest_path: output.dest_path.clone(),
                });
            }
        }
    }
    None
}

pub struct LockIndex<'a> {
    lock: &'a InstalledRecords,
    by_output: HashMap<(String, String), (&'a str, usize)>,
}

impl<'a> LockIndex<'a> {
    pub fn new(lock: &'a InstalledRecords) -> Self {
        let mut by_output = HashMap::new();
        for (key, item) in &lock.items {
            for (idx, output) in item.outputs.iter().enumerate() {
                let normalized_dest = normalize_dest_path(output.dest_path.as_str());
                by_output.insert(
                    (output.target_root.clone(), normalized_dest),
                    (key.as_str(), idx),
                );
            }
        }

        Self { lock, by_output }
    }

    pub fn find_output(&self, target_root: &str, dest_path: &DestPath) -> Option<LockedItem> {
        let (item_key, output_idx) = *self.by_output.get(&(
            target_root.to_string(),
            normalize_dest_path(dest_path.as_str()),
        ))?;
        self.locked_item_for(item_key, output_idx)
    }

    pub(crate) fn item_for_output(
        &self,
        target_root: &str,
        dest_path: &DestPath,
    ) -> Option<(&'a str, &'a LockedItemV2, &'a OutputRecord)> {
        let (item_key, output_idx) = *self.by_output.get(&(
            target_root.to_string(),
            normalize_dest_path(dest_path.as_str()),
        ))?;
        let item = self.lock.items.get(item_key)?;
        let output = item.outputs.get(output_idx)?;
        Some((item_key, item, output))
    }

    pub fn contains_output(&self, target_root: &str, dest_path: &DestPath) -> bool {
        self.by_output.contains_key(&(
            target_root.to_string(),
            normalize_dest_path(dest_path.as_str()),
        ))
    }

    pub(crate) fn contains_installed_output(
        &self,
        target_root: &str,
        dest_path: &DestPath,
    ) -> bool {
        self.item_for_output(target_root, dest_path)
            .is_some_and(|(_, _, output)| output.installed_checksum().is_some())
    }

    fn locked_item_for(&self, item_key: &str, output_idx: usize) -> Option<LockedItem> {
        let item_v2 = self.lock.items.get(item_key)?;
        let output = item_v2.outputs.get(output_idx)?;
        let installed_checksum = output.installed_checksum()?;
        Some(LockedItem {
            source: item_v2.source.clone(),
            kind: item_v2.kind,
            version: item_v2.version.clone(),
            source_checksum: item_v2.source_checksum.clone(),
            installed_checksum: installed_checksum.clone(),
            dest_path: output.dest_path.clone(),
        })
    }
}

fn normalize_dest_path(s: &str) -> String {
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.to_string()
    }
}

pub use mars_schema::resolve::{LockedContent, LockedDependency};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LockedItemV2 {
    pub source: SourceName,
    #[serde(with = "lock_kind")]
    pub kind: ItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub source_checksum: ContentHash,
    /// A hook's source directory relative to its package root (`hooks/guard`), always with
    /// `/`. It finds the hook's last install when its `hook.toml` no longer reads and its
    /// name with it. Absent on other kinds and on locks written before Mars 0.25, which
    /// older Mars also ignores and drops on rewrite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    /// What the packages' `[package.agents.<name>]` append for an agent, as one layer. A launch
    /// reads it here, and on the item it follows its agent to the file that records it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append_instructions: Option<AppendInstructions>,
    pub outputs: Vec<OutputRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutputRecord {
    pub target_root: String,
    pub dest_path: DestPath,
    #[serde(flatten)]
    pub state: OutputState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum OutputState {
    /// Mars confirms its installed bytes are present at the path.
    Installed { installed_checksum: ContentHash },
    /// Removal was not confirmed; retain path ownership solely to retry deletion.
    PendingDeletion,
}

/// Whether a lock output is a file Mars generated for a hook (`mars-<name>.ts`,
/// `mars-<name>.hooks.ts` or an `.agy` `hooks/mars-<name>.hooks.json`) rather than the hook's
/// directory copy (`hooks/<name>`). The lock records the file's plain content hash, not a
/// directory hash. The directory a file sits in says nothing: `.agy` keeps its data file
/// beside the hook's directory.
pub fn is_generated_hook_file(kind: ItemKind, dest_path: &str) -> bool {
    let file_name = dest_path.rsplit('/').next().unwrap_or(dest_path);
    kind == ItemKind::Hook
        && file_name.starts_with("mars-")
        && (file_name.ends_with(".ts") || file_name.ends_with(".json"))
}

impl OutputRecord {
    pub fn installed(
        target_root: String,
        dest_path: DestPath,
        installed_checksum: ContentHash,
    ) -> Self {
        Self {
            target_root,
            dest_path,
            state: OutputState::Installed { installed_checksum },
        }
    }

    pub fn pending_deletion(
        target_root: impl Into<String>,
        dest_path: impl Into<DestPath>,
    ) -> Self {
        Self {
            target_root: target_root.into(),
            dest_path: dest_path.into(),
            state: OutputState::PendingDeletion,
        }
    }

    pub fn installed_checksum(&self) -> Option<&ContentHash> {
        match &self.state {
            OutputState::Installed { installed_checksum } => Some(installed_checksum),
            OutputState::PendingDeletion => None,
        }
    }

    pub fn mark_installed(&mut self, installed_checksum: ContentHash) {
        self.state = OutputState::Installed { installed_checksum };
    }

    pub fn mark_pending_deletion(&mut self) {
        self.state = OutputState::PendingDeletion;
    }
}

/// Ownership record for one target-native config entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigEntryRecord {
    /// Canonical JSON for the exact post-substitution entry the target wrote:
    /// a hook's entry array, or an MCP server's entry. An entry on disk that
    /// still equals it is mars's; one that differs was edited and is left alone.
    pub emitted_json: String,
}

/// Flat view of a single installed item — used by diff, plan, and apply stages.
///
/// Constructed from [`LockedItemV2`] + one [`OutputRecord`]; preserves backward
/// compat with code that operates on per-dest-path records.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LockedItem {
    pub source: SourceName,
    #[serde(with = "lock_kind")]
    pub kind: ItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub source_checksum: ContentHash,
    pub installed_checksum: ContentHash,
    pub dest_path: DestPath,
}

// Re-export ItemKind and ItemId from types — they're shared vocabulary,
// not lock-specific. This preserves `use mars_schema::item::ItemKind` compatibility.
pub use crate::types::ItemId;

/// `kind` as `mars.lock` spells it. Mars ≤0.21 reads lowercase kinds only (`bootstrapdoc`,
/// `mcpserver`), so those stay what this version writes; it reads both spellings.
mod lock_kind {
    use mars_schema::item::ItemKind;
    use serde::de::IntoDeserializer;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(kind: &ItemKind, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&kind.to_string().replace('-', ""))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ItemKind, D::Error> {
        let text = String::deserialize(deserializer)?;
        let kebab = match text.as_str() {
            "mcpserver" => "mcp-server",
            "bootstrapdoc" => "bootstrap-doc",
            other => other,
        };
        ItemKind::deserialize(kebab.into_deserializer())
    }
}

/// Provided content writes hooks and MCP servers into a target's config. The target's own
/// entries (`manifest:`, `pointer:`) are never provided, whatever an older file marked.
pub(crate) fn can_be_provided(key: &str) -> bool {
    key.starts_with(crate::target::mcp_file::MCP_KIND.key_prefix)
        || key.starts_with(crate::target::plugin::HOOK_ENTRY_KIND.key_prefix)
        || crate::target::HookEntry::parse_key(key).is_some()
}

use crate::layout::{LOCK_FILE, Layout};
/// A lock file that holds what a machine installed: `machine.lock`, the user level's `mars.lock`,
/// and the `mars.lock` of a project that isn't portable (`config::is_portable`).
const RECORDS_VERSION: u32 = 3;
/// The `mars.lock` of a portable project: its dependencies' versions and nothing else.
const VERSIONS_VERSION: u32 = 4;
pub const CANONICAL_TARGET_ROOT: &str = ".mars";

#[derive(Deserialize)]
struct LockFileWire {
    #[serde(default)]
    complete: bool,
    #[serde(default)]
    dependencies: IndexMap<SourceName, LockedDependency>,
    #[serde(default)]
    stand_ins: IndexMap<SourceName, LockedDependency>,
    #[serde(default)]
    items: IndexMap<String, LockedItemV2>,
    #[serde(default)]
    config_entries: BTreeMap<String, BTreeMap<String, ConfigEntryRecordWire>>,
    dependency_model_aliases: Option<IndexMap<String, ModelAlias>>,
    provided_entries: Option<std::collections::BTreeSet<(String, String)>>,
    #[serde(default)]
    yielded: Vec<YieldedRecord>,
    primary: Option<PrimaryRecord>,
    #[serde(default)]
    created_files: CreatedFiles,
}

#[derive(Serialize, Deserialize)]
struct VersionsFile {
    version: u32,
    #[serde(default)]
    dependencies: Versions,
}

/// The parts of a v2 lock (mars 0.11 and earlier) that still mean something: the
/// resolved dependencies and their aliases. Everything else is dropped on load.
#[derive(Deserialize)]
struct LockFileV2Wire {
    #[serde(default)]
    dependencies: IndexMap<SourceName, LockedDependency>,
    dependency_model_aliases: Option<IndexMap<String, ModelAlias>>,
}

/// A config-entry record as an older mars may have written it, `emitted_json` included or not.
#[derive(Deserialize)]
#[serde(rename = "config entry record")]
struct ConfigEntryRecordWire {
    #[serde(default)]
    emitted_json: Option<String>,
}

/// Which of a root's lock files a path is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LockKind {
    /// A project's `mars.lock`, which it shares.
    Shared,
    /// A project's `machine.lock`, beside a `mars.lock` that holds only versions or one that also
    /// holds records.
    Machine { versions_only: bool },
    /// The user level's one `mars.lock`: versions and ownership in one file, because nobody
    /// shares it.
    User,
}

/// What a command does with a lock file it cannot parse. One from a newer Mars is refused either
/// way: rebuilding it would throw away what that Mars recorded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnCorrupt {
    Fail,
    /// Go on as if the file were absent, with a warning. The file itself stays until a write
    /// replaces it.
    Rebuild,
}

pub fn load(layout: &Layout) -> Result<LockFile, MarsError> {
    Ok(read(layout, OnCorrupt::Fail)?.lock)
}

/// [`load`] for a command that writes the lock or tells a user what `mars.lock` says.
pub(crate) fn load_shared(layout: &Layout, on_corrupt: OnCorrupt) -> Result<Loaded, MarsError> {
    read(layout, on_corrupt)
}

/// Load lock for runtime alias commands (`models list/resolve`, launch bundle routing).
///
/// The packages' aliases are in `machine.lock` for a project whose `mars.lock` holds only
/// versions, so before the first sync here there are none, and the run says so.
///
/// Legacy v2 lock files created before dependency aliases were moved into `mars.lock`
/// may omit `dependency_model_aliases` entirely. When dependency entries exist, runtime
/// alias consumers must fail closed so dependency alias authority is not silently treated
/// as empty.
pub fn load_for_runtime_aliases(layout: &Layout) -> Result<LockFile, MarsError> {
    let loaded = read(layout, OnCorrupt::Fail)?;
    if loaded.versions_only {
        if !loaded.complete && !loaded.lock.versions.is_empty() {
            crate::diagnostic::raise_notice(lock_warning(
                "project-not-synced",
                format!(
                    "this project was not synced on this machine, so its packages' model aliases and agent instructions are missing here; run `{}`",
                    layout.cmd("sync")
                ),
            ));
        }
        return Ok(loaded.lock);
    }
    if !loaded.aliases_recorded && !loaded.lock.versions.is_empty() {
        return Err(LockError::Corrupt {
            message: format!(
                "legacy {} is missing `dependency_model_aliases` for dependency alias authority; run `{}` to update it",
                LOCK_FILE,
                layout.cmd("sync")
            ),
        }
        .into());
    }
    Ok(loaded.lock)
}

/// A root's lock files as read.
pub(crate) struct Loaded {
    pub lock: LockFile,
    /// The records `mars.lock` holds, which describe whichever machine wrote it. They prove nothing
    /// about a file here.
    pub shared: InstalledRecords,
    /// What reading the files has to say.
    pub diagnostics: Vec<Diagnostic>,
    /// `mars.lock` is there, holds only versions, and could be read.
    pub versions_only: bool,
    /// `machine.lock` is this machine's whole record.
    pub complete: bool,
    aliases_recorded: bool,
}

/// Reads a root's lock files. A `machine.lock` marked `complete` is the record of what is installed
/// here. Without the mark (no sync since Mars began to write it, or an older Mars rewrote the
/// file), the record is what the two files hold together, as an older Mars reads them; a `mars.lock`
/// of versions has nothing to add (`sync::shared` refuses to go on from there).
fn read(layout: &Layout, on_corrupt: OnCorrupt) -> Result<Loaded, MarsError> {
    let Some(machine_path) = layout.machine_lock() else {
        let own = read_lock_file(layout, &layout.lock(), LockKind::User, on_corrupt)?;
        let mut diagnostics = own.diagnostics;
        diagnostics.extend(own.records_diagnostics);
        let mut installed = own.records;
        settle_shared_agent_files(layout, &mut installed);
        return Ok(Loaded {
            shared: installed.clone(),
            lock: LockFile {
                versions: own.dependencies,
                installed,
            },
            diagnostics,
            versions_only: false,
            complete: true,
            aliases_recorded: own.aliases_recorded,
        });
    };
    let mut shared = read_lock_file(layout, &layout.lock(), LockKind::Shared, on_corrupt)?;
    let versions_only = shared.versions_only;
    let machine = read_lock_file(
        layout,
        &machine_path,
        LockKind::Machine { versions_only },
        on_corrupt,
    )?;
    settle_shared_agent_files(layout, &mut shared.records);
    let mut diagnostics = machine.diagnostics;
    diagnostics.extend(machine.records_diagnostics);
    diagnostics.extend(shared.diagnostics);
    if !machine.complete {
        diagnostics.extend(shared.records_diagnostics);
    }
    let mut installed = if versions_only {
        machine.records
    } else {
        v3::installed(layout, &shared.records, machine.records, machine.complete)
    };
    settle_shared_agent_files(layout, &mut installed);
    Ok(Loaded {
        lock: LockFile {
            versions: shared.dependencies,
            installed,
        },
        shared: shared.records,
        diagnostics,
        versions_only,
        complete: machine.complete,
        aliases_recorded: machine.complete || shared.aliases_recorded,
    })
}

/// Leave each native agent file one owner. A Mars before 0.54 named the file after the agent's
/// frontmatter `name`, so two agents with one `name` wrote the same file and both recorded it,
/// each with its own checksum. Only the record that matches the file says who wrote it last; with
/// none, the file was edited, and any installed record says so.
fn settle_shared_agent_files(layout: &Layout, lock: &mut InstalledRecords) {
    let mut claims: HashMap<(String, String), Vec<(usize, OutputState)>> = HashMap::new();
    for (index, item) in lock.items.values().enumerate() {
        if item.kind != ItemKind::Agent {
            continue;
        }
        for output in &item.outputs {
            if output.target_root != CANONICAL_TARGET_ROOT {
                claims
                    .entry((
                        output.target_root.clone(),
                        normalize_dest_path(output.dest_path.as_str()),
                    ))
                    .or_default()
                    .push((index, output.state.clone()));
            }
        }
    }
    for ((target_root, dest), claims) in claims {
        if claims.len() < 2 {
            continue;
        }
        let path = layout.in_target(&target_root, &dest);
        // Mars writes only regular files here. Reading anything else can follow a link or block.
        let actual = std::fs::symlink_metadata(&path)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|_| crate::hash::hash_file(&path).ok())
            .map(ContentHash::from);
        let rank = |state: &OutputState| match state {
            OutputState::Installed { installed_checksum } => {
                u8::from(actual.as_ref() != Some(installed_checksum))
            }
            OutputState::PendingDeletion => 2,
        };
        let owner = claims
            .iter()
            .min_by_key(|(_, state)| rank(state))
            .expect("two claims")
            .0;
        for (index, _) in claims.iter().filter(|(index, _)| *index != owner) {
            lock.items[*index].outputs.retain(|output| {
                output.target_root != target_root
                    || normalize_dest_path(output.dest_path.as_str()) != dest
            });
        }
    }
}

/// One lock file as read. An absent file is the default.
#[derive(Default)]
struct LockFileRead {
    /// Rows of the project's own graph. A layer's are in `records`.
    dependencies: Versions,
    records: InstalledRecords,
    /// Whether the file says it holds every record of this machine.
    complete: bool,
    /// Whether the file holds versions and nothing else.
    versions_only: bool,
    aliases_recorded: bool,
    diagnostics: Vec<Diagnostic>,
    /// Said only when `records` count as ownership.
    records_diagnostics: Vec<Diagnostic>,
}

fn read_lock_file(
    layout: &Layout,
    path: &Path,
    kind: LockKind,
    on_corrupt: OnCorrupt,
) -> Result<LockFileRead, MarsError> {
    let content = match std::fs::read(path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LockFileRead {
                aliases_recorded: true,
                ..Default::default()
            });
        }
        Err(e) => return Err(LockError::Io(e).into()),
    };
    match parse_lock_file(layout, path, &content, kind) {
        Err(LockError::Corrupt { message }) if on_corrupt == OnCorrupt::Rebuild => {
            Ok(LockFileRead {
                diagnostics: vec![lock_warning(
                    "corrupt-lock-rebuild",
                    format!(
                        "{message}; lock is corrupt, rebuilding {}",
                        rebuilt_from(kind)
                    ),
                )],
                ..Default::default()
            })
        }
        read => Ok(read?),
    }
}

/// What a repair puts in place of a file it cannot read.
fn rebuilt_from(kind: LockKind) -> &'static str {
    match kind {
        LockKind::Shared => "it from mars.toml, which resolves every version again",
        LockKind::Machine {
            versions_only: true,
        } => {
            "it from what this sync installs. A file that Mars installed and this sync does not stays, and Mars no longer manages it"
        }
        LockKind::Machine {
            versions_only: false,
        } => {
            "it from mars.lock and what this sync installs. A file that Mars installed and neither names stays, and Mars no longer manages it"
        }
        LockKind::User => "it from mars.toml + dependencies",
    }
}

fn parse_lock_file(
    layout: &Layout,
    path: &Path,
    content: &[u8],
    kind: LockKind,
) -> Result<LockFileRead, LockError> {
    let corrupt = |what: &str, error: &dyn std::fmt::Display| LockError::Corrupt {
        message: format!("failed to parse {}{what}: {error}", path.display()),
    };
    let text = std::str::from_utf8(content).map_err(|error| corrupt("", &error))?;
    let value: toml::Value = toml::from_str(text).map_err(|error| corrupt("", &error))?;
    let version = value
        .get("version")
        .and_then(toml::Value::as_integer)
        .ok_or_else(|| LockError::Corrupt {
            message: format!("{} has no integer lock version", path.display()),
        })?;
    match u32::try_from(version) {
        Ok(VERSIONS_VERSION) if kind == LockKind::Shared => {
            let wire: VersionsFile = value
                .try_into()
                .map_err(|error| corrupt(" lock version 4", &error))?;
            Ok(LockFileRead {
                dependencies: wire.dependencies,
                versions_only: true,
                ..Default::default()
            })
        }
        Ok(RECORDS_VERSION) => {
            let wire: LockFileWire = value
                .try_into()
                .map_err(|error| corrupt(" lock version 3", &error))?;
            Ok(LockFileRead::from_wire(wire, path, kind))
        }
        Ok(2) => {
            let wire: LockFileV2Wire = value
                .try_into()
                .map_err(|error| corrupt(" lock version 2", &error))?;
            Ok(LockFileRead {
                dependencies: wire.dependencies,
                aliases_recorded: wire.dependency_model_aliases.is_some(),
                records: InstalledRecords {
                    dependency_model_aliases: wire.dependency_model_aliases.unwrap_or_default(),
                    ..Default::default()
                },
                records_diagnostics: vec![v2_lock_dropped_warning(layout, path)],
                ..Default::default()
            })
        }
        _ if version > i64::from(RECORDS_VERSION) => Err(LockError::Newer {
            path: path.display().to_string(),
            version,
            newest: match kind {
                LockKind::Shared => VERSIONS_VERSION,
                LockKind::Machine { .. } | LockKind::User => RECORDS_VERSION,
            },
        }),
        _ => Err(LockError::Corrupt {
            message: format!(
                "{} uses unsupported lock version {version}; remove it and run `{}`",
                path.display(),
                layout.cmd("sync")
            ),
        }),
    }
}

impl LockFileRead {
    fn from_wire(wire: LockFileWire, path: &Path, kind: LockKind) -> Self {
        let (config_entries, orphaned) = split_unrecorded(wire.config_entries);
        let provided_entries = match wire.provided_entries {
            Some(entries) => entries,
            // Mars 0.38.0 wrote `machine.lock` with provided content only and without the list.
            None if matches!(kind, LockKind::Machine { .. }) => config_entries
                .iter()
                .flat_map(|(target, records)| {
                    records.keys().map(|key| (target.clone(), key.clone()))
                })
                .collect(),
            None => Default::default(),
        }
        .into_iter()
        .filter(|(_, key)| can_be_provided(key))
        .collect();
        let mut dependencies = wire.dependencies;
        // The file's items say whether it names the project's own package; see `lock_file_text`.
        dependencies.shift_remove(&own_package());
        let (layers, dependencies) = dependencies
            .into_iter()
            .partition(|(name, _)| crate::layer::is_machine_local(name.as_ref()));
        LockFileRead {
            dependencies,
            aliases_recorded: wire.dependency_model_aliases.is_some(),
            records: InstalledRecords {
                layers,
                stand_ins: wire.stand_ins,
                items: wire.items,
                config_entries,
                dependency_model_aliases: wire.dependency_model_aliases.unwrap_or_default(),
                provided_entries,
                yielded: wire.yielded,
                primary: wire.primary,
                created_files: match kind {
                    LockKind::Shared => CreatedFiles::new(),
                    LockKind::Machine { .. } | LockKind::User => wire.created_files,
                },
            },
            complete: wire.complete && matches!(kind, LockKind::Machine { .. }),
            versions_only: false,
            diagnostics: Vec::new(),
            records_diagnostics: orphaned_entries_warning(path, &orphaned)
                .into_iter()
                .collect(),
        }
    }
}

type ConfigEntries = BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>;

/// Config-entry records with their `emitted_json`; the records without one are
/// returned apart, as `(target, key)`.
///
/// Mars 0.23 and earlier recorded MCP servers by name alone. Without the entry's
/// content mars cannot tell its own write from the user's edit, so it drops the record
/// rather than remove anything by name.
fn split_unrecorded(
    wire: BTreeMap<String, BTreeMap<String, ConfigEntryRecordWire>>,
) -> (ConfigEntries, Vec<(String, String)>) {
    let mut kept = ConfigEntries::new();
    let mut dropped = Vec::new();
    for (target, records) in wire {
        let target_kept = kept.entry(target.clone()).or_default();
        for (key, record) in records {
            match record.emitted_json {
                Some(emitted_json) => {
                    target_kept.insert(key, ConfigEntryRecord { emitted_json });
                }
                None => dropped.push((target.clone(), key)),
            }
        }
    }
    kept.retain(|_, records| !records.is_empty());
    (kept, dropped)
}

fn lock_warning(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        level: crate::diagnostic::DiagnosticLevel::Warning,
        code: code.into(),
        message: message.into(),
        context: None,
        category: None,
    }
}

fn orphaned_entries_warning(path: &Path, orphaned: &[(String, String)]) -> Option<Diagnostic> {
    if orphaned.is_empty() {
        return None;
    }
    let list = orphaned
        .iter()
        .map(|(target, key)| format!("`{key}` in `{target}`"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(lock_warning(
        "lock-config-entries-dropped",
        format!(
            "{} holds config entries written by mars 0.23 or earlier that this mars cannot recognize: {list}. \
             Mars forgot them and removed nothing. If one is unwanted, delete it by hand from the target's MCP or hook \
             config file (older mars wrote MCP servers to `.claude/.mcp.json`, `.codex/codex_mcp.json` and `.cursor/mcp.json`, \
             hooks to `.codex/codex_hooks.json` and `.opencode/opencode.json`); mars 0.24 would have cleaned them up",
            path.display()
        ),
    ))
}

fn v2_lock_dropped_warning(layout: &Layout, path: &Path) -> Diagnostic {
    lock_warning(
        "lock-v2-dropped",
        format!(
            "{} is version 2, written by mars 0.11 or earlier. This mars kept its dependency versions \
             but forgot which files and config entries it installed, and removed nothing. Installed files now \
             count as local content: sync keeps them with a warning, and `{}` adopts them, \
             overwriting any local edits at those paths. Files of items no longer wanted, and MCP or hook \
             entries in target config files, stay behind; delete them by hand. Syncing once with any mars \
             from 0.12 to 0.24 first would have migrated the lock",
            path.display(),
            layout.cmd("sync --force")
        ),
    )
}

/// Callers inspecting write intent must also validate the path ancestors.
pub(crate) fn regular_output_checksum(path: &Path) -> Option<String> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        return None;
    }
    if file_type.is_file() {
        return std::fs::read(path)
            .ok()
            .map(|bytes| crate::hash::hash_bytes(&bytes));
    }
    if file_type.is_dir() {
        if !has_only_regular_file_entries(path) {
            return None;
        }
        return crate::hash::compute_dir_hash(path).ok();
    }
    None
}

fn has_only_regular_file_entries(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            return false;
        };
        let file_type = metadata.file_type();
        if file_type.is_dir() {
            if !has_only_regular_file_entries(&path) {
                return false;
            }
        } else if !file_type.is_file() {
            return false;
        }
    }
    true
}

/// What a write does to a project's `mars.lock`. The user level's one file always gets the whole
/// [`LockFile`].
#[derive(Debug, Clone)]
pub enum SharedLock {
    /// Nothing: the file is the project's, and this run has nothing to tell the others.
    Keep,
    /// The versions, alone.
    Versions,
    /// The versions, with these records.
    Records(Box<InstalledRecords>),
}

/// Saves the lock: `machine.lock` first, whole, and then `mars.lock`. A kill between the two
/// leaves every installed file owned, by the record this machine reads, and the next sync goes back
/// to the versions `mars.lock` still names.
pub fn write(layout: &Layout, lock: &LockFile, shared: &SharedLock) -> Result<(), MarsError> {
    for (path, text) in lock_files(layout, lock, shared)? {
        crate::fs::atomic_write_if_changed(&path, text.as_bytes())?;
    }
    Ok(())
}

/// The lock files whose content [`write`] would change.
pub(crate) fn changed_files(
    layout: &Layout,
    lock: &LockFile,
    shared: &SharedLock,
) -> Result<Vec<std::path::PathBuf>, MarsError> {
    Ok(lock_files(layout, lock, shared)?
        .into_iter()
        .filter(|(path, text)| !crate::fs::holds(path, text.as_bytes()))
        .map(|(path, _)| path)
        .collect())
}

/// Each lock file of the root and its text, in the order they are written.
fn lock_files(
    layout: &Layout,
    lock: &LockFile,
    shared: &SharedLock,
) -> Result<Vec<(std::path::PathBuf, String)>, MarsError> {
    let Some(machine_path) = layout.machine_lock() else {
        if !lock.installed.layers.is_empty() {
            return Err(MarsError::Internal(
                "the user level has a machine-local record, which it has no file for".to_string(),
            ));
        }
        let text = lock_file_text(&lock.versions, &lock.installed, LockKind::User)?;
        return Ok(vec![(layout.lock(), text)]);
    };
    let machine = LockKind::Machine {
        versions_only: !matches!(shared, SharedLock::Records(_)),
    };
    let mut files = vec![(
        machine_path,
        lock_file_text(&lock.installed.layers, &lock.installed, machine)?,
    )];
    match shared {
        SharedLock::Keep => {}
        SharedLock::Versions => files.push((layout.lock(), versions_text(&lock.versions)?)),
        SharedLock::Records(records) => files.push((
            layout.lock(),
            lock_file_text(&lock.versions, records, LockKind::Shared)?,
        )),
    }
    Ok(files)
}

fn versions_text(versions: &Versions) -> Result<String, MarsError> {
    let mut dependencies = versions.clone();
    dependencies.sort_keys();
    to_toml(&VersionsFile {
        version: VERSIONS_VERSION,
        dependencies,
    })
}

fn to_toml(file: &impl Serialize) -> Result<String, MarsError> {
    toml::to_string_pretty(file).map_err(|e| {
        LockError::Corrupt {
            message: format!("failed to serialize lock file: {e}"),
        }
        .into()
    })
}

/// The file as written. Only `machine.lock` names `complete` and `provided_entries`. An older Mars
/// writes a fixed set of fields, so when it rewrites the file it drops `complete`, and that is how
/// this Mars learns that the record may no longer be whole. `provided_entries` is written even
/// empty: a machine file without it is one Mars 0.38.0 wrote, where every config entry is provided.
#[derive(Serialize)]
struct LockFileOut<'a> {
    version: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    complete: bool,
    dependencies: &'a IndexMap<SourceName, LockedDependency>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    stand_ins: &'a IndexMap<SourceName, LockedDependency>,
    items: &'a IndexMap<String, LockedItemV2>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    config_entries: &'a BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    dependency_model_aliases: &'a IndexMap<String, ModelAlias>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provided_entries: Option<&'a std::collections::BTreeSet<(String, String)>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    yielded: &'a [YieldedRecord],
    #[serde(skip_serializing_if = "Option::is_none")]
    primary: Option<&'a PrimaryRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_files: Option<&'a CreatedFiles>,
}

/// `machine.lock` holds the rows of the machine-local layers and no other: an older Mars reads
/// both files together, and a shared row there would undo a pulled upgrade.
fn lock_file_text(
    dependencies: &IndexMap<SourceName, LockedDependency>,
    records: &InstalledRecords,
    kind: LockKind,
) -> Result<String, MarsError> {
    let machine = matches!(kind, LockKind::Machine { .. });
    let mut dependencies = dependencies.clone();
    if !machine {
        record_own_package(&records.items, &mut dependencies);
    }
    dependencies.sort_keys();
    let mut normalized = records.clone();
    normalized.stand_ins.sort_keys();
    normalized.items.sort_keys();
    normalized.dependency_model_aliases.sort_keys();
    normalized.yielded.sort_by(|a, b| {
        (a.kind.to_string(), &a.target, &a.name, &a.source).cmp(&(
            b.kind.to_string(),
            &b.target,
            &b.name,
            &b.source,
        ))
    });
    normalized.yielded.dedup();
    for item in normalized.items.values_mut() {
        item.outputs.sort_by(|a, b| {
            a.target_root
                .cmp(&b.target_root)
                .then_with(|| a.dest_path.as_str().cmp(b.dest_path.as_str()))
        });
    }

    to_toml(&LockFileOut {
        version: RECORDS_VERSION,
        complete: machine,
        dependencies: &dependencies,
        stand_ins: &normalized.stand_ins,
        items: &normalized.items,
        config_entries: &normalized.config_entries,
        dependency_model_aliases: &normalized.dependency_model_aliases,
        provided_entries: machine.then_some(&normalized.provided_entries),
        yielded: &normalized.yielded,
        primary: normalized.primary.as_ref(),
        created_files: (kind != LockKind::Shared && !normalized.created_files.is_empty())
            .then_some(&normalized.created_files),
    })
}

/// The row of each package in `graph`, as this machine reads it: a path package at its own path.
pub(crate) fn dependency_rows(
    graph: &crate::resolve::ResolvedGraph,
    hosts: &BTreeMap<String, crate::provided::HostRecord>,
) -> IndexMap<SourceName, LockedDependency> {
    graph
        .nodes
        .iter()
        .map(|(name, node)| {
            let mut locked = to_locked_source(node);
            if crate::layer::is_host(name.as_ref()) {
                // A host's path dependency has no version of its own: the lock records the host's
                // version and what it is installed without.
                if let Some(host) = hosts.get(&crate::layer::source_label(name.as_ref())) {
                    locked.version = Some(host.version.clone());
                    locked.exclude = host.exclude.clone();
                }
            }
            (name.clone(), locked)
        })
        .collect()
}

/// What is installed here after `applied`.
pub(crate) fn build(
    graph: &crate::resolve::ResolvedGraph,
    applied: &crate::sync::apply::ApplyResult,
    old_lock: &InstalledRecords,
    config_entries: BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    provided_entries: std::collections::BTreeSet<(String, String)>,
    hosts: &BTreeMap<String, crate::provided::HostRecord>,
) -> Result<InstalledRecords, MarsError> {
    use crate::sync::apply::ActionTaken;

    let mut layers = dependency_rows(graph, hosts);
    layers.retain(|name, _| crate::layer::is_machine_local(name.as_ref()));
    let mut items: IndexMap<String, LockedItemV2> = IndexMap::new();
    let old_lock_index = LockIndex::new(old_lock);

    for outcome in &applied.outcomes {
        match outcome.action {
            ActionTaken::Installed | ActionTaken::Updated => {
                let installed =
                    outcome
                        .installed_checksum
                        .as_ref()
                        .ok_or_else(|| LockError::Corrupt {
                            message: format!(
                                "missing checksum for write-producing action on {}",
                                outcome.dest_path
                            ),
                        })?;
                if checksum_is_empty(installed) {
                    return Err(LockError::Corrupt {
                        message: format!("empty installed_checksum for {}", outcome.dest_path),
                    }
                    .into());
                }

                let source =
                    outcome
                        .source_checksum
                        .as_ref()
                        .ok_or_else(|| LockError::Corrupt {
                            message: format!(
                                "missing source checksum for write-producing action on {}",
                                outcome.dest_path
                            ),
                        })?;
                if checksum_is_empty(source) {
                    return Err(LockError::Corrupt {
                        message: format!("empty source_checksum for {}", outcome.dest_path),
                    }
                    .into());
                }
            }
            ActionTaken::Removed
            | ActionTaken::Skipped
            | ActionTaken::Repaired
            | ActionTaken::Kept => {}
        }
    }

    for outcome in &applied.outcomes {
        match &outcome.action {
            ActionTaken::Removed => {}
            ActionTaken::Skipped | ActionTaken::Repaired | ActionTaken::Kept => {
                // None of these writes bytes; retain the existing ownership and provenance.
                let item_key = item_key(&outcome.item_id);
                if let Some(old_item) = old_lock.items.get(&item_key) {
                    items.insert(item_key, old_item.clone());
                } else if let Some((_, old_item, old_output)) =
                    old_lock_index.item_for_output(CANONICAL_TARGET_ROOT, &outcome.dest_path)
                {
                    let key = format!(
                        "{}/{}",
                        old_item.kind,
                        outcome.dest_path.item_name(old_item.kind)
                    );
                    items.entry(key).or_insert_with(|| LockedItemV2 {
                        source: old_item.source.clone(),
                        kind: old_item.kind,
                        version: old_item.version.clone(),
                        source_checksum: old_item.source_checksum.clone(),
                        source_path: old_item.source_path.clone(),
                        append_instructions: old_item.append_instructions.clone(),
                        outputs: outputs_with_carried_non_canonical(
                            Some(old_item),
                            OutputRecord::installed(
                                CANONICAL_TARGET_ROOT.to_string(),
                                old_output.dest_path.clone(),
                                old_output
                                    .installed_checksum()
                                    .expect("canonical output is installed")
                                    .clone(),
                            ),
                        ),
                    });
                }
            }
            ActionTaken::Installed | ActionTaken::Updated => {
                let dest_path = outcome.dest_path.clone();
                if dest_path.as_str().is_empty() {
                    continue;
                }

                let source_name = if outcome.source_name.as_ref().is_empty() {
                    None
                } else {
                    Some(outcome.source_name.clone())
                };

                let version = source_name.as_ref().and_then(|sn| {
                    graph
                        .nodes
                        .get(sn)
                        .and_then(|n| n.resolved_ref.version_tag.clone())
                });

                let source_checksum = outcome
                    .source_checksum
                    .clone()
                    .expect("validated above: source_checksum exists for write actions");
                let installed_checksum = outcome
                    .installed_checksum
                    .clone()
                    .expect("validated above: installed_checksum exists for write actions");

                let key = item_key(&outcome.item_id);
                let old_item = old_lock.items.get(&key).or_else(|| {
                    old_lock_index
                        .item_for_output(CANONICAL_TARGET_ROOT, &outcome.dest_path)
                        .map(|(_, old_item, _)| old_item)
                });
                let outputs = outputs_with_carried_non_canonical(
                    old_item,
                    OutputRecord::installed(
                        CANONICAL_TARGET_ROOT.to_string(),
                        dest_path,
                        installed_checksum,
                    ),
                );
                items.insert(
                    key,
                    LockedItemV2 {
                        source: source_name.unwrap_or_else(|| SourceName::from("")),
                        kind: outcome.item_id.kind,
                        version,
                        source_checksum,
                        source_path: None,
                        append_instructions: None,
                        outputs,
                    },
                );
            }
        }
    }

    remove_applied_canonical_outputs(&mut items, &applied.outcomes);

    for item in items.values() {
        if checksum_is_empty(&item.source_checksum) {
            let dest = item
                .outputs
                .first()
                .map(|o| o.dest_path.to_string())
                .unwrap_or_default();
            return Err(LockError::Corrupt {
                message: format!("empty source_checksum for {dest}"),
            }
            .into());
        }
        for output in &item.outputs {
            if output.installed_checksum().is_some_and(checksum_is_empty) {
                return Err(LockError::Corrupt {
                    message: format!("empty installed_checksum for {}", output.dest_path),
                }
                .into());
            }
        }
    }

    items.sort_keys();

    Ok(InstalledRecords {
        layers,
        items,
        config_entries,
        provided_entries,
        ..Default::default()
    })
}

fn own_package() -> SourceName {
    SourceOrigin::LocalPackage.to_string().into()
}

/// A lock whose items come from the project's own package names that package as `_self`.
fn record_own_package(
    items: &IndexMap<String, LockedItemV2>,
    dependencies: &mut IndexMap<SourceName, LockedDependency>,
) {
    let own_package = own_package();
    if items.values().any(|item| item.source == own_package) {
        dependencies.insert(
            own_package,
            LockedDependency {
                url: None,
                path: Some(".".into()),
                subpath: None,
                version: None,
                commit: None,
                plugin: None,
                content: None,
                exclude: Vec::new(),
            },
        );
    }
}

fn outputs_with_carried_non_canonical(
    old_item: Option<&LockedItemV2>,
    canonical_output: OutputRecord,
) -> Vec<OutputRecord> {
    let mut outputs = vec![canonical_output];
    if let Some(old_item) = old_item {
        for old_output in &old_item.outputs {
            if old_output.target_root != CANONICAL_TARGET_ROOT {
                outputs.push(old_output.clone());
            }
        }
    }
    outputs
}

/// Lock view for native emission after `mars link` target sync.
///
/// The persisted lock already reflects canonical items; only target-sync outputs
/// from the link pass need to be layered on for ownership checks.
pub fn ownership_lock_after_target_sync(
    old_lock: &InstalledRecords,
    target_outcomes: &[crate::target_sync::TargetSyncOutcome],
) -> InstalledRecords {
    let mut lock = old_lock.clone();
    apply_target_sync_outputs(&mut lock, target_outcomes);
    lock
}

/// Merge current apply outcomes into a lock view for ownership checks.
///
/// Write actions upsert canonical `.mars` outputs; skipped/kept entries carry
/// forward from `old_lock`. Confirmed removals then drop only the affected paths,
/// never other canonical/native outputs belonging to the same logical item.
pub fn apply_apply_outcomes_to_lock(
    lock: &mut InstalledRecords,
    old_lock: &InstalledRecords,
    outcomes: &[crate::sync::apply::ActionOutcome],
) {
    use crate::sync::apply::ActionTaken;

    let old_lock_index = LockIndex::new(old_lock);
    for outcome in outcomes {
        match outcome.action {
            ActionTaken::Removed => {}
            ActionTaken::Skipped | ActionTaken::Repaired => {
                let key = item_key(&outcome.item_id);
                if lock.items.contains_key(&key) {
                    continue;
                }
                if let Some(old_item) = old_lock.items.get(&key) {
                    lock.items.insert(key, old_item.clone());
                } else if let Some(flat) =
                    old_lock_index.find_output(CANONICAL_TARGET_ROOT, &outcome.dest_path)
                {
                    let key = format!("{}/{}", flat.kind, outcome.dest_path.item_name(flat.kind));
                    lock.items.entry(key).or_insert_with(|| LockedItemV2 {
                        source: flat.source,
                        kind: flat.kind,
                        version: flat.version,
                        source_checksum: flat.source_checksum,
                        source_path: None,
                        append_instructions: None,
                        outputs: vec![OutputRecord::installed(
                            CANONICAL_TARGET_ROOT.to_string(),
                            flat.dest_path,
                            flat.installed_checksum,
                        )],
                    });
                }
            }
            ActionTaken::Kept => {
                let key = item_key(&outcome.item_id);
                if let Some(old_item) = old_lock.items.get(&key) {
                    lock.items.insert(key, old_item.clone());
                } else if let Some(flat) =
                    old_lock_index.find_output(CANONICAL_TARGET_ROOT, &outcome.dest_path)
                {
                    let key = format!("{}/{}", flat.kind, outcome.dest_path.item_name(flat.kind));
                    lock.items.entry(key).or_insert_with(|| LockedItemV2 {
                        source: flat.source,
                        kind: flat.kind,
                        version: flat.version,
                        source_checksum: flat.source_checksum,
                        source_path: None,
                        append_instructions: None,
                        outputs: vec![OutputRecord::installed(
                            CANONICAL_TARGET_ROOT.to_string(),
                            flat.dest_path,
                            flat.installed_checksum,
                        )],
                    });
                }
            }
            ActionTaken::Installed | ActionTaken::Updated => {
                if outcome.dest_path.as_str().is_empty() {
                    continue;
                }
                let Some(source_checksum) = outcome
                    .source_checksum
                    .as_ref()
                    .filter(|checksum| !checksum_is_empty(checksum))
                else {
                    continue;
                };
                let Some(installed_checksum) = outcome
                    .installed_checksum
                    .as_ref()
                    .filter(|checksum| !checksum_is_empty(checksum))
                else {
                    continue;
                };

                let source_name = if outcome.source_name.as_ref().is_empty() {
                    SourceName::from("")
                } else {
                    outcome.source_name.clone()
                };

                let key = item_key(&outcome.item_id);
                let old_entry = old_lock
                    .items
                    .get(&key)
                    .map(|old_item| (key.as_str(), old_item))
                    .or_else(|| {
                        old_lock_index
                            .item_for_output(CANONICAL_TARGET_ROOT, &outcome.dest_path)
                            .map(|(old_key, old_item, _)| (old_key, old_item))
                    });
                let old_key = old_entry.map(|(old_key, _)| old_key.to_string());
                let outputs = outputs_with_carried_non_canonical(
                    old_entry.map(|(_, old_item)| old_item),
                    OutputRecord::installed(
                        CANONICAL_TARGET_ROOT.to_string(),
                        outcome.dest_path.clone(),
                        installed_checksum.clone(),
                    ),
                );
                if let Some(old_key) = old_key
                    && old_key != key
                {
                    lock.items.shift_remove(&old_key);
                }
                lock.items.insert(
                    key,
                    LockedItemV2 {
                        source: source_name,
                        kind: outcome.item_id.kind,
                        version: None,
                        source_checksum: source_checksum.clone(),
                        source_path: None,
                        append_instructions: None,
                        outputs,
                    },
                );
            }
        }
    }
    remove_applied_canonical_outputs(&mut lock.items, outcomes);
}

/// Both ownership reducers apply physical removals after carry-forward/upserts.
/// Otherwise an obsolete path can erase a surviving logical item, or a later
/// Skip/Keep can resurrect ownership of an already removed path.
fn remove_applied_canonical_outputs(
    items: &mut IndexMap<String, LockedItemV2>,
    outcomes: &[crate::sync::apply::ActionOutcome],
) {
    for outcome in outcomes {
        if matches!(outcome.action, crate::sync::apply::ActionTaken::Removed) {
            remove_target_output(items, CANONICAL_TARGET_ROOT, outcome.dest_path.as_str());
        }
    }
    items.retain(|_, item| !item.outputs.is_empty());
}

pub fn apply_target_sync_outputs(
    lock: &mut InstalledRecords,
    target_outcomes: &[crate::target_sync::TargetSyncOutcome],
) {
    for outcome in target_outcomes {
        for dest_path in &outcome.removed_dest_paths {
            remove_target_output(&mut lock.items, &outcome.target, dest_path);
        }
        for synced in &outcome.synced_outputs {
            upsert_target_output(
                lock,
                &outcome.target,
                &synced.dest_path,
                &synced.installed_checksum,
            );
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledNativeOutput {
    pub owner_canonical_dest_path: String,
    pub target_root: String,
    pub dest_path: String,
    pub installed_checksum: ContentHash,
}

/// What writing a native agent file did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOutputChange {
    Added,
    Updated,
}

pub fn apply_removed_native_outputs<'a>(
    lock: &mut InstalledRecords,
    records: impl IntoIterator<Item = &'a (String, String)>,
) {
    for (target_root, dest_path) in records {
        remove_target_output(&mut lock.items, target_root, dest_path);
    }
}

pub fn apply_compiled_native_outputs(
    lock: &mut InstalledRecords,
    records: &[CompiledNativeOutput],
) -> Result<(), LockError> {
    for record in records {
        if !upsert_native_output_on_owner(
            lock,
            &record.owner_canonical_dest_path,
            &record.target_root,
            &record.dest_path,
            &record.installed_checksum,
        ) {
            return Err(LockError::Corrupt {
                message: format!(
                    "native output `{}/{}` has no canonical owner `{}`",
                    record.target_root, record.dest_path, record.owner_canonical_dest_path
                ),
            });
        }
    }
    Ok(())
}

/// Preserve unresolved noncanonical removal authority as a retry tombstone.
///
/// A rebuilt lock omits canonical items removed from the source graph. Their
/// linked-target artifacts can outlive that removal when filesystem deletion
/// fails, so the unresolved linked outputs must remain owned until removal
/// succeeds.
pub fn retain_unremoved_noncanonical_outputs(
    lock: &mut InstalledRecords,
    old_lock: &InstalledRecords,
    removed: &[(String, String)],
) {
    for (old_key, old_item) in &old_lock.items {
        let unresolved: Vec<_> = old_item
            .outputs
            .iter()
            .filter(|output| output.target_root != CANONICAL_TARGET_ROOT)
            .filter(|output| {
                !removed.iter().any(|(target_root, dest_path)| {
                    output.target_root == *target_root
                        && crate::target::dest_paths_equivalent(
                            output.dest_path.as_str(),
                            dest_path,
                        )
                })
            })
            .filter(|output| !lock.contains_output(&output.target_root, output.dest_path.as_str()))
            .map(|output| {
                OutputRecord::pending_deletion(output.target_root.clone(), output.dest_path.clone())
            })
            .collect();
        if unresolved.is_empty() {
            continue;
        }

        let item = lock
            .items
            .entry(old_key.clone())
            .or_insert_with(|| LockedItemV2 {
                source: old_item.source.clone(),
                kind: old_item.kind,
                version: old_item.version.clone(),
                source_checksum: old_item.source_checksum.clone(),
                source_path: old_item.source_path.clone(),
                append_instructions: None,
                // A retry tombstone may carry only unresolved noncanonical outputs.
                // It must never resurrect an old canonical output: only the current
                // apply pass can grant canonical ownership and deletion authority.
                outputs: Vec::new(),
            });
        item.outputs.extend(unresolved);
        item.outputs.sort_by(|a, b| {
            a.target_root
                .cmp(&b.target_root)
                .then_with(|| a.dest_path.as_str().cmp(b.dest_path.as_str()))
        });
        item.outputs.dedup_by(|a, b| {
            a.target_root == b.target_root
                && crate::target::dest_paths_equivalent(a.dest_path.as_str(), b.dest_path.as_str())
        });
    }
}

fn upsert_target_output(
    lock: &mut InstalledRecords,
    target_root: &str,
    dest_path: &str,
    installed_checksum: &ContentHash,
) {
    let dest = DestPath::from(dest_path);
    for item in lock.items.values_mut() {
        let scoped_owner =
            crate::sync::package_dir::PackageDir::from_native(item.kind, target_root, dest_path)
                .map(|dir| dir.canonical());
        let owns_output = if let Some(owner) = scoped_owner.as_ref() {
            item.outputs.iter().any(|output| {
                output.target_root == CANONICAL_TARGET_ROOT
                    && crate::target::dest_paths_equivalent(
                        output.dest_path.as_str(),
                        owner.as_str(),
                    )
            })
        } else {
            item.outputs.iter().any(|output| {
                (output.target_root == target_root || output.target_root == CANONICAL_TARGET_ROOT)
                    && crate::target::dest_paths_equivalent(output.dest_path.as_str(), dest_path)
            })
        };
        if !owns_output {
            continue;
        }

        if let Some(output) = item.outputs.iter_mut().find(|output| {
            output.target_root == target_root
                && crate::target::dest_paths_equivalent(output.dest_path.as_str(), dest_path)
        }) {
            output.mark_installed(installed_checksum.clone());
            return;
        }

        item.outputs.push(OutputRecord::installed(
            target_root.to_string(),
            dest,
            installed_checksum.clone(),
        ));
        return;
    }
}

/// Record the output on the item that owns `owner_canonical_dest_path`, and on no other: a path
/// has one owner, and it changes when two agents trade names.
fn upsert_native_output_on_owner(
    lock: &mut InstalledRecords,
    owner_canonical_dest_path: &str,
    target_root: &str,
    native_dest_path: &str,
    installed_checksum: &ContentHash,
) -> bool {
    let Some(owner) = lock.items.values().position(|item| {
        item.outputs.iter().any(|output| {
            output.target_root == CANONICAL_TARGET_ROOT
                && crate::target::dest_paths_equivalent(
                    output.dest_path.as_str(),
                    owner_canonical_dest_path,
                )
        })
    }) else {
        return false;
    };
    let owner = lock.items.get_index(owner).expect("found above").0.clone();
    remove_target_output(&mut lock.items, target_root, native_dest_path);
    // The canonical output keeps the owner in the lock.
    lock.items[&owner].outputs.push(OutputRecord::installed(
        target_root.to_string(),
        DestPath::from(native_dest_path),
        installed_checksum.clone(),
    ));
    true
}

fn remove_target_output(
    items: &mut IndexMap<String, LockedItemV2>,
    target_root: &str,
    dest_path: &str,
) {
    items.retain(|_, item| {
        let before = item.outputs.len();
        item.outputs.retain(|output| {
            !(output.target_root == target_root
                && crate::target::dest_paths_equivalent(output.dest_path.as_str(), dest_path))
        });
        // An item whose last output this removed is gone; a no-output hook record never had one.
        before == item.outputs.len() || !item.outputs.is_empty()
    });
}

fn checksum_is_empty(checksum: &ContentHash) -> bool {
    checksum.as_ref().trim().is_empty()
}

fn to_locked_source(node: &crate::resolve::ResolvedNode) -> LockedDependency {
    mars_schema::resolve::locked_dependency(
        &(&node.source_id).into(),
        node.resolved_ref.version_tag.as_deref(),
        node.resolved_ref.commit.as_ref().map(AsRef::as_ref),
        node.rooted_ref.plugin.as_ref(),
    )
}

/// The lock key of a hook on a managed target that takes none of it (`hook/guard@codex`, as
/// the item of a copy that is installed there would be). It has no outputs.
pub fn unplaced_hook_key(name: &str, target: &str) -> String {
    format!(
        "{}/{name}@{}",
        ItemKind::Hook,
        target.trim_start_matches('.')
    )
}

impl InstalledRecords {
    /// The last step of a sync's lock. An item is gone when it is no longer resolved, and one
    /// that has no output left is not resolved, except a hook on a target that takes none of it:
    /// it has nothing to write there, and its record (`unplaced`, by item key) is what makes a
    /// change to the hook, or a new target, news.
    ///
    /// `link` and `unlink` do not call this. They add or remove one target's outputs, and an item
    /// they empty is dropped as its last output goes; only a sync can say which hook records stay.
    pub(crate) fn finish(&mut self, unplaced: IndexMap<String, LockedItemV2>) {
        self.items.retain(|_, item| !item.outputs.is_empty());
        self.items.extend(unplaced);
        self.items.sort_keys();
    }
}

/// A record of the lock that something a sync reports concerns. A loss is news when this sync
/// is the one that made its record new or different: `DiagnosticCollector::settle` asks once,
/// with the lock the sync read and the lock it wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordRef {
    /// Any item of this source.
    Source(String),
    /// One item, by lock key.
    Item(String),
    /// One output of a target.
    Output {
        target_root: String,
        dest_path: String,
    },
    /// One native config entry of a target, by lock record key.
    Entry { target_root: String, key: String },
    /// A dependency's own record, by name.
    Dependency(String),
    /// What a sync left out for the project's sake, by kind, target, name and source: news when
    /// it is newly left out or for a new reason.
    Yielded {
        kind: ItemKind,
        target: String,
        name: String,
        source: String,
    },
}

impl RecordRef {
    pub(crate) fn output(target_root: &str, dest_path: &str) -> Self {
        Self::Output {
            target_root: target_root.to_owned(),
            dest_path: dest_path.to_owned(),
        }
    }

    /// Whether `new` holds this record and `old` held it differently or not at all. A record
    /// the sync removed is not news.
    pub(crate) fn is_news(&self, old_lock: &LockFile, new_lock: &LockFile) -> bool {
        fn content(item: &LockedItemV2) -> (&SourceName, &ContentHash) {
            (&item.source, &item.source_checksum)
        }
        let (old, new) = (&old_lock.installed, &new_lock.installed);
        match self {
            Self::Source(source) => new
                .items
                .iter()
                .filter(|(_, item)| item.source.as_ref() == source)
                .any(|(key, item)| old.items.get(key).map(content) != Some(content(item))),
            Self::Item(key) => new
                .items
                .get(key)
                .is_some_and(|item| old.items.get(key).map(content) != Some(content(item))),
            Self::Output {
                target_root,
                dest_path,
            } => {
                let now = new.installed_checksum_for_output(target_root, dest_path);
                now.is_some() && now != old.installed_checksum_for_output(target_root, dest_path)
            }
            Self::Entry { target_root, key } => {
                fn record<'a>(
                    lock: &'a InstalledRecords,
                    target_root: &str,
                    key: &str,
                ) -> Option<&'a ConfigEntryRecord> {
                    lock.config_entries.get(target_root)?.get(key)
                }
                let now = record(new, target_root, key);
                now.is_some() && now != record(old, target_root, key)
            }
            Self::Dependency(name) => new_lock
                .dependency(name)
                .is_some_and(|now| old_lock.dependency(name) != Some(now)),
            Self::Yielded {
                kind,
                target,
                name,
                source,
            } => {
                let find = |lock: &'_ InstalledRecords| {
                    lock.yielded
                        .iter()
                        .find(|record| {
                            record.kind == *kind
                                && record.target == *target
                                && record.name == *name
                                && record.source.as_str() == source
                        })
                        .cloned()
                };
                let now = find(new);
                now.is_some() && now != find(old)
            }
        }
    }
}

pub fn item_key(id: &ItemId) -> String {
    format!("{}/{}", id.kind, id.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::resolve::{ResolvedGraph, ResolvedNode};
    use crate::source::ResolvedRef;
    use crate::sync::apply::{ActionOutcome, ActionTaken, ApplyResult};
    use crate::types::{SourceId, SourceUrl};
    use mars_schema::names::ItemName;
    use tempfile::TempDir;

    fn sample_lock() -> InstalledRecords {
        let mut items = IndexMap::new();
        items.insert(
            "agent/coder".to_string(),
            LockedItemV2 {
                source: "base".into(),
                kind: ItemKind::Agent,
                version: Some("v1.0.0".into()),
                source_checksum: "sha256:aaa".into(),
                source_path: None,
                append_instructions: None,
                outputs: vec![OutputRecord::installed(
                    ".mars".to_string(),
                    "agents/coder.md".into(),
                    "sha256:bbb".into(),
                )],
            },
        );
        items.insert(
            "skill/review".to_string(),
            LockedItemV2 {
                source: "base".into(),
                kind: ItemKind::Skill,
                version: Some("v1.0.0".into()),
                source_checksum: "sha256:ccc".into(),
                source_path: None,
                append_instructions: None,
                outputs: vec![OutputRecord::installed(
                    ".mars".to_string(),
                    "skills/review".into(),
                    "sha256:ddd".into(),
                )],
            },
        );

        InstalledRecords {
            items,
            ..Default::default()
        }
    }

    #[test]
    fn a_machine_file_from_mars_0_38_holds_provided_entries_only() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join(".mars")).unwrap();
        let old = "version = 3\n[config_entries.\".agy\".\"mcp:srv\"]\nemitted_json = '{}'\n";
        std::fs::write(
            crate::layout::Layout::project(dir.path())
                .machine_lock()
                .unwrap(),
            old,
        )
        .unwrap();
        let lock = load(&crate::layout::Layout::project(dir.path())).unwrap();
        assert!(
            lock.installed
                .provided_entries
                .contains(&(".agy".into(), "mcp:srv".into()))
        );

        // Written again with no provided entry, the file says so, so the next load does not
        // take a local-only target's entries for provided ones.
        let mut lock = lock;
        lock.installed.provided_entries.clear();
        write(
            &crate::layout::Layout::project(dir.path()),
            &lock,
            &SharedLock::Records(Default::default()),
        )
        .unwrap();
        assert!(
            load(&crate::layout::Layout::project(dir.path()))
                .unwrap()
                .installed
                .provided_entries
                .is_empty()
        );
        let committed = std::fs::read_to_string(dir.path().join(LOCK_FILE)).unwrap();
        assert!(!committed.contains("provided_entries") && !committed.contains(".agy"));
    }

    #[test]
    fn a_kill_between_the_two_lock_writes_leaves_every_record_owned() {
        let dir = TempDir::new().unwrap();
        let layout = crate::layout::Layout::project(dir.path());
        let shared = sample_lock();
        let mut installed = shared.clone();
        installed.items.insert(
            "skill/probe__meridian".to_string(),
            LockedItemV2 {
                source: "_provided-meridian".into(),
                kind: ItemKind::Skill,
                version: None,
                source_checksum: "sha256:eee".into(),
                source_path: None,
                append_instructions: None,
                outputs: vec![OutputRecord::installed(
                    ".agy".to_string(),
                    "skills/probe__meridian".into(),
                    "sha256:eee".into(),
                )],
            },
        );
        let lock = LockFile {
            installed,
            ..Default::default()
        };
        // `mars.lock` cannot be written: `machine.lock`, saved first, already is.
        std::fs::create_dir(layout.lock()).unwrap();
        write(
            &layout,
            &lock,
            &SharedLock::Records(Box::new(shared.clone())),
        )
        .unwrap_err();
        std::fs::remove_dir(layout.lock()).unwrap();
        assert_eq!(load(&layout).unwrap().installed, lock.installed);

        write(
            &layout,
            &lock,
            &SharedLock::Records(Box::new(shared.clone())),
        )
        .unwrap();
        let committed = std::fs::read_to_string(layout.lock()).unwrap();
        assert!(committed.contains("agent/coder") && !committed.contains("probe__meridian"));
        assert_eq!(load(&layout).unwrap(), lock);
    }

    #[cfg(unix)]
    #[test]
    fn directory_output_with_nested_dangling_symlink_has_no_checksum() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new().unwrap();
        let output = dir.path().join("skill");
        std::fs::create_dir(&output).unwrap();
        std::fs::write(output.join("SKILL.md"), "# Skill").unwrap();
        symlink("missing.md", output.join("reference.md")).unwrap();

        assert_eq!(regular_output_checksum(&output), None);
    }

    #[cfg(unix)]
    #[test]
    fn directory_output_with_nested_directory_symlink_has_no_checksum() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new().unwrap();
        let output = dir.path().join("skill");
        let external = dir.path().join("external");
        std::fs::create_dir(&output).unwrap();
        std::fs::create_dir(&external).unwrap();
        std::fs::write(output.join("SKILL.md"), "# Skill").unwrap();
        std::fs::write(external.join("reference.md"), "# Reference").unwrap();
        symlink(&external, output.join("references")).unwrap();

        assert_eq!(regular_output_checksum(&output), None);
    }

    #[cfg(unix)]
    #[test]
    fn directory_output_with_nested_fifo_returns_without_opening_it() {
        let dir = TempDir::new().unwrap();
        let output = dir.path().join("skill");
        std::fs::create_dir(&output).unwrap();
        std::fs::write(output.join("SKILL.md"), "# Skill").unwrap();
        let status = std::process::Command::new("mkfifo")
            .arg(output.join("events"))
            .status()
            .unwrap();
        assert!(status.success());

        let started = std::time::Instant::now();
        assert_eq!(regular_output_checksum(&output), None);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "shape validation must not open and block on the FIFO"
        );
    }

    #[cfg(unix)]
    #[test]
    fn load_for_runtime_aliases_rejects_legacy_v2_without_dependency_alias_authority() {
        let toml_str = r#"
version = 3

[dependencies.base]
url = "https://github.com/org/base.git"
version = "v1.0.0"
commit = "abc123"

[items."agent/coder"]
source = "base"
kind = "agent"
source_checksum = "sha256:aaa"

[[items."agent/coder".outputs]]
target_root = ".mars"
dest_path = "agents/coder.md"
state = "installed"
installed_checksum = "sha256:bbb"
"#;
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("mars.lock"), toml_str).unwrap();

        let layout = crate::layout::Layout::project(dir.path());
        let err = load_for_runtime_aliases(&layout).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("missing `dependency_model_aliases`"));
        assert!(message.contains(&format!("run `{}`", layout.cmd("sync"))));
    }

    #[test]
    fn lock_index_target_scoped_lookup_distinguishes_same_dest_path() {
        let mut lock = sample_lock();
        lock.items
            .get_mut("agent/coder")
            .unwrap()
            .outputs
            .push(OutputRecord::installed(
                ".pi".to_string(),
                "agents/coder.md".into(),
                "sha256:pi".into(),
            ));

        let index = LockIndex::new(&lock);
        let dest = DestPath::from("agents/coder.md");

        let mars = index
            .find_output(".mars", &dest)
            .expect("expected canonical .mars output");
        let pi = index
            .find_output(".pi", &dest)
            .expect("expected .pi output");

        assert_eq!(mars.installed_checksum, "sha256:bbb");
        assert_eq!(pi.installed_checksum, "sha256:pi");
        assert!(index.contains_output(".mars", &dest));
        assert!(index.contains_output(".pi", &dest));
        assert!(!index.contains_output(".opencode", &dest));
    }

    #[test]
    fn output_dest_paths_for_target_filters_by_target_root() {
        let mut lock = sample_lock();
        lock.items
            .get_mut("agent/coder")
            .unwrap()
            .outputs
            .push(OutputRecord::installed(
                ".opencode".to_string(),
                "agents/coder.md".into(),
                "sha256:opencode".into(),
            ));

        let mars_paths = lock.output_dest_paths_for_target(".mars");
        assert!(mars_paths.contains("agents/coder.md"));
        assert!(mars_paths.contains("skills/review"));

        let opencode_paths = lock.output_dest_paths_for_target(".opencode");
        assert_eq!(opencode_paths.len(), 1);
        assert!(opencode_paths.contains("agents/coder.md"));
        assert!(lock.output_dest_paths_for_target(".claude").is_empty());
    }

    #[test]
    fn contains_output_matches_target_root_and_dest_path() {
        let mut lock = sample_lock();
        assert!(lock.contains_output(".mars", "agents/coder.md"));
        assert!(!lock.contains_output(".opencode", "agents/coder.md"));

        lock.items
            .get_mut("agent/coder")
            .unwrap()
            .outputs
            .push(OutputRecord::installed(
                ".opencode".to_string(),
                "agents/coder.md".into(),
                "sha256:opencode".into(),
            ));
        assert!(lock.contains_output(".opencode", "agents/coder.md"));
        assert!(!lock.contains_output(".opencode", "agents/missing.md"));
    }

    #[test]
    fn apply_compiled_native_outputs_upserts_codex_native_by_canonical_owner() {
        let mut lock = sample_lock();
        apply_compiled_native_outputs(
            &mut lock,
            &[CompiledNativeOutput {
                owner_canonical_dest_path: "agents/coder.md".to_string(),
                target_root: ".codex".to_string(),
                dest_path: "agents/coder.toml".to_string(),
                installed_checksum: "sha256:codex".into(),
            }],
        )
        .unwrap();
        assert!(lock.contains_output(".codex", "agents/coder.toml"));
        assert!(lock.contains_output(".mars", "agents/coder.md"));
    }

    #[test]
    fn build_updated_carries_non_canonical_outputs() {
        let mut old_lock = sample_lock();
        old_lock
            .items
            .get_mut("agent/coder")
            .unwrap()
            .outputs
            .push(OutputRecord::installed(
                ".claude".to_string(),
                "agents/coder.md".into(),
                "sha256:claude-old".into(),
            ));

        let graph = ResolvedGraph {
            nodes: IndexMap::new(),
            order: Vec::new(),
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let applied = ApplyResult {
            outcomes: vec![ActionOutcome {
                item_id: ItemId {
                    kind: ItemKind::Agent,
                    name: "coder".into(),
                },
                action: ActionTaken::Updated,
                dest_path: "agents/coder.md".into(),
                source_name: "base".into(),
                source_checksum: Some("sha256:new-src".into()),
                installed_checksum: Some("sha256:new-mars".into()),
            }],
        };

        let new_lock = build(
            &graph,
            &applied,
            &old_lock,
            std::collections::BTreeMap::new(),
            Default::default(),
            &Default::default(),
        )
        .unwrap();

        assert!(new_lock.contains_output(".mars", "agents/coder.md"));
        assert!(
            new_lock.contains_output(".claude", "agents/coder.md"),
            ".claude record should survive compile failure"
        );
        let item = &new_lock.items["agent/coder"];
        assert_eq!(item.outputs.len(), 2);
        assert_eq!(item.source_checksum, "sha256:new-src");
        let mars = item
            .outputs
            .iter()
            .find(|o| o.target_root == ".mars")
            .unwrap();
        assert_eq!(
            mars.installed_checksum().expect("installed output"),
            "sha256:new-mars"
        );
        let claude = item
            .outputs
            .iter()
            .find(|o| o.target_root == ".claude")
            .unwrap();
        assert_eq!(
            claude.installed_checksum().expect("installed output"),
            "sha256:claude-old"
        );
    }

    #[test]
    fn build_fallback_carries_non_canonical_outputs_for_skipped_and_kept() {
        let old_lock = InstalledRecords {
            items: IndexMap::from([
                (
                    "agent/agents/coder.md".to_string(),
                    LockedItemV2 {
                        source: "base".into(),
                        kind: ItemKind::Agent,
                        version: None,
                        source_checksum: "sha256:coder-src".into(),
                        source_path: None,
                        append_instructions: None,
                        outputs: vec![
                            OutputRecord::installed(
                                ".mars".to_string(),
                                "agents/coder.md".into(),
                                "sha256:coder-mars".into(),
                            ),
                            OutputRecord::installed(
                                ".claude".to_string(),
                                "agents/coder.md".into(),
                                "sha256:coder-claude".into(),
                            ),
                        ],
                    },
                ),
                (
                    "skill/skills/review".to_string(),
                    LockedItemV2 {
                        source: "base".into(),
                        kind: ItemKind::Skill,
                        version: None,
                        source_checksum: "sha256:review-src".into(),
                        source_path: None,
                        append_instructions: None,
                        outputs: vec![
                            OutputRecord::installed(
                                ".mars".to_string(),
                                "skills/review".into(),
                                "sha256:review-mars".into(),
                            ),
                            OutputRecord::installed(
                                ".codex".to_string(),
                                "skills/review/SKILL.md".into(),
                                "sha256:review-codex".into(),
                            ),
                        ],
                    },
                ),
            ]),
            ..Default::default()
        };
        let graph = ResolvedGraph {
            nodes: IndexMap::new(),
            order: Vec::new(),
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let applied = ApplyResult {
            outcomes: vec![
                ActionOutcome {
                    item_id: ItemId {
                        kind: ItemKind::Agent,
                        name: "coder".into(),
                    },
                    action: ActionTaken::Skipped,
                    dest_path: "agents/coder.md".into(),
                    source_name: "base".into(),
                    source_checksum: None,
                    installed_checksum: None,
                },
                ActionOutcome {
                    item_id: ItemId {
                        kind: ItemKind::Skill,
                        name: "review".into(),
                    },
                    action: ActionTaken::Kept,
                    dest_path: "skills/review".into(),
                    source_name: "base".into(),
                    source_checksum: None,
                    installed_checksum: None,
                },
            ],
        };

        let new_lock = build(
            &graph,
            &applied,
            &old_lock,
            std::collections::BTreeMap::new(),
            Default::default(),
            &Default::default(),
        )
        .unwrap();

        assert!(!new_lock.items.contains_key("agent/agents/coder.md"));
        assert!(new_lock.contains_output(".mars", "agents/coder.md"));
        assert!(new_lock.contains_output(".claude", "agents/coder.md"));

        assert!(!new_lock.items.contains_key("skill/skills/review"));
        assert!(new_lock.contains_output(".mars", "skills/review"));
        assert!(new_lock.contains_output(".codex", "skills/review/SKILL.md"));
    }

    #[test]
    fn build_write_fallback_carries_non_canonical_outputs() {
        let old_lock = InstalledRecords {
            items: IndexMap::from([(
                "agent/agents/coder.md".to_string(),
                LockedItemV2 {
                    source: "base".into(),
                    kind: ItemKind::Agent,
                    version: None,
                    source_checksum: "sha256:old-src".into(),
                    source_path: None,
                    append_instructions: None,
                    outputs: vec![
                        OutputRecord::installed(
                            ".mars".to_string(),
                            "agents/coder.md".into(),
                            "sha256:old-mars".into(),
                        ),
                        OutputRecord::installed(
                            ".claude".to_string(),
                            "agents/coder.md".into(),
                            "sha256:old-claude".into(),
                        ),
                    ],
                },
            )]),
            ..Default::default()
        };
        let graph = ResolvedGraph {
            nodes: IndexMap::new(),
            order: Vec::new(),
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let applied = ApplyResult {
            outcomes: vec![ActionOutcome {
                item_id: ItemId {
                    kind: ItemKind::Agent,
                    name: "coder".into(),
                },
                action: ActionTaken::Updated,
                dest_path: "agents/coder.md".into(),
                source_name: "base".into(),
                source_checksum: Some("sha256:new-src".into()),
                installed_checksum: Some("sha256:new-mars".into()),
            }],
        };

        let new_lock = build(
            &graph,
            &applied,
            &old_lock,
            std::collections::BTreeMap::new(),
            Default::default(),
            &Default::default(),
        )
        .unwrap();

        assert!(!new_lock.items.contains_key("agent/agents/coder.md"));
        assert!(new_lock.contains_output(".mars", "agents/coder.md"));
        assert!(new_lock.contains_output(".claude", "agents/coder.md"));
        let item = &new_lock.items["agent/coder"];
        assert_eq!(item.source_checksum, "sha256:new-src");
        let claude = item
            .outputs
            .iter()
            .find(|o| o.target_root == ".claude")
            .unwrap();
        assert_eq!(
            claude.installed_checksum().expect("installed output"),
            "sha256:old-claude"
        );
    }

    #[test]
    fn apply_apply_outcomes_write_fallback_carries_non_canonical_outputs() {
        let old_lock = InstalledRecords {
            items: IndexMap::from([(
                "agent/agents/coder.md".to_string(),
                LockedItemV2 {
                    source: "base".into(),
                    kind: ItemKind::Agent,
                    version: None,
                    source_checksum: "sha256:old-src".into(),
                    source_path: None,
                    append_instructions: None,
                    outputs: vec![
                        OutputRecord::installed(
                            ".mars".to_string(),
                            "agents/coder.md".into(),
                            "sha256:old-mars".into(),
                        ),
                        OutputRecord::installed(
                            ".claude".to_string(),
                            "agents/coder.md".into(),
                            "sha256:old-claude".into(),
                        ),
                    ],
                },
            )]),
            ..Default::default()
        };
        let mut lock = old_lock.clone();

        apply_apply_outcomes_to_lock(
            &mut lock,
            &old_lock,
            &[ActionOutcome {
                item_id: ItemId {
                    kind: ItemKind::Agent,
                    name: "coder".into(),
                },
                action: ActionTaken::Updated,
                dest_path: "agents/coder.md".into(),
                source_name: "base".into(),
                source_checksum: Some("sha256:new-src".into()),
                installed_checksum: Some("sha256:new-mars".into()),
            }],
        );

        assert!(!lock.items.contains_key("agent/agents/coder.md"));
        assert!(lock.contains_output(".mars", "agents/coder.md"));
        assert!(lock.contains_output(".claude", "agents/coder.md"));
        let item = &lock.items["agent/coder"];
        assert_eq!(item.source_checksum, "sha256:new-src");
    }

    #[test]
    fn apply_apply_outcomes_to_lock_updated_preserves_non_canonical_outputs() {
        let mut old_lock = sample_lock();
        old_lock
            .items
            .get_mut("agent/coder")
            .unwrap()
            .outputs
            .push(OutputRecord::installed(
                ".claude".to_string(),
                "agents/coder.md".into(),
                "sha256:claude".into(),
            ));

        let mut lock = old_lock.clone();
        apply_apply_outcomes_to_lock(
            &mut lock,
            &old_lock,
            &[ActionOutcome {
                item_id: ItemId {
                    kind: ItemKind::Agent,
                    name: ItemName::from("coder"),
                },
                action: ActionTaken::Updated,
                dest_path: "agents/coder.md".into(),
                source_name: "base".into(),
                source_checksum: Some("sha256:new-src".into()),
                installed_checksum: Some("sha256:new-mars".into()),
            }],
        );

        assert!(lock.contains_output(".mars", "agents/coder.md"));
        assert!(lock.contains_output(".claude", "agents/coder.md"));
        let item = &lock.items["agent/coder"];
        assert_eq!(item.source_checksum, "sha256:new-src");
        let mars = item
            .outputs
            .iter()
            .find(|o| o.target_root == ".mars")
            .unwrap();
        assert_eq!(
            mars.installed_checksum().expect("installed output"),
            "sha256:new-mars"
        );
        let claude = item
            .outputs
            .iter()
            .find(|o| o.target_root == ".claude")
            .unwrap();
        assert_eq!(
            claude.installed_checksum().expect("installed output"),
            "sha256:claude"
        );
    }

    #[test]
    fn ownership_view_covers_new_items_and_their_target_copies() {
        let old_lock = InstalledRecords::default();
        let apply_outcomes = vec![ActionOutcome {
            item_id: ItemId {
                kind: ItemKind::Agent,
                name: ItemName::from("coder"),
            },
            action: ActionTaken::Installed,
            dest_path: "agents/coder.md".into(),
            source_name: "base".into(),
            source_checksum: Some("sha256:src".into()),
            installed_checksum: Some("sha256:mars".into()),
        }];
        let mut view = old_lock.clone();
        apply_apply_outcomes_to_lock(&mut view, &old_lock, &apply_outcomes);
        apply_target_sync_outputs(
            &mut view,
            &[crate::target_sync::TargetSyncOutcome {
                target: ".opencode".to_string(),
                items_synced: 1,
                items_removed: 0,
                errors: Vec::new(),
                synced_outputs: vec![crate::target_sync::TargetSyncedOutput {
                    dest_path: "agents/coder.md".to_string(),
                    installed_checksum: "sha256:opencode".into(),
                }],
                removed_dest_paths: Vec::new(),
                unwritten_skill_md: Default::default(),
            }],
        );
        assert!(view.contains_output(".mars", "agents/coder.md"));
        assert!(view.contains_output(".opencode", "agents/coder.md"));
        assert!(!old_lock.contains_output(".mars", "agents/coder.md"));
    }

    #[test]
    fn ownership_lock_after_target_sync_layers_synced_outputs() {
        let lock = sample_lock();
        let view = ownership_lock_after_target_sync(
            &lock,
            &[crate::target_sync::TargetSyncOutcome {
                target: ".opencode".to_string(),
                items_synced: 1,
                items_removed: 0,
                errors: Vec::new(),
                synced_outputs: vec![crate::target_sync::TargetSyncedOutput {
                    dest_path: "agents/coder.md".to_string(),
                    installed_checksum: "sha256:opencode".into(),
                }],
                removed_dest_paths: Vec::new(),
                unwritten_skill_md: Default::default(),
            }],
        );
        assert!(view.contains_output(".opencode", "agents/coder.md"));
        assert!(!lock.contains_output(".opencode", "agents/coder.md"));
    }

    #[test]
    fn apply_target_sync_outputs_upserts_and_removes_target_records() {
        let mut lock = sample_lock();
        apply_target_sync_outputs(
            &mut lock,
            &[crate::target_sync::TargetSyncOutcome {
                target: ".opencode".to_string(),
                items_synced: 1,
                items_removed: 0,
                errors: Vec::new(),
                synced_outputs: vec![crate::target_sync::TargetSyncedOutput {
                    dest_path: "agents/coder.md".to_string(),
                    installed_checksum: "sha256:opencode".into(),
                }],
                removed_dest_paths: Vec::new(),
                unwritten_skill_md: Default::default(),
            }],
        );
        assert!(lock.contains_output(".opencode", "agents/coder.md"));

        apply_target_sync_outputs(
            &mut lock,
            &[crate::target_sync::TargetSyncOutcome {
                target: ".opencode".to_string(),
                items_synced: 0,
                items_removed: 1,
                errors: Vec::new(),
                synced_outputs: Vec::new(),
                removed_dest_paths: vec!["agents/coder.md".to_string()],
                unwritten_skill_md: Default::default(),
            }],
        );
        assert!(!lock.contains_output(".opencode", "agents/coder.md"));
        assert!(lock.contains_output(".mars", "agents/coder.md"));
    }

    #[test]
    fn canonical_flat_items_excludes_linked_target_outputs() {
        let mut lock = sample_lock();
        lock.items
            .get_mut("agent/coder")
            .unwrap()
            .outputs
            .push(OutputRecord::installed(
                ".opencode".to_string(),
                "agents/coder.md".into(),
                "sha256:opencode".into(),
            ));

        let canonical = lock.canonical_flat_items();
        assert_eq!(canonical.len(), 2);
        assert!(
            canonical
                .iter()
                .any(|(dp, _)| dp.as_str() == "agents/coder.md")
        );
        assert!(
            canonical
                .iter()
                .all(|(_, item)| { lock.contains_output(".mars", item.dest_path.as_str()) })
        );

        let opencode = lock.flat_items_for_target(".opencode");
        assert_eq!(opencode.len(), 1);
        assert_eq!(opencode[0].0.as_str(), "agents/coder.md");
    }

    #[test]
    fn build_uses_graph_provenance_for_sources() {
        let git_name: SourceName = "base".into();
        let path_name: SourceName = "local".into();
        let git_url: SourceUrl = "https://example.com/new.git".into();
        let path_canonical = PathBuf::from("/tmp/mars-agents-local-source");

        let mut nodes = IndexMap::new();
        nodes.insert(
            git_name.clone(),
            ResolvedNode {
                broken_links: Some(Default::default()),
                fetch_url: None,
                source_name: git_name.clone(),
                source_id: SourceId::git_with_subpath(
                    git_url.clone(),
                    Some(mars_schema::names::SourceSubpath::new("plugins/base").unwrap()),
                ),
                rooted_ref: crate::resolve::RootedSourceRef {
                    checkout_root: PathBuf::from("/tmp/cache/base"),
                    authored_root: PathBuf::from("/tmp/cache/base/plugins/base"),
                    package_root: PathBuf::from("/tmp/cache/base/plugins/base"),
                    plugin: None,
                },
                prepared: crate::resolve::prepared_with_deps(&[]),
                resolved_ref: ResolvedRef {
                    source_name: git_name.clone(),
                    version: Some(semver::Version::new(1, 2, 3)),
                    version_tag: Some("v1.2.3".into()),
                    commit: Some("abc123".into()),
                    tree_path: PathBuf::from("/tmp/cache/base"),
                },
                manifest: None,
            },
        );
        nodes.insert(
            path_name.clone(),
            ResolvedNode {
                broken_links: Some(Default::default()),
                fetch_url: None,
                source_name: path_name.clone(),
                source_id: SourceId::Path {
                    canonical: path_canonical.clone(),
                    subpath: Some(mars_schema::names::SourceSubpath::new("plugins/local").unwrap()),
                    plugin: None,
                },
                rooted_ref: crate::resolve::RootedSourceRef {
                    checkout_root: PathBuf::from("/tmp/cache/local"),
                    authored_root: PathBuf::from("/tmp/cache/local/plugins/local"),
                    package_root: PathBuf::from("/tmp/cache/local/plugins/local"),
                    plugin: None,
                },
                prepared: crate::resolve::prepared_with_deps(&[]),
                resolved_ref: ResolvedRef {
                    source_name: path_name.clone(),
                    version: None,
                    version_tag: None,
                    commit: None,
                    tree_path: PathBuf::from("/tmp/cache/local"),
                },
                manifest: None,
            },
        );

        let graph = ResolvedGraph {
            nodes,
            order: vec![git_name.clone(), path_name.clone()],
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let rows = dependency_rows(&graph, &Default::default());

        let base = &rows["base"];
        assert_eq!(base.url.as_ref(), Some(&git_url.to_string()));
        assert_eq!(
            base.subpath
                .as_ref()
                .map(mars_schema::names::SourceSubpath::as_str),
            Some("plugins/base")
        );
        assert_eq!(base.version.as_deref(), Some("v1.2.3"));
        assert_eq!(base.commit.as_deref(), Some("abc123"));

        let local = &rows["local"];
        assert!(local.url.is_none());
        assert_eq!(
            local
                .subpath
                .as_ref()
                .map(mars_schema::names::SourceSubpath::as_str),
            Some("plugins/local")
        );
        assert_eq!(
            local.path.as_deref(),
            Some(path_canonical.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn build_persists_ref_selector_in_locked_source_version() {
        let source_name: SourceName = "base".into();
        let mut nodes = IndexMap::new();
        nodes.insert(
            source_name.clone(),
            ResolvedNode {
                broken_links: Some(Default::default()),
                fetch_url: None,
                source_name: source_name.clone(),
                source_id: SourceId::git_with_subpath("https://example.com/base.git".into(), None),
                rooted_ref: crate::resolve::RootedSourceRef {
                    checkout_root: PathBuf::from("/tmp/cache/base"),
                    authored_root: PathBuf::from("/tmp/cache/base"),
                    package_root: PathBuf::from("/tmp/cache/base"),
                    plugin: None,
                },
                prepared: crate::resolve::prepared_with_deps(&[]),
                resolved_ref: ResolvedRef {
                    source_name: source_name.clone(),
                    version: None,
                    version_tag: Some("main".into()),
                    commit: Some("abc123".into()),
                    tree_path: PathBuf::from("/tmp/cache/base"),
                },
                manifest: None,
            },
        );

        let graph = ResolvedGraph {
            nodes,
            order: vec![source_name.clone()],
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let rows = dependency_rows(&graph, &Default::default());

        let source = &rows["base"];
        assert_eq!(source.version.as_deref(), Some("main"));
        assert_eq!(source.commit.as_deref(), Some("abc123"));
    }

    #[test]
    fn build_keeps_self_items_from_old_lock_on_skipped_action() {
        let graph = ResolvedGraph {
            nodes: IndexMap::new(),
            order: Vec::new(),
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let local_source_name: SourceName = SourceOrigin::LocalPackage.to_string().into();
        let old_lock = InstalledRecords {
            items: IndexMap::from([(
                "skill/local-skill".to_string(),
                LockedItemV2 {
                    source: local_source_name.clone(),
                    kind: ItemKind::Skill,
                    version: None,
                    source_checksum: "sha256:self".into(),
                    source_path: None,
                    append_instructions: None,
                    outputs: vec![OutputRecord::installed(
                        ".mars".to_string(),
                        DestPath::from("skills/local-skill"),
                        "sha256:self".into(),
                    )],
                },
            )]),
            config_entries: std::collections::BTreeMap::new(),
            ..Default::default()
        };
        let applied = ApplyResult {
            outcomes: vec![ActionOutcome {
                item_id: ItemId {
                    kind: ItemKind::Skill,
                    name: "local-skill".into(),
                },
                action: ActionTaken::Skipped,
                dest_path: "skills/local-skill".into(),
                source_name: local_source_name.clone(),
                source_checksum: None,
                installed_checksum: None,
            }],
        };

        let new_lock = build(
            &graph,
            &applied,
            &old_lock,
            std::collections::BTreeMap::new(),
            Default::default(),
            &Default::default(),
        )
        .unwrap();

        let item = &new_lock.items["skill/local-skill"];
        assert_eq!(item.source, local_source_name);
        assert_eq!(item.kind, ItemKind::Skill);
        assert_eq!(item.source_checksum, "sha256:self");
        assert_eq!(
            item.outputs[0]
                .installed_checksum()
                .expect("installed output"),
            "sha256:self"
        );
    }

    #[test]
    fn build_rejects_missing_installed_checksum_for_write_actions() {
        let graph = ResolvedGraph {
            nodes: IndexMap::new(),
            order: Vec::new(),
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let old_lock = Default::default();
        let applied = ApplyResult {
            outcomes: vec![ActionOutcome {
                item_id: ItemId {
                    kind: ItemKind::Agent,
                    name: "coder".into(),
                },
                action: ActionTaken::Installed,
                dest_path: "agents/coder.md".into(),
                source_name: "base".into(),
                source_checksum: Some("sha256:source".into()),
                installed_checksum: None,
            }],
        };

        let err = build(
            &graph,
            &applied,
            &old_lock,
            std::collections::BTreeMap::new(),
            Default::default(),
            &Default::default(),
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("missing checksum for write-producing action"));
        assert!(msg.contains("agents/coder.md"));
    }

    #[test]
    fn build_rejects_empty_checksums_from_carried_items() {
        let graph = ResolvedGraph {
            nodes: IndexMap::new(),
            order: Vec::new(),
            selection: Default::default(),
            version_constraints: std::collections::HashMap::new(),
            unreadable_hook_surfaces: std::collections::BTreeMap::new(),
        };
        let old_lock = InstalledRecords {
            items: IndexMap::from([(
                "agent/coder".to_string(),
                LockedItemV2 {
                    source: "base".into(),
                    kind: ItemKind::Agent,
                    version: None,
                    source_checksum: "".into(),
                    source_path: None,
                    append_instructions: None,
                    outputs: vec![OutputRecord::installed(
                        ".mars".to_string(),
                        DestPath::from("agents/coder.md"),
                        "sha256:installed".into(),
                    )],
                },
            )]),
            config_entries: std::collections::BTreeMap::new(),
            ..Default::default()
        };
        let applied = ApplyResult {
            outcomes: vec![ActionOutcome {
                item_id: ItemId {
                    kind: ItemKind::Agent,
                    name: "coder".into(),
                },
                action: ActionTaken::Skipped,
                dest_path: "agents/coder.md".into(),
                source_name: "base".into(),
                source_checksum: None,
                installed_checksum: None,
            }],
        };

        let err = build(
            &graph,
            &applied,
            &old_lock,
            std::collections::BTreeMap::new(),
            Default::default(),
            &Default::default(),
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("empty source_checksum"));
    }
}

#[cfg(test)]
mod output_lifecycle_contract_tests {
    use super::{OutputRecord, OutputState};

    #[test]
    fn pending_deletion_record_carries_no_checksum() {
        let record = OutputRecord::pending_deletion(".opencode", "plugins/mars-audit.ts");

        assert!(matches!(record.state, OutputState::PendingDeletion));
        let encoded = toml::to_string(&record).expect("pending record serializes");
        assert!(!encoded.contains("installed_checksum"));
    }
}
