use crate::diagnostic::DiagnosticCollector;
use crate::error::MarsError;
use crate::local_source;
use crate::model::ReaderIr;
use crate::sync::{SyncRequest, load_config, resolve_graph};
use crate::types::MarsContext;

pub fn read(
    ctx: &MarsContext,
    request: &SyncRequest,
    diag: &mut DiagnosticCollector,
    enforce_preparation_gate: bool,
) -> Result<ReaderIr, MarsError> {
    let loaded = load_config(ctx, request, diag)?;
    if enforce_preparation_gate {
        // A project's `min_mars_version` the running Mars doesn't meet stops here, before resolution.
        diag.fail_on_errors()?;
    }

    let mut resolved = resolve_graph(ctx, loaded, request, diag)?;

    let package_name = resolved
        .loaded
        .config
        .package
        .as_ref()
        .map(|p| p.name.as_str());
    let mut local_items = local_source::discover_local_items(&ctx.layout, package_name, diag)?;
    let managed_targets =
        crate::config::targets::managed_targets(&resolved.loaded.effective.project.settings);
    let (adopted_items, adopted_target_paths) = local_source::discover_adopted_target_agents(
        &ctx.layout,
        &managed_targets,
        &resolved.loaded.old_lock,
        &local_items,
        diag,
    );
    local_items.extend(adopted_items);

    if enforce_preparation_gate {
        diag.fail_on_errors()?;
    }
    crate::staging::materialize_prepared_graph(
        &mut resolved.graph,
        &resolved.loaded.effective,
        resolved.preparation.path(),
        diag,
    )?;

    Ok(ReaderIr {
        resolved,
        local_items,
        adopted_target_paths,
    })
}
