//! Skill variant layout indexing and projection helpers.
//!
//! Variants are internal to a skill tree. They do not create independent items;
//! this module only validates the `variants/` layout and exposes the harness
//! keys available for native skill projection and CLI annotation.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SkillVariantIndex {
    harnesses: BTreeMap<String, HarnessVariantIndex>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HarnessVariantIndex {
    has_harness_skill: bool,
    model_keys: Vec<String>,
}

impl SkillVariantIndex {
    pub fn is_empty(&self) -> bool {
        self.harnesses.is_empty()
    }

    pub fn harness_keys(&self) -> impl Iterator<Item = &str> {
        self.harnesses.keys().map(String::as_str)
    }

    pub fn annotation(&self) -> Option<String> {
        if self.is_empty() {
            None
        } else {
            Some(self.harness_keys().collect::<Vec<_>>().join(", "))
        }
    }
}

/// Index a skill's `variants/` tree and emit non-fatal layout diagnostics.
pub fn validate_skill_variants(
    skill_dir: &Path,
    skill_name: &str,
    diag: &mut DiagnosticCollector,
) -> SkillVariantIndex {
    let (index, warnings) = index_skill_variants(skill_dir);
    for warning in warnings {
        diag.warn(
            warning.code,
            format!("skill `{skill_name}`: {}", warning.message),
        );
    }
    index
}

/// Index a skill's `variants/` tree without emitting diagnostics.
pub fn index_skill_variants(skill_dir: &Path) -> (SkillVariantIndex, Vec<VariantLayoutWarning>) {
    let variants_dir = skill_dir.join("variants");
    if !variants_dir.is_dir() {
        return (SkillVariantIndex::default(), Vec::new());
    }

    let mut index = SkillVariantIndex::default();
    let mut warnings = Vec::new();
    let Ok(entries) = std::fs::read_dir(&variants_dir) else {
        warnings.push(VariantLayoutWarning::new(
            "skill-variants-read",
            format!("could not read {}", variants_dir.display()),
        ));
        return (index, warnings);
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-name",
                format!("variant path is not valid UTF-8: {}", path.display()),
            ));
            continue;
        };

        let Ok(file_type) = entry.file_type() else {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-read",
                format!("could not inspect {}", path.display()),
            ));
            continue;
        };

        if !file_type.is_dir() {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-layout",
                format!("ignoring non-directory entry under variants/: {name}"),
            ));
            continue;
        }

        if !is_known_harness_variant_key(&name) {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-unknown-harness",
                format!("unknown harness variant `{name}` under variants/"),
            ));
        }

        let harness_index = index_harness_variant(&path, &name, &mut warnings);
        index.harnesses.insert(name, harness_index);
    }

    (index, warnings)
}

fn index_harness_variant(
    harness_dir: &Path,
    harness_key: &str,
    warnings: &mut Vec<VariantLayoutWarning>,
) -> HarnessVariantIndex {
    let mut index = HarnessVariantIndex {
        has_harness_skill: harness_dir.join("SKILL.md").is_file(),
        model_keys: Vec::new(),
    };

    let Ok(entries) = std::fs::read_dir(harness_dir) else {
        warnings.push(VariantLayoutWarning::new(
            "skill-variant-read",
            format!("could not read {}", harness_dir.display()),
        ));
        return index;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-name",
                format!("variant path is not valid UTF-8: {}", path.display()),
            ));
            continue;
        };
        if name == "SKILL.md" {
            continue;
        }

        let Ok(file_type) = entry.file_type() else {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-read",
                format!("could not inspect {}", path.display()),
            ));
            continue;
        };

        if !file_type.is_dir() {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-layout",
                format!("ignoring non-directory entry under variants/{harness_key}/: {name}"),
            ));
            continue;
        }

        if path.join("SKILL.md").is_file() {
            index.model_keys.push(name);
        } else {
            warnings.push(VariantLayoutWarning::new(
                "skill-variant-missing-skill",
                format!("model variant variants/{harness_key}/{name}/ missing SKILL.md"),
            ));
        }
    }

    index.model_keys.sort();
    index
}

fn is_known_harness_variant_key(key: &str) -> bool {
    mars_schema::harness::parse(key).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantLayoutWarning {
    pub code: &'static str,
    pub message: String,
}

impl VariantLayoutWarning {
    fn new(code: &'static str, message: String) -> Self {
        Self { code, message }
    }
}

/// Path to a harness-level replacement document, when one exists.
fn harness_skill_variant_path(skill_dir: &Path, harness_key: &str) -> Option<PathBuf> {
    let path = skill_dir
        .join("variants")
        .join(harness_key)
        .join("SKILL.md");
    path.is_file().then_some(path)
}

/// The `SKILL.md` a harness is given, before its frontmatter is lowered.
pub(crate) struct SelectedSkill {
    pub content: String,
    /// The harness has a variant that cannot be read, so `content` is the base skill's.
    pub unreadable: Option<UnreadableVariant>,
}

pub(crate) struct UnreadableVariant {
    pub path: PathBuf,
    pub error: String,
}

/// The one choice between a skill's harness variant and its base `SKILL.md` (`base_content`), for
/// target copies, plugin trees, launch bundles and previews. A variant that cannot be read is
/// never used, not even as raw bytes: it would drop the base skill's restrictions.
pub(crate) fn select_skill(
    skill_dir: &Path,
    base_content: &str,
    harness_key: &str,
) -> Result<SelectedSkill, MarsError> {
    let base = |unreadable| SelectedSkill {
        content: base_content.to_owned(),
        unreadable,
    };
    let Some(path) = harness_skill_variant_path(skill_dir, harness_key) else {
        return Ok(base(None));
    };
    let bytes = fs::read(&path).map_err(|error| MarsError::io("read", &path, error))?;
    Ok(match mars_schema::skill::read_variant(&bytes) {
        Ok(_) => SelectedSkill {
            content: String::from_utf8(bytes).expect("read_variant takes only UTF-8"),
            unreadable: None,
        },
        Err(error) => base(Some(UnreadableVariant { path, error })),
    })
}

/// Project a canonical skill tree into a fresh directory (a plugin build). A harness projection copies the tree except
/// the top-level `variants/` subtree and renders `SKILL.md` for the harness; `None` keeps the full
/// tree. Returns `true` when bytes were written to `dest`, `false` when an existing tree was
/// already byte-identical and left untouched.
pub(crate) fn project_skill_for_target(
    source: &Path,
    dest: &Path,
    harness_variant_key: Option<&str>,
    kept_loadable: bool,
    diag: &mut crate::diagnostic::DiagnosticCollector,
    skill_name: &str,
) -> Result<bool, MarsError> {
    let native_projection = match harness_variant_key {
        Some(key) => Some(prepare_native_skill_projection(
            source,
            key,
            kept_loadable,
            None,
        )?),
        None => None,
    };
    let wrote = project_prepared_skill_for_target(source, dest, native_projection.as_ref())?;
    if let Some(projection) = &native_projection {
        projection.record_lossiness(skill_name, &[], diag);
    }
    Ok(wrote)
}

#[derive(Debug)]
pub(crate) struct SkillProjection {
    overrides: std::collections::BTreeMap<String, Vec<u8>>,
    expected_tree: crate::platform::fs::DirectoryTreeSnapshot,
    pub(crate) installed_checksum: crate::types::ContentHash,
    lossy_fields: Vec<crate::compiler::lossiness::LossyField>,
}

impl SkillProjection {
    /// What a target with no skill variants gets: every projected file of the canonical tree,
    /// `variants/` included, byte for byte.
    pub(crate) fn plain_with_ignores(
        source: &Path,
        item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
    ) -> Result<Self, MarsError> {
        let mut expected_tree = crate::platform::fs::DirectoryTreeSnapshot::new();
        let compiled = item_ignore
            .map(|meta| crate::fs::ignore::CompiledItemIgnore::for_installed(meta, source));
        collect_native_projection_hashes(
            source,
            source,
            &mut expected_tree,
            false,
            compiled.as_ref(),
        )?;
        let installed_checksum = crate::types::ContentHash::from(crate::hash::hash_file_manifest(
            expected_tree.file_hash_manifest_entries(),
        ));
        Ok(Self {
            overrides: BTreeMap::new(),
            expected_tree,
            installed_checksum,
            lossy_fields: Vec::new(),
        })
    }

    /// A copy with no files, for a skill whose `.mars` copy is gone.
    pub(crate) fn empty() -> Self {
        Self {
            overrides: BTreeMap::new(),
            expected_tree: crate::platform::fs::DirectoryTreeSnapshot::new(),
            installed_checksum: crate::types::ContentHash::from(crate::hash::hash_file_manifest(
                Vec::new(),
            )),
            lossy_fields: Vec::new(),
        }
    }

    /// Each file the target copy consists of, by path relative to the skill, with its content
    /// hash.
    pub(crate) fn files(&self) -> Vec<(String, String)> {
        self.expected_tree.file_hash_manifest_entries()
    }

    /// The bytes the projection writes at `rel_path` in place of the canonical file, if any.
    pub(crate) fn rendered(&self, rel_path: &str) -> Option<&[u8]> {
        self.overrides.get(rel_path).map(Vec::as_slice)
    }

    /// The text the projection writes at `rel_path`, from the canonical tree at `source` where it
    /// changes nothing.
    pub(crate) fn text(&self, rel_path: &str, source: &Path) -> Option<String> {
        match self.rendered(rel_path) {
            Some(bytes) => String::from_utf8(bytes.to_vec()).ok(),
            None => fs::read_to_string(source.join(rel_path)).ok(),
        }
    }

    /// Record what the projection leaves out. `concerns` are the lock records of the native
    /// copy: a projection the sync leaves as it was is news only under `--verbose`.
    pub(crate) fn record_lossiness(
        &self,
        skill_name: &str,
        concerns: &[crate::lock::RecordRef],
        diag: &mut crate::diagnostic::DiagnosticCollector,
    ) {
        diag.record_lossy_fields("skill", skill_name, &self.lossy_fields, concerns);
    }
}

/// `kept_loadable`: this copy leaves a `model-invocable: false` skill model-invocable
/// (`compiler::skills::kept_loadable`).
pub(crate) fn prepare_native_skill_projection(
    source: &Path,
    harness_key: &str,
    kept_loadable: bool,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Result<SkillProjection, MarsError> {
    let base = source.join("SKILL.md");
    let base_content =
        fs::read_to_string(&base).map_err(|error| MarsError::io("read", &base, error))?;
    let selected_content = select_skill(source, &base_content, harness_key)?.content;
    let lowered = lower_skill_content_for_harness(
        source,
        &base_content,
        &selected_content,
        harness_key,
        kept_loadable,
    );
    let lossy_fields = lowered
        .as_ref()
        .map(|lowered| lowered.lossy_fields.clone())
        .unwrap_or_default();

    let mut overrides =
        std::collections::BTreeMap::from([("SKILL.md".to_string(), selected_content.into_bytes())]);
    if let Some(lowered) = lowered {
        overrides.insert("SKILL.md".to_string(), lowered.bytes);
        for sibling in lowered.siblings {
            overrides.insert(sibling.rel_path, sibling.bytes);
        }
    }

    let mut expected_tree = crate::platform::fs::DirectoryTreeSnapshot::new();
    let compiled =
        item_ignore.map(|meta| crate::fs::ignore::CompiledItemIgnore::for_installed(meta, source));
    collect_native_projection_hashes(source, source, &mut expected_tree, true, compiled.as_ref())?;
    for (rel_path, bytes) in &overrides {
        expected_tree.insert_file_hash(rel_path.clone(), crate::hash::hash_bytes(bytes));
    }
    let installed_checksum = crate::types::ContentHash::from(crate::hash::hash_file_manifest(
        expected_tree.file_hash_manifest_entries(),
    ));

    Ok(SkillProjection {
        overrides,
        expected_tree,
        installed_checksum,
        lossy_fields,
    })
}

fn project_prepared_skill_for_target(
    source: &Path,
    dest: &Path,
    native_projection: Option<&SkillProjection>,
) -> Result<bool, MarsError> {
    let parent = dest.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|error| MarsError::io("create directory", parent, error))?;

    let tmp_dir = crate::fs::temp_dir_in(parent)?;
    if native_projection.is_some() {
        copy_dir_following_symlinks_excluding_top_level_variants(source, tmp_dir.path())?;
    } else {
        copy_dir_following_symlinks(source, tmp_dir.path())?;
    }

    if let Some(projection) = native_projection {
        for (rel_path, bytes) in &projection.overrides {
            let projected_path = tmp_dir.path().join(rel_path);
            if let Some(parent) = projected_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| MarsError::io("create directory", parent, error))?;
            }
            fs::write(&projected_path, bytes)
                .map_err(|error| MarsError::io("write", &projected_path, error))?;
        }
    }

    if dest.exists() && crate::platform::fs::directory_trees_content_equal(tmp_dir.path(), dest)? {
        return Ok(false);
    }
    let tmp_path = tmp_dir.keep();
    if let Err(error) = crate::platform::fs::replace_generated_dir(&tmp_path, dest) {
        let _ = crate::platform::fs::safe_remove(&tmp_path);
        return Err(error);
    }
    Ok(true)
}

pub(crate) fn emit_prepared_skill_lossiness_for_harness(
    authored_skill_dir: &Path,
    prepared_base_content: &str,
    harness_key: &str,
    kept_loadable: bool,
    skill_name: &str,
    diag: &mut crate::diagnostic::DiagnosticCollector,
) -> Result<(), MarsError> {
    let selected = select_skill(authored_skill_dir, prepared_base_content, harness_key)?;
    if let Some(lowered) = lower_skill_content_for_harness(
        authored_skill_dir,
        prepared_base_content,
        &selected.content,
        harness_key,
        kept_loadable,
    ) {
        diag.record_lossy_fields("skill", skill_name, &lowered.lossy_fields, &[]);
    }
    Ok(())
}

/// The `SKILL.md` a harness's copy of the skill in `skill_dir` holds. Its frontmatter leaves out
/// what else is installed (`kept_loadable`), so only the body is what every machine has.
pub(crate) fn native_skill_md(
    skill_dir: &Path,
    base_content: &str,
    harness_key: &str,
) -> Option<String> {
    let selected = select_skill(skill_dir, base_content, harness_key).ok()?;
    let content = &selected.content;
    match lower_skill_content_for_harness(skill_dir, base_content, content, harness_key, false) {
        Some(lowered) => String::from_utf8(lowered.bytes).ok(),
        None => Some(selected.content),
    }
}

/// `None` when there is no frontmatter to lower: the selected content is installed as it is.
fn lower_skill_content_for_harness(
    skill_dir: &Path,
    base_content: &str,
    selected_content: &str,
    harness_key: &str,
    kept_loadable: bool,
) -> Option<crate::compiler::lossiness::LoweredOutput> {
    use crate::compiler::skills::lower::lower_skill_for_harness;

    let harness = mars_schema::harness::parse(harness_key)?;
    let mut profile = mars_schema::skill::read(base_content).fields?;
    if !profile.has_frontmatter {
        return None;
    }
    let selected = mars_schema::frontmatter::parse(selected_content).ok()?;
    profile.model_invocable |= kept_loadable;
    Some(lower_skill_for_harness(
        harness,
        &profile,
        selected.body(),
        |path| fs::read_to_string(skill_dir.join(path)).ok(),
    ))
}

fn collect_native_projection_hashes(
    root: &Path,
    current: &Path,
    snapshot: &mut crate::platform::fs::DirectoryTreeSnapshot,
    skip_variants: bool,
    compiled: Option<&crate::fs::ignore::CompiledItemIgnore<'_>>,
) -> Result<(), MarsError> {
    for entry in
        fs::read_dir(current).map_err(|error| MarsError::io("read directory", current, error))?
    {
        let entry = entry.map_err(|error| MarsError::io("read directory", current, error))?;
        let path = entry.path();
        let rel = path.strip_prefix(root).expect("path is always under root");
        if skip_variants
            && rel
                .components()
                .next()
                .is_some_and(|component| component.as_os_str() == std::ffi::OsStr::new("variants"))
        {
            continue;
        }
        let rel_path = crate::fs::ignore::rel_posix(root, &path);
        let file_type = entry
            .file_type()
            .map_err(|error| MarsError::io("inspect", &path, error))?;
        let dir_hint = crate::fs::ignore::is_dir_hint(&path, file_type);
        if let Some(filter) = compiled
            && !filter.should_project(&rel_path, dir_hint)
        {
            continue;
        }
        let metadata =
            fs::metadata(&path).map_err(|error| MarsError::io("inspect", &path, error))?;
        if metadata.is_dir() {
            snapshot.insert_directory(rel_path);
            collect_native_projection_hashes(root, &path, snapshot, skip_variants, compiled)?;
        } else if metadata.is_file() {
            let bytes = fs::read(&path).map_err(|error| MarsError::io("read", &path, error))?;
            snapshot.insert_file_hash(rel_path, crate::hash::hash_bytes(&bytes));
        } else {
            return Err(unsupported_entry(&path));
        }
    }
    Ok(())
}

fn copy_dir_following_symlinks_excluding_top_level_variants(
    source: &Path,
    dest: &Path,
) -> Result<(), MarsError> {
    fs::create_dir_all(dest).map_err(|error| MarsError::io("create directory", dest, error))?;

    for entry in
        fs::read_dir(source).map_err(|error| MarsError::io("read directory", source, error))?
    {
        let entry = entry.map_err(|error| MarsError::io("read directory", source, error))?;
        if entry.file_name() == "variants" {
            continue;
        }
        copy_entry_following_symlinks(&entry.path(), &dest.join(entry.file_name()))?;
    }

    Ok(())
}

fn copy_dir_following_symlinks(source: &Path, dest: &Path) -> Result<(), MarsError> {
    fs::create_dir_all(dest).map_err(|error| MarsError::io("create directory", dest, error))?;

    for entry in
        fs::read_dir(source).map_err(|error| MarsError::io("read directory", source, error))?
    {
        let entry = entry.map_err(|error| MarsError::io("read directory", source, error))?;
        copy_entry_following_symlinks(&entry.path(), &dest.join(entry.file_name()))?;
    }

    Ok(())
}

fn copy_entry_following_symlinks(source: &Path, dest: &Path) -> Result<(), MarsError> {
    let metadata = fs::metadata(source).map_err(|error| {
        let operation = if source.is_symlink() {
            "follow symlink"
        } else {
            "inspect"
        };
        MarsError::io(operation, source, error)
    })?;

    if metadata.is_dir() {
        copy_dir_following_symlinks(source, dest)
    } else if metadata.is_file() {
        let content = fs::read(source).map_err(|error| MarsError::io("read", source, error))?;
        fs::write(dest, content).map_err(|error| MarsError::io("write", dest, error))?;
        let mode = crate::platform::fs::installed_mode(&metadata);
        crate::platform::fs::set_mode(dest, mode)?;
        Ok(())
    } else {
        Err(unsupported_entry(source))
    }
}

fn unsupported_entry(path: &Path) -> MarsError {
    MarsError::io(
        "read",
        path,
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "it is not a file, a directory or a link to one",
        ),
    )
}
