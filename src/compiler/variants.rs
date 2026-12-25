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
pub fn harness_skill_variant_path(skill_dir: &Path, harness_key: &str) -> Option<PathBuf> {
    let path = skill_dir
        .join("variants")
        .join(harness_key)
        .join("SKILL.md");
    path.is_file().then_some(path)
}

/// Project a canonical skill tree into a fresh directory (a plugin build), after the caller has
/// emitted the base skill's schema diagnostics once. A harness projection copies the tree except
/// the top-level `variants/` subtree and renders `SKILL.md` for the harness; `None` keeps the full
/// tree. Returns `true` when bytes were written to `dest`, `false` when an existing tree was
/// already byte-identical and left untouched.
pub(crate) fn project_skill_for_target_with_checked_schema(
    source: &Path,
    dest: &Path,
    harness_variant_key: Option<&str>,
    kept_loadable: bool,
    diag: &mut crate::diagnostic::DiagnosticCollector,
    skill_name: &str,
) -> Result<bool, MarsError> {
    let native_projection = match harness_variant_key {
        Some(key) => Some(prepare_native_skill_projection_impl(
            source,
            key,
            kept_loadable,
            diag,
            skill_name,
            false,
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
    /// What a target with no skill variants gets: every non-ignored file of the canonical tree,
    /// `variants/` included, byte for byte.
    pub(crate) fn plain_with_ignores(
        source: &Path,
        item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
    ) -> Result<Self, MarsError> {
        let mut expected_tree = crate::platform::fs::DirectoryTreeSnapshot::new();
        let compiled = item_ignore.map(|meta| (meta, meta.compile_rules(source)));
        let filter = compiled.as_ref().map(|(m, r)| (*m, r));
        collect_native_projection_hashes(source, source, &mut expected_tree, false, filter)?;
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
pub(crate) fn prepare_native_skill_projection_with_ignores(
    source: &Path,
    harness_key: &str,
    kept_loadable: bool,
    diag: &mut crate::diagnostic::DiagnosticCollector,
    skill_name: &str,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Result<SkillProjection, MarsError> {
    prepare_native_skill_projection_impl(
        source,
        harness_key,
        kept_loadable,
        diag,
        skill_name,
        true,
        item_ignore,
    )
}

fn prepare_native_skill_projection_impl(
    source: &Path,
    harness_key: &str,
    kept_loadable: bool,
    diag: &mut crate::diagnostic::DiagnosticCollector,
    skill_name: &str,
    emit_schema_diags: bool,
    item_ignore: Option<&crate::fs::ignore::InstalledItemIgnore>,
) -> Result<SkillProjection, MarsError> {
    let selected_skill =
        harness_skill_variant_path(source, harness_key).unwrap_or_else(|| source.join("SKILL.md"));
    let selected_content = fs::read_to_string(&selected_skill)?;
    let lowered = lower_skill_content_for_harness(
        source,
        &fs::read_to_string(source.join("SKILL.md"))?,
        &selected_content,
        harness_key,
        kept_loadable,
        skill_name,
        diag,
        emit_schema_diags,
    )?;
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
    let compiled = item_ignore.map(|meta| (meta, meta.compile_rules(source)));
    let filter = compiled.as_ref().map(|(m, r)| (*m, r));
    collect_native_projection_hashes(source, source, &mut expected_tree, true, filter)?;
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
    fs::create_dir_all(parent)?;

    let tmp_dir = tempfile::TempDir::new_in(parent)?;
    if native_projection.is_some() {
        copy_dir_following_symlinks_excluding_top_level_variants(source, tmp_dir.path())?;
    } else {
        copy_dir_following_symlinks(source, tmp_dir.path())?;
    }

    if let Some(projection) = native_projection {
        for (rel_path, bytes) in &projection.overrides {
            let projected_path = tmp_dir.path().join(rel_path);
            if let Some(parent) = projected_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(projected_path, bytes)?;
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
    let selected_content = match harness_skill_variant_path(authored_skill_dir, harness_key) {
        Some(path) => fs::read_to_string(path)?,
        None => prepared_base_content.to_owned(),
    };
    if let Some(lowered) = lower_skill_content_for_harness(
        authored_skill_dir,
        prepared_base_content,
        &selected_content,
        harness_key,
        kept_loadable,
        skill_name,
        diag,
        true,
    )? {
        diag.record_lossy_fields("skill", skill_name, &lowered.lossy_fields, &[]);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn lower_skill_content_for_harness(
    skill_dir: &Path,
    base_content: &str,
    selected_content: &str,
    harness_key: &str,
    kept_loadable: bool,
    skill_name: &str,
    diag: &mut crate::diagnostic::DiagnosticCollector,
    emit_schema_diags: bool,
) -> Result<Option<crate::compiler::lossiness::LoweredOutput>, MarsError> {
    use crate::compiler::skills::lower::lower_skill_for_harness;

    let Some(harness) = mars_schema::harness::parse(harness_key) else {
        return Ok(None);
    };
    let Some(mut profile) = mars_schema::skill::read(base_content).fields else {
        return Ok(None);
    };

    if !profile.has_frontmatter {
        return Ok(None);
    }

    let selected_fm = match mars_schema::frontmatter::parse(selected_content) {
        Ok(fm) => fm,
        Err(e) => {
            let fallback = if emit_schema_diags {
                "; raw fallback used"
            } else {
                ""
            };
            diag.error_with_category(
                "skill-schema-error",
                format!(
                    "skill `{skill_name}` selected variant frontmatter is malformed{fallback}: {e}"
                ),
                crate::diagnostic::DiagnosticCategory::Validation,
            );
            return Ok(None);
        }
    };
    profile.model_invocable |= kept_loadable;
    Ok(Some(lower_skill_for_harness(
        harness,
        &profile,
        selected_fm.body(),
        |path| fs::read_to_string(skill_dir.join(path)).ok(),
    )))
}

fn collect_native_projection_hashes(
    root: &Path,
    current: &Path,
    snapshot: &mut crate::platform::fs::DirectoryTreeSnapshot,
    skip_variants: bool,
    ignore_filter: Option<(
        &crate::fs::ignore::InstalledItemIgnore,
        &mars_schema::ignore::IgnoreRules,
    )>,
) -> Result<(), MarsError> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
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
        let rel_path = rel
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let file_type = entry.file_type()?;
        let is_dir_hint = file_type.is_dir()
            || (file_type.is_symlink() && fs::metadata(&path).is_ok_and(|m| m.is_dir()));
        if let Some((item_ignore, rules)) = ignore_filter {
            if is_dir_hint {
                if item_ignore.is_ignored_dir(rules, &rel_path) {
                    continue;
                }
            } else if item_ignore.is_ignored_file(rules, &rel_path) {
                continue;
            }
        }
        let metadata = fs::metadata(&path)?;
        if metadata.is_dir() {
            snapshot.insert_directory(rel_path);
            collect_native_projection_hashes(root, &path, snapshot, skip_variants, ignore_filter)?;
        } else if metadata.is_file() {
            snapshot.insert_file_hash(rel_path, crate::hash::hash_bytes(&fs::read(path)?));
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unsupported filesystem entry: {}", path.display()),
            )
            .into());
        }
    }
    Ok(())
}

fn copy_dir_following_symlinks_excluding_top_level_variants(
    source: &Path,
    dest: &Path,
) -> Result<(), MarsError> {
    fs::create_dir_all(dest)?;

    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if entry.file_name() == "variants" {
            continue;
        }
        copy_entry_following_symlinks(&entry.path(), &dest.join(entry.file_name()))?;
    }

    Ok(())
}

fn copy_dir_following_symlinks(source: &Path, dest: &Path) -> Result<(), MarsError> {
    fs::create_dir_all(dest)?;

    for entry in fs::read_dir(source)? {
        let entry = entry?;
        copy_entry_following_symlinks(&entry.path(), &dest.join(entry.file_name()))?;
    }

    Ok(())
}

fn copy_entry_following_symlinks(source: &Path, dest: &Path) -> Result<(), MarsError> {
    let metadata = match fs::metadata(source) {
        Ok(m) => m,
        Err(e) => {
            if source.symlink_metadata()?.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("broken symlink in source tree: {}", source.display()),
                )
                .into());
            }
            return Err(e.into());
        }
    };

    if metadata.is_dir() {
        copy_dir_following_symlinks(source, dest)
    } else if metadata.is_file() {
        let content = fs::read(source)?;
        fs::write(dest, content)?;
        let mode = crate::platform::fs::installed_mode(&metadata);
        crate::platform::fs::set_mode(dest, mode)?;
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("unsupported filesystem entry: {}", source.display()),
        )
        .into())
    }
}
