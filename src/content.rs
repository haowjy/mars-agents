//! Lookup for agent and skill content.
//!
//! Lookup reads the winner sync recorded in the primary root's lock and store; layer ranking
//! lives in `crate::layer::Layer::rank` and runs once at sync. When the winner's lock record is a
//! host's (`_provided-*`) and `--provided-root` is given, lookup reads that file from the bundle
//! in place so a host upgrade takes effect without a sync. Lookup falls back to `--provided-root`
//! only for a name no sync recorded (including host skills on targets that do not take provided
//! content, and projects not yet synced with the host).
//!
//! The user level's sync never includes a host, so no record there says whether the host won.
//! At the user level the bundle beats a recorded item whose layer `Layer::rank` puts after the
//! host's (its packages), as it does in a project's sync.
//!
//! The files under `.mars/` are whatever Mars version installed them, not authored package files:
//! every reader parses them with `mars_schema::agent::read` or `skill::read`.
//!
//! The user level claims only what its lock records: its folder can hold files it did not write
//! (an old home project's store, which shares `~/.mars`), while a project's `.mars/` is Mars's
//! alone. A root whose lock does not load is skipped whole, with a warning
//! ([`ContentRoots::warnings`]): its files without its renames would let a renamed name fall
//! through.
//!
//! Harness-specific skill variants resolve beside the selected skill, including when that skill
//! came from the provided root.
//!
//! A provided root is a host's bundle directory, read in place (`agents/<name>.md`,
//! `skills/<name>/SKILL.md`), under [`crate::provided::is_entry_name`], refusing a symlink
//! anywhere in the entry, and leaving out what the host excluded (`--exclude-provided`, by slug or
//! path as sync's exclusion reads it). Nothing from it is installed or recorded. A rename is read
//! from the lock, never from the file name: `<skill>__<provider>` and a package's own `a__b` look
//! the same on disk.

use crate::layout::Layout;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::diagnostic::Diagnostic;
use crate::error::{ConfigError, MarsError};
use mars_schema::item::ItemKind;
use mars_schema::names::ItemName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContentScope {
    Root,
    Provided,
}

impl ContentScope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Provided => "provided",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ContentRoot {
    layout: Layout,
    scope: ContentScope,
}

impl ContentRoot {
    pub(crate) fn mars_dir(&self) -> &Path {
        self.layout.store()
    }

    pub(crate) fn scope(&self) -> ContentScope {
        self.scope
    }
}

#[derive(Debug)]
pub(crate) struct ContentRoots {
    /// The primary root, when its lock loaded.
    root: Option<InstalledLayer>,
    /// The primary root's store, whether or not its lock loaded.
    primary_store: PathBuf,
    provided_root: Option<PathBuf>,
    /// The provided root's items the host left out.
    provided_exclude: Vec<ItemName>,
    /// Warnings emitted when loading the primary root's lock failed.
    warnings: Vec<Diagnostic>,
}

#[derive(Debug)]
struct InstalledLayer {
    root: ContentRoot,
    lock: crate::lock::LockFile,
    claims: Claims,
}

/// What the lock records beyond the store's files: collision renames of each original name,
/// which store paths a host won (read from `--provided-root` in place when given), and for the
/// user level, the set of paths its lock owns.
#[derive(Debug, Default)]
struct Claims {
    agents: BTreeMap<String, Vec<String>>,
    skills: BTreeMap<String, Vec<String>>,
    /// Store paths (an agent's `.md` or a skill's directory) whose lock winner is a host source
    /// (`_provided-*`).
    host: HashSet<PathBuf>,
    /// For the user level, whose sync never includes a host: store paths of layers ranked after
    /// the host's, which the bundle's copy beats.
    after_host: HashSet<PathBuf>,
    /// For the user level, the only paths it serves: what its lock records.
    only: Option<HashSet<PathBuf>>,
}

impl Claims {
    fn serves(&self, item: &Path) -> bool {
        self.only.as_ref().is_none_or(|only| only.contains(item))
    }
}

/// What a by-name lookup found: an agent's `.md` or a skill's `SKILL.md`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    Found(PathBuf),
    /// The first layer that claims the name has these collision renames of it and no copy.
    Renamed(Vec<String>),
    /// The last sync installed the host's copy, which the bundle now excludes or no longer ships.
    StaleHost,
    Missing,
}

impl Lookup {
    pub(crate) fn found(&self) -> Option<&Path> {
        match self {
            Self::Found(path) => Some(path),
            _ => None,
        }
    }

    /// The path, or the error for a `kind` named `name` that no layer has.
    pub(crate) fn require(self, kind: ItemKind, name: &str) -> Result<PathBuf, MarsError> {
        match self {
            Self::Found(path) => Ok(path),
            Self::Renamed(renamed) => Err(not_found(kind, name, &renamed)),
            Self::StaleHost => Err(stale_host_not_found(kind, name)),
            Self::Missing => Err(not_found(kind, name, &[])),
        }
    }
}

/// An agent or skill visible from the roots, with its source dependency when it came from a
/// lock (`None` for a provided item).
pub(crate) struct VisibleItem {
    pub(crate) scope: ContentScope,
    pub(crate) source: Option<String>,
    /// An agent's `.md` file or a skill's directory.
    pub(crate) disk_path: PathBuf,
}

pub(crate) struct VisibleItems {
    pub(crate) items: Vec<VisibleItem>,
    pub(crate) warnings: Vec<Diagnostic>,
}

/// The error for a `kind` named `name` that no layer has; `renamed` lists the collision
/// renames to use instead, if any.
pub(crate) fn not_found(kind: ItemKind, name: &str, renamed: &[String]) -> MarsError {
    let code = match (kind, renamed.is_empty()) {
        (ItemKind::Agent, true) => "agent_not_found",
        (ItemKind::Agent, false) => "agent_renamed",
        (_, true) => "skill_not_found",
        (_, false) => "skill_renamed",
    };
    MarsError::NotFound {
        code,
        message: not_found_message(kind, name, renamed),
    }
}

/// The error for a host-won `kind` named `name` that the bundle now excludes or no longer ships.
pub(crate) fn stale_host_not_found(kind: ItemKind, name: &str) -> MarsError {
    let code = match kind {
        ItemKind::Agent => "agent_not_found",
        _ => "skill_not_found",
    };
    MarsError::NotFound {
        code,
        message: stale_host_message(kind, name),
    }
}

/// [`stale_host_not_found`]'s text, for a caller that reports it as a warning.
pub(crate) fn stale_host_message(kind: ItemKind, name: &str) -> String {
    format!(
        "{kind} `{name}` not found: the last sync installed the host's copy, which is now \
         excluded or absent; run `mars sync` to update"
    )
}

/// [`not_found`]'s text, for a caller that reports it as a warning.
pub(crate) fn not_found_message(kind: ItemKind, name: &str, renamed: &[String]) -> String {
    if renamed.is_empty() {
        return format!("{kind} `{name}` not found");
    }
    format!(
        "{kind} `{name}` not found: more than one package defines it, so Mars renamed each: {}. \
         Use one of those names.",
        renamed.join(", ")
    )
}

impl ContentRoots {
    /// Fails when `provided_root` is not a directory: the host named its own bundle, so a
    /// missing one is the host's bug, not an empty layer. Fails too on exclusions without a
    /// provided root, which the global lookup flags cannot leave to clap.
    pub(crate) fn new(
        primary: &Layout,
        provided_root: Option<&Path>,
        provided_exclude: &[String],
    ) -> Result<Self, MarsError> {
        if provided_root.is_none() && !provided_exclude.is_empty() {
            return Err(ConfigError::Invalid {
                message: "--exclude-provided needs --provided-root".to_string(),
            }
            .into());
        }
        let provided_exclude = crate::provided::excluded_items(provided_exclude)?;
        let provided_root = provided_root
            .map(|root| {
                if root.is_dir() {
                    Ok(absolute_path(root))
                } else {
                    Err(ConfigError::Invalid {
                        message: format!("--provided-root {} is not a directory", root.display()),
                    })
                }
            })
            .transpose()?;

        let mut warnings = Vec::new();
        let primary_root = ContentRoot {
            layout: primary.clone(),
            scope: ContentScope::Root,
        };
        let root = match crate::lock::load(&primary_root.layout) {
            Ok(lock) => {
                let claims = Claims::read(&primary_root, &lock);
                Some(InstalledLayer {
                    root: primary_root,
                    lock,
                    claims,
                })
            }
            Err(err) => {
                warnings.push(Diagnostic::warning(
                    "content-skipped",
                    format!(
                        "skipping the agents and skills installed in {}: {err}",
                        primary_root.layout.root().display()
                    ),
                ));
                None
            }
        };

        Ok(Self {
            root,
            primary_store: primary.store().to_path_buf(),
            provided_root,
            provided_exclude,
            warnings,
        })
    }

    /// The installed layers skipped because their lock did not load, each a warning the caller
    /// shows with its result.
    pub(crate) fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }

    pub(crate) fn primary_mars_dir(&self) -> &Path {
        &self.primary_store
    }

    pub(crate) fn agent(&self, agent: &str) -> Lookup {
        self.lookup(ItemKind::Agent, agent)
    }

    pub(crate) fn skill(&self, skill: &str) -> Lookup {
        self.lookup(ItemKind::Skill, skill)
    }

    /// Reads the winner sync recorded in the primary root's lock and store. When that record is a
    /// host's (`_provided-*`) and `--provided-root` is given, reads the file from the bundle in
    /// place so a host upgrade takes effect without a sync. Falls back to `--provided-root` only
    /// for a name no sync recorded.
    fn lookup(&self, kind: ItemKind, name: &str) -> Lookup {
        if let Some(layer) = &self.root {
            let path = layer.root.mars_dir().join(entry_path(kind, name));
            let item = match kind {
                ItemKind::Agent => path.as_path(),
                _ => path.parent().expect("skill entry has a parent dir"),
            };
            let host_won = layer.claims.host.contains(item);
            if (host_won || layer.claims.after_host.contains(item))
                && let Some(entry) = self.provided_entry(kind, name)
            {
                return Lookup::Found(entry);
            }
            // Given a bundle, the store's copy of a host-won item is stale: a name the bundle
            // now excludes or lacks is not served from the store. Collision renames still answer
            // immediately; otherwise the caller needs `mars sync` to install any displaced package
            // copy or drop the stale record.
            let stale_host_copy = host_won && self.provided_root.is_some();
            if !stale_host_copy && path.is_file() && layer.claims.serves(item) {
                return Lookup::Found(path);
            }
            let renames = match kind {
                ItemKind::Agent => &layer.claims.agents,
                _ => &layer.claims.skills,
            };
            if let Some(renamed) = renames.get(name) {
                return Lookup::Renamed(renamed.clone());
            }
            if stale_host_copy {
                return Lookup::StaleHost;
            }
        }
        if let Some(path) = self.provided_entry(kind, name) {
            return Lookup::Found(path);
        }
        Lookup::Missing
    }

    /// The provided root's entry for `name`: an entry name the host did not exclude, and a
    /// regular agent file or a skill directory holding only directories and regular files, as
    /// `provide` would accept it.
    fn provided_entry(&self, kind: ItemKind, name: &str) -> Option<PathBuf> {
        let root = self.provided_root.as_deref()?;
        if !crate::provided::is_entry_name(name) {
            return None;
        }
        let item_path = match kind {
            ItemKind::Agent => format!("agents/{name}.md"),
            _ => format!("skills/{name}"),
        };
        if mars_schema::selection::excludes(&self.provided_exclude, name, &item_path) {
            return None;
        }
        let path = root.join(entry_path(kind, name));
        let is_entry = match kind {
            ItemKind::Agent => path.symlink_metadata().is_ok_and(|meta| meta.is_file()),
            _ => path.is_file() && is_plain_tree(path.parent()?),
        };
        is_entry.then_some(path)
    }

    /// Everything a by-name lookup reaches: each installed layer's locked items, then the
    /// provided root's entries, with [`Self::warnings`].
    pub(crate) fn visible_items(&self, kind: ItemKind) -> Result<VisibleItems, MarsError> {
        let mut items = Vec::new();

        if let Some(layer) = &self.root {
            let mars_dir = layer.root.mars_dir();
            for (dest_path, item) in layer.lock.canonical_flat_items() {
                if item.kind != kind {
                    continue;
                }
                let disk_path = dest_path.resolve(mars_dir);
                if !self.is_visible(kind, &disk_path) {
                    continue;
                }
                items.push(VisibleItem {
                    scope: layer.root.scope(),
                    source: Some(item.source.to_string()),
                    disk_path,
                });
            }
        }

        if let Some(provided_root) = &self.provided_root {
            for name in provided_names(&provided_root.join(kind_dir(kind)), kind)? {
                let disk_path = provided_root.join(kind_dir(kind)).join(match kind {
                    ItemKind::Agent => format!("{name}.md"),
                    _ => name.clone(),
                });
                if self.is_visible(kind, &disk_path) {
                    items.push(VisibleItem {
                        scope: ContentScope::Provided,
                        source: None,
                        disk_path,
                    });
                }
            }
        }

        Ok(VisibleItems {
            items,
            warnings: self.warnings.clone(),
        })
    }

    fn is_visible(&self, kind: ItemKind, disk_path: &Path) -> bool {
        let (name, entry) = match kind {
            ItemKind::Agent => (disk_path.file_stem(), disk_path.to_path_buf()),
            _ => (disk_path.file_name(), disk_path.join("SKILL.md")),
        };
        let Some(name) = name.and_then(|name| name.to_str()) else {
            return false;
        };
        self.lookup(kind, name).found() == Some(entry.as_path())
    }
}

impl Claims {
    /// Collision renames and host winners from the lock: an item at
    /// `<name><collision_suffix(source)>` with at least two in the lock is a collision rename,
    /// because sync renames every dependency on a collision and the consumer's own package keeps
    /// the bare name. Host records (`_provided-*`) redirect to `--provided-root` in place.
    fn read(root: &ContentRoot, lock: &crate::lock::LockFile) -> Self {
        let mut claims = Self::default();
        let mut owned = HashSet::new();
        let (mut agents, mut skills) = (BTreeMap::new(), BTreeMap::new());
        let user_level = root.layout.kind() == crate::layout::RootKind::User;
        let host_rank = crate::layer::Layer::Host.rank();
        for (dest_path, item) in lock.canonical_flat_items() {
            let disk_path = dest_path.resolve(root.mars_dir());
            if crate::layer::is_host(&item.source) {
                claims.host.insert(disk_path);
                continue;
            }
            if user_level && crate::layer::Layer::of(&item.source).rank() > host_rank {
                claims.after_host.insert(disk_path.clone());
            }
            owned.insert(disk_path);
            let by_name: &mut BTreeMap<String, Vec<String>> = match item.kind {
                ItemKind::Agent => &mut agents,
                ItemKind::Skill => &mut skills,
                _ => continue,
            };
            let renamed = dest_path.item_name(item.kind);
            let suffix = crate::sync::target::collision_suffix(&item.source);
            if let Some(original) = renamed.strip_suffix(&suffix)
                && !original.is_empty()
            {
                by_name
                    .entry(original.to_string())
                    .or_default()
                    .push(renamed);
            }
        }
        for (into, from) in [(&mut claims.agents, agents), (&mut claims.skills, skills)] {
            for (original, mut names) in from.into_iter().filter(|(_, names)| names.len() > 1) {
                names.sort();
                names.dedup();
                into.insert(original, names);
            }
        }
        if user_level {
            claims.only = Some(owned);
        }
        claims
    }
}

fn kind_dir(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Agent => "agents",
        _ => "skills",
    }
}

fn entry_path(kind: ItemKind, name: &str) -> PathBuf {
    match kind {
        ItemKind::Agent => Path::new("agents").join(format!("{name}.md")),
        _ => Path::new("skills").join(name).join("SKILL.md"),
    }
}

/// Whether `dir` is a real directory holding only directories and regular files: `provide`
/// refuses a skill with a symlink anywhere in it, so the in-place read does too.
fn is_plain_tree(dir: &Path) -> bool {
    // WalkDir follows a symlinked root, so the root is checked on its own.
    dir.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && walkdir::WalkDir::new(dir).into_iter().all(|entry| {
            entry.is_ok_and(|entry| entry.file_type().is_dir() || entry.file_type().is_file())
        })
}

/// The entry names under a provided root's `agents/` or `skills/`, sorted; none when the
/// directory is absent.
fn provided_names(kind_dir: &Path, kind: ItemKind) -> Result<Vec<String>, MarsError> {
    let mut names = Vec::new();
    if !kind_dir.is_dir() {
        return Ok(names);
    }
    for entry in std::fs::read_dir(kind_dir)? {
        let Ok(file_name) = entry?.file_name().into_string() else {
            continue;
        };
        let name = match kind {
            ItemKind::Agent => match file_name.strip_suffix(".md") {
                Some(stem) => stem.to_string(),
                None => continue,
            },
            _ => file_name,
        };
        if crate::provided::is_entry_name(&name) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn absolute_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = dunce::canonicalize(path) {
        return canonical;
    }
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn write_agent(root: &Path, name: &str) -> PathBuf {
        let path = root.join(".mars").join("agents").join(format!("{name}.md"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "# Agent").unwrap();
        dunce::canonicalize(path).unwrap()
    }

    fn write_skill(root: &Path, name: &str) -> PathBuf {
        let path = root
            .join(".mars")
            .join("skills")
            .join(name)
            .join("SKILL.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "# Skill").unwrap();
        dunce::canonicalize(path).unwrap()
    }

    fn locked_agent(name: &str, source: &str) -> String {
        format!(
            "[items.\"agent/{name}\"]\nsource = \"{source}\"\nkind = \"agent\"\n\
             source_checksum = \"sha256:a\"\n\
             [[items.\"agent/{name}\".outputs]]\ntarget_root = \".mars\"\n\
             dest_path = \"agents/{name}.md\"\nstate = \"installed\"\n\
             installed_checksum = \"sha256:a\"\n"
        )
    }

    /// Lookup reads the winner sync recorded: host-won items read from the bundle in place
    /// (returning missing when excluded), locked collision renames report `Renamed` without
    /// re-ranking the bundle over them, and unrecorded names (including a lone `a__b`) fall back
    /// to the bundle.
    #[test]
    fn lookup_reads_sync_winners_and_falls_back_only_for_unrecorded_names() {
        let temp = TempDir::new().unwrap();
        // Canonical, as the walk-up gives it: the expected paths are canonical (Windows 8.3 names).
        let primary = dunce::canonicalize(temp.path()).unwrap().join("primary");
        let provided = temp.path().join("provided");
        for name in [
            "hosted",
            "hosted__pkg-a",
            "hosted__pkg-b",
            "lone",
            "dup__pkg-a",
            "dup__pkg-b",
            "solo__pkg-a",
        ] {
            write_agent(&primary, name);
        }
        write_skill(&primary, "sessions__meridian");
        fs::write(
            primary.join("mars.lock"),
            format!(
                "version = 3\n{}{}{}{}{}{}{}",
                locked_agent("hosted", "_provided-meridian"),
                locked_agent("hosted__pkg-a", "pkg-a"),
                locked_agent("hosted__pkg-b", "pkg-b"),
                locked_agent("lone", "_provided-meridian"),
                locked_agent("dup__pkg-a", "pkg-a"),
                locked_agent("dup__pkg-b", "pkg-b"),
                locked_agent("solo__pkg-a", "pkg-a"),
            ),
        )
        .unwrap();
        let provided_hosted = write_agent(&provided, "hosted");
        let _provided_dup = write_agent(&provided, "dup");
        let provided_solo = write_agent(&provided, "solo");
        let provided_sessions = write_skill(&provided, "sessions");
        // The provided root has the bundle layout, not a `.mars` store.
        let provided_root = provided.join(".mars");

        let roots =
            ContentRoots::new(&Layout::project(&primary), Some(&provided_root), &[]).unwrap();

        assert_eq!(
            roots.agent("hosted"),
            Lookup::Found(provided_hosted.clone())
        );
        assert_eq!(
            roots.agent("dup"),
            Lookup::Renamed(vec!["dup__pkg-a".into(), "dup__pkg-b".into()])
        );
        assert_eq!(roots.agent("solo"), Lookup::Found(provided_solo));
        assert_eq!(roots.skill("sessions"), Lookup::Found(provided_sessions));
        let listed: Vec<PathBuf> = roots
            .visible_items(ItemKind::Agent)
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.disk_path)
            .collect();
        assert!(listed.contains(&provided_hosted));
        assert!(!listed.contains(&primary.join(".mars/agents/hosted.md")));

        // When the host excludes (or no longer has) a name it won, the stale store copy is never
        // served: `hosted` reports its collision renames, `lone` tells the caller to run
        // `mars sync`, and `solo` (not won by the host) is missing.
        let excluded = ContentRoots::new(
            &Layout::project(&primary),
            Some(&provided_root),
            &["hosted".to_string(), "solo".to_string()],
        )
        .unwrap();
        assert_eq!(
            excluded.agent("hosted"),
            Lookup::Renamed(vec!["hosted__pkg-a".into(), "hosted__pkg-b".into()])
        );
        assert_eq!(excluded.agent("lone"), Lookup::StaleHost);
        assert_eq!(excluded.agent("solo"), Lookup::Missing);

        // Without a bundle, the host-won store copy is what sync installed.
        let unbundled = ContentRoots::new(&Layout::project(&primary), None, &[]).unwrap();
        assert_eq!(
            unbundled.agent("hosted"),
            Lookup::Found(primary.join(".mars/agents/hosted.md"))
        );
    }

    /// The user level's sync never includes a host, so the bundle beats its packages there and
    /// loses to its own items, in `Layer::rank` order.
    #[test]
    fn user_level_packages_yield_to_the_bundle_and_its_own_items_do_not() {
        let temp = TempDir::new().unwrap();
        let home = dunce::canonicalize(temp.path()).unwrap().join("home");
        let provided = temp.path().join("provided");
        write_agent(&home, "explorer");
        let own = write_agent(&home, "mine");
        write_agent(&home, "pkg-only");
        fs::write(
            home.join(".mars/mars.lock"),
            format!(
                "version = 3\n{}{}{}",
                locked_agent("explorer", "pkg"),
                locked_agent("mine", "_self"),
                locked_agent("pkg-only", "pkg"),
            ),
        )
        .unwrap();
        let provided_explorer = write_agent(&provided, "explorer");
        write_agent(&provided, "mine");
        let roots = ContentRoots::new(
            &Layout::user(home.join(".mars")),
            Some(&provided.join(".mars")),
            &[],
        )
        .unwrap();

        assert_eq!(roots.agent("explorer"), Lookup::Found(provided_explorer));
        assert_eq!(roots.agent("mine"), Lookup::Found(own));
        assert_eq!(
            roots.agent("pkg-only"),
            Lookup::Found(home.join(".mars/agents/pkg-only.md"))
        );
    }
}
