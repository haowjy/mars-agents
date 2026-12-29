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

    // Read before resolution, which decides what the project's `[package.agents]` changes.
    let package = loaded.config.package.as_ref();
    let mut local_items = local_source::discover_local_items(
        &ctx.layout,
        package.map(|package| package.name.as_str()),
        diag,
    )?;
    let own_package = package
        .filter(|package| !package.agents.is_empty())
        .map(|package| local_source::own_package_facts(package, &local_items));
    let mut resolved = resolve_graph(ctx, loaded, own_package, request, diag)?;

    // Only a target `mars.toml` names: a file in a local-only target is this machine's, and
    // adopting it would carry it into the project's targets and `mars.lock`.
    let project_targets = crate::config::targets::project_targets(&resolved.loaded.config);
    let adopt_from: Vec<String> =
        crate::config::targets::managed_targets(&resolved.loaded.effective.project.settings)
            .into_iter()
            .filter(|target| project_targets.contains(target))
            .collect();
    let (adopted_items, adopted_target_paths) = local_source::discover_adopted_target_agents(
        &ctx.layout,
        &adopt_from,
        &resolved.loaded.old_lock.installed,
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
