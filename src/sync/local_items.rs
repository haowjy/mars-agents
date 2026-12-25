//! Project-local (`_self`) items joining the dependency target state.
//!
//! A consumer's `.mars-src/`, or a package repo's own items, never pass through the resolver:
//! they are folded into the target state here after `select_and_yield` has already dropped any
//! worse-ranked layer's item at the same name. A local item whose destination exists and is not
//! Mars-owned is blocked (agents, skills) or skipped (hooks) rather than overwritten.

use std::path::Path;

use mars_schema::item::ItemKind;

use super::{LoadedConfig, ResolvedState, SyncRequest};
use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::hash;
use crate::local_source::{LocalDiscoveredItem, LocalItemContent};
use crate::lock::{CANONICAL_TARGET_ROOT, ItemId, LockIndex};
use crate::sync::target::{self, RenamableKind, TargetItem, TargetState, default_dest_path};
use crate::types::{ContentHash, MarsContext, SourceName, SourceOrigin};

/// Fold every discovered local item into `target_state`.
pub(super) fn merge_local_items(
    ctx: &MarsContext,
    resolved: &ResolvedState,
    local_items: &[LocalDiscoveredItem],
    request: &SyncRequest,
    target_state: &mut TargetState,
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    // The ignore rules below ask `git` about the whole project.
    if local_items.is_empty() {
        return Ok(());
    }
    let local_ignore_base = crate::fs::ignore::resolve_ignore_base_root(ctx.layout.root(), None);
    let local_filter = crate::fs::TreeIgnoreFilter::for_package(ctx.layout.root());
    let merge = LocalMerge {
        ctx,
        resolved,
        request,
        local_source_name: SourceOrigin::LocalPackage.to_string().into(),
        owns: LockIndex::new(&resolved.loaded.old_lock),
        ignore_base: local_ignore_base,
        filter: local_filter,
    };
    let managed_targets =
        crate::config::targets::managed_targets(&resolved.loaded.effective.project.settings);
    let mcp_targets = target::mcp_config_targets(&managed_targets);
    let present_hosts: Vec<&str> = resolved
        .graph
        .order
        .iter()
        .filter_map(|source| crate::layer::host_name(source.as_str()))
        .collect();
    for item in local_items {
        if !present_hosts.is_empty() {
            target::check_reserved_host_suffix(
                (
                    item.discovered.id.kind,
                    crate::lock::CANONICAL_TARGET_ROOT.to_string(),
                    item.discovered.id.name.to_string(),
                ),
                merge.local_source_name.as_str(),
                &present_hosts,
                &mut Vec::new(),
                diag,
            );
        }
        match &item.content {
            LocalItemContent::Mcp(mcp) => {
                let authored_dir = mcp.server_dir().to_path_buf();
                let staged_dir = if mcp.uses_dir_token() {
                    crate::staging::materialize_local_dir(
                        ctx.layout.root(),
                        &item.root,
                        &authored_dir,
                        resolved.preparation.path(),
                        &format!("mcp:{}", mcp.name),
                        &merge.filter,
                    )?
                } else {
                    authored_dir.clone()
                };
                target_state.select_mcp(
                    mcp.as_ref().clone(),
                    &mcp_targets,
                    staged_dir,
                    authored_dir,
                    merge.ignore_base.clone(),
                );
            }
            LocalItemContent::Hook(hook) => {
                merge.hook(&item.root, hook, &managed_targets, target_state, diag)?;
            }
            _ => merge.item(item, target_state, diag)?,
        }
    }
    Ok(())
}

struct LocalMerge<'a> {
    ctx: &'a MarsContext,
    resolved: &'a ResolvedState,
    request: &'a SyncRequest,
    local_source_name: SourceName,
    owns: LockIndex<'a>,
    ignore_base: std::path::PathBuf,
    filter: crate::fs::TreeIgnoreFilter,
}

impl LocalMerge<'_> {
    fn loaded(&self) -> &LoadedConfig {
        &self.resolved.loaded
    }

    fn hook(
        &self,
        source_root: &Path,
        hook: &crate::compiler::hooks::ParsedHookItem,
        managed_targets: &[String],
        target_state: &mut TargetState,
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        target_state.accept_hook(hook);
        let staged_dir = crate::staging::materialize_local_dir(
            self.ctx.layout.root(),
            source_root,
            &hook.hook_dir,
            self.resolved.preparation.path(),
            &format!("hook:{}", hook.def.name),
            &self.filter,
        )?;
        let ignore_meta = target::build_item_ignore_meta(
            ItemKind::Hook,
            &staged_dir,
            &hook.hook_dir,
            &self.ignore_base,
            false,
        )?;
        for (target_name, dest_path, target_item) in target::hook_target_items(
            hook,
            &staged_dir,
            &self.local_source_name,
            managed_targets,
            ignore_meta.as_ref(),
        )? {
            target_state.select_hook(&target_name, &target_item, hook.clone());
            let disk_path = dest_path.resolve(self.ctx.layout.store());
            if !self
                .owns
                .contains_installed_output(CANONICAL_TARGET_ROOT, &dest_path)
                && disk_path.symlink_metadata().is_ok()
            {
                diag.warn(
                    "unmanaged-collision",
                    format!(
                        "local hook `{}` collides with unmanaged path `{dest_path}` — leaving existing content untouched. \
                         Move it out of `{}` and sync again to install the local hook (`--force` does not replace it)",
                        hook.def.name,
                        self.ctx.layout.store_label(),
                    ),
                );
                continue;
            }
            target_state.items.insert(dest_path, target_item);
        }
        Ok(())
    }

    /// A local agent or skill.
    fn item(
        &self,
        item: &LocalDiscoveredItem,
        target_state: &mut TargetState,
        diag: &mut DiagnosticCollector,
    ) -> Result<(), MarsError> {
        let kind = item.discovered.id.kind;
        let is_flat_skill =
            kind == ItemKind::Skill && item.discovered.source_path == Path::new(".");
        let excluded_paths = if is_flat_skill {
            let mut targets =
                crate::config::targets::managed_targets(&self.loaded().effective.project.settings);
            targets.extend(
                self.loaded()
                    .old_lock
                    .items
                    .values()
                    .flat_map(|item| item.outputs.iter().map(|output| output.target_root.clone())),
            );
            targets.extend(self.loaded().carried.recorded_targets());
            targets.extend(self.loaded().dropped.recorded_targets());
            targets.sort();
            targets.dedup();
            crate::local_source::flat_skill_excluded_paths(
                &self.ctx.layout,
                &item.disk_path(),
                &targets,
            )?
        } else {
            Vec::new()
        };
        let item_key = format!("{}:{}", kind, item.discovered.id.name);
        let source_path = crate::staging::materialize_local_prepared(
            self.ctx.layout.root(),
            item,
            &self.loaded().effective.project.skills,
            self.resolved.preparation.path(),
            &item_key,
            &excluded_paths,
            &self.filter,
        )?;
        let source_hash = if is_flat_skill {
            ContentHash::from(hash::compute_skill_hash_filtered(
                &source_path,
                crate::fs::FLAT_SKILL_EXCLUDED_TOP_LEVEL,
            )?)
        } else {
            ContentHash::from(hash::compute_hash(&source_path, kind)?)
        };
        if kind == ItemKind::Agent
            && let Err(message) =
                crate::target::validate_agent_filename(item.discovered.id.name.as_str())
        {
            diag.error_with_category(
                "invalid-agent-filename",
                format!("{message}; skipping local agent"),
                crate::diagnostic::DiagnosticCategory::Validation,
            );
            return Ok(());
        }
        let dest_path = default_dest_path(
            RenamableKind::of(kind).expect("local items are agents, skills or bootstrap docs"),
            item.discovered.id.name.as_str(),
        );

        let disk_path = dest_path.resolve(self.ctx.layout.store());
        let unowned_collision = !self
            .owns
            .contains_installed_output(CANONICAL_TARGET_ROOT, &dest_path)
            && disk_path.symlink_metadata().is_ok();
        let adoptable = unowned_collision
            && force_adoptable_self_destination(&disk_path, self.ctx.layout.store(), kind);
        if unowned_collision && !(self.request.options.force && adoptable) {
            let guidance = if adoptable {
                format!(
                    "use `{}` to replace and adopt this regular destination",
                    self.ctx.layout.cmd("sync --force")
                )
            } else {
                "relocate the destination and retry sync (force cannot adopt symlinks or wrong-shaped paths)".to_string()
            };
            return Err(MarsError::Source {
                source_name: self.local_source_name.to_string(),
                message: format!(
                    "selected self {} `{}` from `{}` is blocked by unmanaged destination `{}`; {guidance}",
                    kind,
                    item.discovered.id.name,
                    item.disk_path().display(),
                    disk_path.display(),
                ),
            });
        }
        if self.request.options.force && adoptable {
            let action = if self.request.options.dry_run {
                "would replace and adopt"
            } else {
                "will replace and adopt"
            };
            diag.warn(
                "self-adopt",
                format!(
                    "selected self {} `{}` {action} existing canonical destination `{}`",
                    kind,
                    item.discovered.id.name,
                    disk_path.display()
                ),
            );
        }

        let ignore_meta = crate::sync::target::build_item_ignore_meta(
            kind,
            &source_path,
            &item.disk_path(),
            &self.ignore_base,
            is_flat_skill,
        )?;
        target_state.items.insert(
            dest_path.clone(),
            TargetItem {
                id: ItemId {
                    kind,
                    name: item.discovered.id.name.clone(),
                },
                source_name: self.local_source_name.clone(),
                source_path,
                dest_path,
                source_hash,
                is_flat_skill,
                rewritten_content: None,
                ignore_meta,
            },
        );
        Ok(())
    }
}

pub(super) fn force_adoptable_self_destination(
    path: &Path,
    mars_dir: &Path,
    kind: ItemKind,
) -> bool {
    let Some(relative) = path.strip_prefix(mars_dir).ok() else {
        return false;
    };
    let Ok(root_metadata) = mars_dir.symlink_metadata() else {
        return false;
    };
    if root_metadata.file_type().is_symlink() {
        return false;
    }
    let mut current = mars_dir.to_path_buf();
    for component in relative.components() {
        current.push(component.as_os_str());
        let Ok(metadata) = current.symlink_metadata() else {
            break;
        };
        if metadata.file_type().is_symlink() {
            return false;
        }
    }
    match path.symlink_metadata() {
        Ok(metadata) => match kind {
            ItemKind::Agent => metadata.is_file(),
            ItemKind::Skill => metadata.is_dir(),
            _ => false,
        },
        Err(_) => false,
    }
}
