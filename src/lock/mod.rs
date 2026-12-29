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

pub(crate) mod machine;
mod targets;

#[derive(Debug, Clone, PartialEq)]
pub struct LockFile {
    pub version: u32,
    pub dependencies: IndexMap<SourceName, LockedDependency>,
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
    /// news. Always machine-local, because this machine's layers take part.
    pub yielded: Vec<YieldedRecord>,
    /// The agent this project starts in when no setting names one. Always machine-local like
    /// `yielded`, because the user level's packages can supply it and its layers can take its name.
    pub primary: Option<PrimaryRecord>,
    /// Project-package records displaced on this machine by a host's or the user level's
    /// `.mars-src` item. Without them `mars.lock` would lack an item every other machine installs,
    /// and `mars sync --frozen` would fail there. Never serialized directly,
    /// folded into the committed `mars.lock` by `machine::split` with their canonical `.mars`
    /// output only (never recording native target outputs that were not written) while
    /// `machine.lock` overrides them on read.
    pub(crate) displaced_committed: IndexMap<String, LockedItemV2>,
}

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

/// Custom `Deserialize` for `LockFile`, delegated to the current wire type.
/// Version validation and the warnings about dropped records belong to
/// [`load_with_diagnostics`]; direct deserialization expects the current schema shape.
impl<'de> serde::Deserialize<'de> for LockFile {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = LockFileWire::deserialize(deserializer)?;
        Ok(LockFile::from_wire(wire, false).0)
    }
}

impl LockFile {
    /// `machine` is whether the wire is `machine.lock`. Mars 0.38.0 wrote that file with provided
    /// content only and no `provided_entries`, so there every config entry is provided.
    fn from_wire(wire: LockFileWire, machine: bool) -> (Self, Vec<(String, String)>) {
        let (config_entries, orphaned) = split_unrecorded(wire.config_entries);
        let provided_entries = match wire.provided_entries {
            Some(entries) => entries,
            None if machine => config_entries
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
        let lock = LockFile {
            version: wire.version,
            dependencies: wire.dependencies,
            items: wire.items,
            config_entries,
            provided_entries,
            yielded: wire.yielded,
            primary: wire.primary,
            dependency_model_aliases: wire.dependency_model_aliases,
            displaced_committed: IndexMap::new(),
        };
        (lock, orphaned)
    }

    pub fn empty() -> Self {
        LockFile {
            version: LOCK_VERSION,
            dependencies: IndexMap::new(),
            items: IndexMap::new(),
            config_entries: BTreeMap::new(),
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
        }
    }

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

    pub fn find_displaced(&self, dest_path: &DestPath) -> Option<LockedItem> {
        find_canonical_item(&self.displaced_committed, dest_path)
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
    lock: &'a LockFile,
    by_output: HashMap<(String, String), (&'a str, usize)>,
}

impl<'a> LockIndex<'a> {
    pub fn new(lock: &'a LockFile) -> Self {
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
const LOCK_VERSION: u32 = 3;
pub const CANONICAL_TARGET_ROOT: &str = ".mars";

#[derive(Deserialize)]
struct LockFileWire {
    version: u32,
    #[serde(default)]
    dependencies: IndexMap<SourceName, LockedDependency>,
    #[serde(default)]
    items: IndexMap<String, LockedItemV2>,
    #[serde(default)]
    config_entries: BTreeMap<String, BTreeMap<String, ConfigEntryRecordWire>>,
    #[serde(default)]
    dependency_model_aliases: IndexMap<String, ModelAlias>,
    provided_entries: Option<std::collections::BTreeSet<(String, String)>>,
    #[serde(default)]
    yielded: Vec<YieldedRecord>,
    primary: Option<PrimaryRecord>,
}

/// The parts of a v2 lock (mars 0.11 and earlier) that still mean something: the
/// resolved dependencies and their aliases. Everything else is dropped on load.
#[derive(Deserialize)]
struct LockFileV2Wire {
    #[serde(default)]
    dependencies: IndexMap<SourceName, LockedDependency>,
    #[serde(default)]
    dependency_model_aliases: IndexMap<String, ModelAlias>,
}

/// A config-entry record as an older mars may have written it, `emitted_json` included or not.
#[derive(Deserialize)]
#[serde(rename = "config entry record")]
struct ConfigEntryRecordWire {
    #[serde(default)]
    emitted_json: Option<String>,
}

/// A version 2 lock keeps only its dependencies and aliases; other older schemas
/// fail with actionable re-sync guidance.
pub fn load(layout: &Layout) -> Result<LockFile, MarsError> {
    let (lock, _) = load_with_diagnostics(layout)?;
    Ok(lock)
}

/// Load lock for runtime alias commands (`models list/resolve`, launch bundle routing).
///
/// Legacy v2 lock files created before dependency aliases were moved into `mars.lock`
/// may omit `dependency_model_aliases` entirely. When dependency entries exist, runtime
/// alias consumers must fail closed so dependency alias authority is not silently treated
/// as empty.
pub fn load_for_runtime_aliases(layout: &Layout) -> Result<LockFile, MarsError> {
    let path = layout.lock();
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LockFile::empty()),
        Err(e) => return Err(LockError::Io(e).into()),
    };

    let value: toml::Value = toml::from_str(&content).map_err(|e| LockError::Corrupt {
        message: format!("failed to parse {}: {e}", path.display()),
    })?;

    let has_dependency_alias_field = value
        .as_table()
        .map(|table| table.contains_key("dependency_model_aliases"))
        .unwrap_or(false);

    let (lock, _) = load_with_diagnostics(layout)?;

    if !has_dependency_alias_field && !lock.dependencies.is_empty() {
        return Err(LockError::Corrupt {
            message: format!(
                "legacy {} is missing `dependency_model_aliases` for dependency alias authority; run `{}` to update it",
                LOCK_FILE,
                layout.cmd("sync")
            ),
        }
        .into());
    }

    Ok(lock)
}

/// The lock of a project: `mars.lock` with the machine-local `machine.lock` merged in,
/// so every reader sees one lock. A record both files hold takes the machine-local value; see
/// [`write`] for how that happens.
pub fn load_with_diagnostics(layout: &Layout) -> Result<(LockFile, Vec<Diagnostic>), MarsError> {
    let (committed, mut diagnostics) = read_lock_file(layout, &layout.lock(), false)?;
    let mut lock = match layout.machine_lock().filter(|path| path.exists()) {
        None => committed,
        Some(local_path) => {
            let (local, local_diagnostics) = read_lock_file(layout, &local_path, true)?;
            diagnostics.extend(local_diagnostics);
            machine::join(committed, local)
        }
    };
    settle_shared_agent_files(layout, &mut lock);
    Ok((lock, diagnostics))
}

/// Leave each native agent file one owner. A Mars before 0.54 named the file after the agent's
/// frontmatter `name`, so two agents with one `name` wrote the same file and both recorded it,
/// each with its own checksum. Only the record that matches the file says who wrote it last; with
/// none, the file was edited, and any installed record says so.
fn settle_shared_agent_files(layout: &Layout, lock: &mut LockFile) {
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

fn read_lock_file(
    layout: &Layout,
    path: &Path,
    machine: bool,
) -> Result<(LockFile, Vec<Diagnostic>), MarsError> {
    let content = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((LockFile::empty(), Vec::new()));
        }
        Err(e) => return Err(LockError::Io(e).into()),
    };

    let value: toml::Value = toml::from_str(&content).map_err(|e| LockError::Corrupt {
        message: format!("failed to parse {}: {e}", path.display()),
    })?;
    let version = value
        .get("version")
        .and_then(toml::Value::as_integer)
        .ok_or_else(|| LockError::Corrupt {
            message: format!("{} has no integer lock version", path.display()),
        })?;
    match version {
        3 => {
            let wire: LockFileWire = value.try_into().map_err(|error| LockError::Corrupt {
                message: format!(
                    "failed to parse {} lock version {LOCK_VERSION}: {error}",
                    path.display()
                ),
            })?;
            let (lock, orphaned) = LockFile::from_wire(wire, machine);
            Ok((lock, orphaned_entries_warning(&orphaned).into_iter().collect()))
        }
        2 => {
            let wire: LockFileV2Wire = value.try_into().map_err(|error| LockError::Corrupt {
                message: format!("failed to parse {} lock version 2: {error}", path.display()),
            })?;
            let mut lock = LockFile::empty();
            lock.dependencies = wire.dependencies;
            lock.dependency_model_aliases = wire.dependency_model_aliases;
            Ok((lock, vec![v2_lock_dropped_warning(layout)]))
        }
        older if older < i64::from(LOCK_VERSION) => Err(LockError::Corrupt {
            message: format!(
                "{} uses unsupported lock version {older}; remove it and run `{}`",
                path.display(),
                layout.cmd("sync")
            ),
        }
        .into()),
        newer => Err(LockError::Corrupt {
            message: format!(
                "{} uses unsupported lock version {newer}; this Mars supports version {LOCK_VERSION}",
                path.display()
            ),
        }
        .into()),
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

fn orphaned_entries_warning(orphaned: &[(String, String)]) -> Option<Diagnostic> {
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
            "mars.lock holds config entries written by mars 0.23 or earlier that this mars cannot recognize: {list}. \
             Mars forgot them and removed nothing. If one is unwanted, delete it by hand from the target's MCP or hook \
             config file (older mars wrote MCP servers to `.claude/.mcp.json`, `.codex/codex_mcp.json` and `.cursor/mcp.json`, \
             hooks to `.codex/codex_hooks.json` and `.opencode/opencode.json`); mars 0.24 would have cleaned them up"
        ),
    ))
}

fn v2_lock_dropped_warning(layout: &Layout) -> Diagnostic {
    lock_warning(
        "lock-v2-dropped",
        format!(
            "mars.lock is version 2, written by mars 0.11 or earlier. This mars kept its dependency versions \
             but forgot which files and config entries it installed, and removed nothing. Installed files now \
             count as local content: sync keeps them with a warning, and `{}` adopts them, \
             overwriting any local edits at those paths. Files of items no longer wanted, and MCP or hook \
             entries in target config files, stay behind; delete them by hand. Syncing once with any mars \
             from 0.12 to 0.24 first would have migrated the lock",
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

/// Saves the lock in the two files, `project_targets` being the targets `mars.toml` names. Every
/// writer passes the same set, so a record lands in the same file whoever writes it.
///
/// A crash must leave a record in at least one file, because a record in neither leaves its
/// files unowned. The machine file is first written as the union of its old and new records, then
/// `mars.lock`, then the machine file as it should be: a record moving either way is in both
/// files for a while, and loading takes the machine-local copy.
pub fn write(
    layout: &Layout,
    lock: &LockFile,
    project_targets: &std::collections::BTreeSet<String>,
) -> Result<(), MarsError> {
    let (mut committed, mut local) = machine::split(lock.clone(), project_targets);
    let Some(local_path) = layout.machine_lock() else {
        // The user level's one lock is machine-local already.
        committed.yielded = std::mem::take(&mut local.yielded);
        committed.primary = local.primary.take();
        if !local.is_empty() {
            return Err(MarsError::Internal(
                "the user level has a machine-local record, which it has no file for".to_string(),
            ));
        }
        return write_lock_file(&layout.lock(), &committed, false);
    };
    let (old_local, _) = read_lock_file(layout, &local_path, true)?;
    let widened = machine::join(old_local, local.clone());
    if !widened.is_empty() {
        write_lock_file(&local_path, &widened, true)?;
    }
    write_lock_file(&layout.lock(), &committed, false)?;
    if local.is_empty() {
        crate::platform::fs::safe_remove(&local_path)?;
    } else if widened != local {
        write_lock_file(&local_path, &local, true)?;
    }
    Ok(())
}

/// The file as written. Only `machine.lock` names `provided_entries`, even empty: a machine
/// file without it is one Mars 0.38.0 wrote, where every config entry is provided.
#[derive(Serialize)]
struct LockFileOut<'a> {
    version: u32,
    dependencies: &'a IndexMap<SourceName, LockedDependency>,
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
}

fn write_lock_file(path: &Path, lock: &LockFile, machine: bool) -> Result<(), MarsError> {
    let mut normalized = lock.clone();
    normalized.version = LOCK_VERSION;
    normalized.dependencies.sort_keys();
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

    let content = toml::to_string_pretty(&LockFileOut {
        version: normalized.version,
        dependencies: &normalized.dependencies,
        items: &normalized.items,
        config_entries: &normalized.config_entries,
        dependency_model_aliases: &normalized.dependency_model_aliases,
        provided_entries: machine.then_some(&normalized.provided_entries),
        yielded: &normalized.yielded,
        primary: normalized.primary.as_ref(),
    })
    .map_err(|e| LockError::Corrupt {
        message: format!("failed to serialize lock file: {e}"),
    })?;
    crate::fs::atomic_write_if_changed(path, content.as_bytes()).map(|_| ())
}

/// The row of each dependency in `graph`.
fn dependency_rows(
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

/// Whether a sync of `graph` changes what `mars.lock` records of the dependencies themselves:
/// their rows and their model `aliases`. Which items they install is the plan's to say.
pub(crate) fn dependencies_change(
    old: &LockFile,
    graph: &crate::resolve::ResolvedGraph,
    aliases: &IndexMap<String, ModelAlias>,
) -> bool {
    // A row of another layer is in `machine.lock`, and `_self` follows the items.
    let shared = |rows: IndexMap<SourceName, LockedDependency>| {
        rows.into_iter()
            .filter(|(name, _)| {
                !crate::layer::is_machine_local(name.as_ref())
                    && name.as_ref() != SourceOrigin::LocalPackage.to_string()
            })
            .collect::<IndexMap<_, _>>()
    };
    shared(old.dependencies.clone()) != shared(dependency_rows(graph, &BTreeMap::new()))
        || old.dependency_model_aliases != *aliases
}

pub(crate) fn build(
    graph: &crate::resolve::ResolvedGraph,
    applied: &crate::sync::apply::ApplyResult,
    old_lock: &LockFile,
    config_entries: BTreeMap<String, BTreeMap<String, ConfigEntryRecord>>,
    provided_entries: std::collections::BTreeSet<(String, String)>,
    hosts: &BTreeMap<String, crate::provided::HostRecord>,
) -> Result<LockFile, MarsError> {
    use crate::sync::apply::ActionTaken;

    let mut dependencies = dependency_rows(graph, hosts);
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
            ActionTaken::Removed | ActionTaken::Skipped | ActionTaken::Kept => {}
        }
    }

    for outcome in &applied.outcomes {
        match &outcome.action {
            ActionTaken::Removed => {}
            ActionTaken::Skipped | ActionTaken::Kept => {
                // Neither action writes bytes; retain the existing ownership and provenance.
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

    record_local_dependency(&items, &mut dependencies);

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

    dependencies.sort_keys();
    items.sort_keys();

    Ok(LockFile {
        version: LOCK_VERSION,
        dependencies,
        items,
        config_entries,
        provided_entries,
        yielded: Vec::new(),
        primary: None,
        dependency_model_aliases: IndexMap::new(),
        displaced_committed: IndexMap::new(),
    })
}

/// A lock whose items come from the project's own package names that package as `_self`.
fn record_local_dependency(
    items: &IndexMap<String, LockedItemV2>,
    dependencies: &mut IndexMap<SourceName, LockedDependency>,
) {
    let local_source_name: SourceName = SourceOrigin::LocalPackage.to_string().into();
    if items.values().any(|item| item.source == local_source_name) {
        dependencies.insert(
            local_source_name,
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
    old_lock: &LockFile,
    target_outcomes: &[crate::target_sync::TargetSyncOutcome],
) -> LockFile {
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
    lock: &mut LockFile,
    old_lock: &LockFile,
    outcomes: &[crate::sync::apply::ActionOutcome],
) {
    use crate::sync::apply::ActionTaken;

    let old_lock_index = LockIndex::new(old_lock);
    for outcome in outcomes {
        match outcome.action {
            ActionTaken::Removed => {}
            ActionTaken::Skipped => {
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
    lock: &mut LockFile,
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

/// How a freshly compiled native output compares to the previous lock at the same
/// `(target_root, dest_path)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOutputChange {
    Added,
    Updated,
}

/// Whether a freshly compiled native output is new or content-changed vs the
/// previous lock at the same `(target_root, dest_path)`. Lets the sync summary
/// count only real emissions — steady-state re-emits don't inflate the count.
pub fn native_output_change(
    old: &LockFile,
    out: &CompiledNativeOutput,
) -> Option<NativeOutputChange> {
    for item in old.items.values() {
        for output in &item.outputs {
            if output.target_root == out.target_root
                && crate::target::dest_paths_equivalent(output.dest_path.as_str(), &out.dest_path)
            {
                return match output.installed_checksum() {
                    Some(checksum) if checksum == &out.installed_checksum => None,
                    Some(_) => Some(NativeOutputChange::Updated),
                    None => Some(NativeOutputChange::Added),
                };
            }
        }
    }
    Some(NativeOutputChange::Added)
}

pub fn apply_removed_native_outputs<'a>(
    lock: &mut LockFile,
    records: impl IntoIterator<Item = &'a (String, String)>,
) {
    for (target_root, dest_path) in records {
        remove_target_output(&mut lock.items, target_root, dest_path);
    }
}

pub fn apply_compiled_native_outputs(
    lock: &mut LockFile,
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
    lock: &mut LockFile,
    old_lock: &LockFile,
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
    lock: &mut LockFile,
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
    lock: &mut LockFile,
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

impl LockFile {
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
        record_local_dependency(&self.items, &mut self.dependencies);
        self.dependencies.sort_keys();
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
    pub(crate) fn is_news(&self, old: &LockFile, new: &LockFile) -> bool {
        fn content(item: &LockedItemV2) -> (&SourceName, &ContentHash) {
            (&item.source, &item.source_checksum)
        }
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
                    lock: &'a LockFile,
                    target_root: &str,
                    key: &str,
                ) -> Option<&'a ConfigEntryRecord> {
                    lock.config_entries.get(target_root)?.get(key)
                }
                let now = record(new, target_root, key);
                now.is_some() && now != record(old, target_root, key)
            }
            Self::Dependency(name) => new
                .dependencies
                .get(name.as_str())
                .is_some_and(|now| old.dependencies.get(name.as_str()) != Some(now)),
            Self::Yielded {
                kind,
                target,
                name,
                source,
            } => {
                let find = |lock: &'_ LockFile| {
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

    fn sample_lock() -> LockFile {
        let mut dependencies = IndexMap::new();
        dependencies.insert(
            "base".into(),
            LockedDependency {
                url: Some("https://github.com/org/base.git".into()),
                path: None,
                subpath: None,
                version: Some("v1.0.0".into()),
                commit: Some("abc123".into()),
                plugin: None,
                content: None,
                exclude: Vec::new(),
            },
        );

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

        LockFile {
            version: LOCK_VERSION,
            dependencies,
            items,
            config_entries: BTreeMap::new(),
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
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
            lock.provided_entries
                .contains(&(".agy".into(), "mcp:srv".into()))
        );

        // Written again with no provided entry, the file says so, so the next load does not
        // take a local-only target's entries for provided ones.
        let mut lock = lock;
        lock.provided_entries.clear();
        write(
            &crate::layout::Layout::project(dir.path()),
            &lock,
            &Default::default(),
        )
        .unwrap();
        assert!(
            load(&crate::layout::Layout::project(dir.path()))
                .unwrap()
                .provided_entries
                .is_empty()
        );
        let committed = std::fs::read_to_string(dir.path().join(LOCK_FILE)).unwrap();
        assert!(!committed.contains("provided_entries") && !committed.contains(".agy"));
    }

    #[test]
    fn a_crash_between_the_two_lock_writes_leaves_provided_records_loadable() {
        let dir = TempDir::new().unwrap();
        let mut lock = sample_lock();
        lock.items.insert(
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
        // `mars.lock` cannot be written: the machine-local file, saved first, already is.
        std::fs::create_dir(dir.path().join(LOCK_FILE)).unwrap();
        write(
            &crate::layout::Layout::project(dir.path()),
            &lock,
            &lock.recorded_targets(),
        )
        .unwrap_err();
        std::fs::remove_dir(dir.path().join(LOCK_FILE)).unwrap();

        let recovered = load(&crate::layout::Layout::project(dir.path())).unwrap();
        assert!(recovered.items.contains_key("skill/probe__meridian"));
        assert!(!recovered.items.contains_key("agent/coder"));

        // The next write puts each record in its own file.
        write(
            &crate::layout::Layout::project(dir.path()),
            &lock,
            &lock.recorded_targets(),
        )
        .unwrap();
        let committed = std::fs::read_to_string(dir.path().join(LOCK_FILE)).unwrap();
        assert!(committed.contains("agent/coder") && !committed.contains("probe__meridian"));
        assert_eq!(
            load(&crate::layout::Layout::project(dir.path()))
                .unwrap()
                .items,
            lock.items
        );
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
        let old_lock = LockFile {
            version: LOCK_VERSION,
            dependencies: IndexMap::new(),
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
            config_entries: BTreeMap::new(),
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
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
        let old_lock = LockFile {
            version: LOCK_VERSION,
            dependencies: IndexMap::new(),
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
            config_entries: BTreeMap::new(),
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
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
        let old_lock = LockFile {
            version: LOCK_VERSION,
            dependencies: IndexMap::new(),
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
            config_entries: BTreeMap::new(),
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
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
        let old_lock = LockFile::empty();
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
        let applied = ApplyResult { outcomes: vec![] };

        let mut old_sources = IndexMap::new();
        old_sources.insert(
            git_name.clone(),
            LockedDependency {
                url: Some("https://example.com/old.git".into()),
                path: None,
                subpath: None,
                version: Some("v0.0.1".into()),
                commit: Some("deadbeef".into()),
                plugin: None,
                content: None,
                exclude: Vec::new(),
            },
        );
        let old_lock = LockFile {
            version: LOCK_VERSION,
            dependencies: old_sources,
            items: IndexMap::new(),
            config_entries: std::collections::BTreeMap::new(),
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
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

        let base = &new_lock.dependencies["base"];
        assert_eq!(base.url.as_ref(), Some(&git_url.to_string()));
        assert_eq!(
            base.subpath
                .as_ref()
                .map(mars_schema::names::SourceSubpath::as_str),
            Some("plugins/base")
        );
        assert_eq!(base.version.as_deref(), Some("v1.2.3"));
        assert_eq!(base.commit.as_deref(), Some("abc123"));

        let local = &new_lock.dependencies["local"];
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
        let applied = ApplyResult { outcomes: vec![] };
        let new_lock = build(
            &graph,
            &applied,
            &LockFile::empty(),
            std::collections::BTreeMap::new(),
            Default::default(),
            &Default::default(),
        )
        .unwrap();

        let source = &new_lock.dependencies["base"];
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
        let old_lock = LockFile {
            version: LOCK_VERSION,
            dependencies: IndexMap::from([(
                local_source_name.clone(),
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
            )]),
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
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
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

        assert!(
            new_lock
                .dependencies
                .contains_key(local_source_name.as_str())
        );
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
        let old_lock = LockFile::empty();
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
        let old_lock = LockFile {
            version: LOCK_VERSION,
            dependencies: IndexMap::new(),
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
            provided_entries: Default::default(),
            yielded: Vec::new(),
            primary: None,
            dependency_model_aliases: IndexMap::new(),
            displaced_committed: IndexMap::new(),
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
