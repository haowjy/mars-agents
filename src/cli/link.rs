//! `mars link <target>` — add a managed target directory.
//!
//! `mars link <target>` adds the target to `settings.targets` and syncs, so the target gets what
//! a sync installs. With `--local` it adds the target to `mars.local.toml` instead, so only this
//! machine syncs it.
//! Use `mars unlink <target>` to remove a target.

use crate::diagnostic::{Diagnostic, DiagnosticCategory};
use crate::error::MarsError;
use crate::sync::{ConfigMutation, ResolutionMode, SyncOptions, SyncRequest};
use crate::types::managed_cmd;

use super::output;
use super::progress::TerminalProgress;
use crate::progress::ProgressSink;

/// Arguments for `mars link`.
#[derive(Debug, clap::Args)]
pub struct LinkArgs {
    /// Target directory to materialize (e.g. `.claude`).
    pub target: String,
    /// Same as `mars sync --force`: adopt colliding paths in every target and reset local edits
    /// to managed items in `.mars/`.
    #[arg(long)]
    pub force: bool,
    /// Add the target to `mars.local.toml`: this machine syncs it, and `mars.toml` and the
    /// committed `mars.lock` do not change.
    #[arg(long)]
    pub local: bool,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

/// Run `mars link`.
pub fn run(args: &LinkArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let parsed_target = super::target::normalize_target_name(&args.target)?;
    if let Some(retired) = mars_schema::retired::retired_target(&parsed_target) {
        return Err(MarsError::Link {
            target: retired.dir.to_string(),
            message: retired.message(&crate::types::managed_cmd(&format!(
                "mars unlink {}",
                retired.dir
            ))),
        });
    }
    let target_name = crate::config::migrations::link::normalize_link(&parsed_target).target;
    link_target(
        ctx,
        &target_name,
        args.force,
        args.local,
        args.host.host()?,
        json,
    )
}

fn link_target(
    ctx: &super::MarsContext,
    target_name: &str,
    force: bool,
    local_only: bool,
    host: Option<crate::sync::layers::HostRoot>,
    json: bool,
) -> Result<i32, MarsError> {
    let config_path = ctx.layout.manifest();
    if !config_path.exists() {
        return Err(MarsError::Link {
            target: target_name.to_string(),
            message: format!(
                "mars.toml not found at {} — run `{cmd}` first",
                ctx.layout.root().display(),
                cmd = managed_cmd("mars init"),
            ),
        });
    }

    let config = crate::config::load(&ctx.layout)?;
    let local = crate::config::load_local(&ctx.layout)?;
    let (settings_changed, local_changed) =
        crate::sync::mutation::link_changes(&config, &local, target_name, local_only);
    let in_project = crate::config::targets::project_targets(&config).contains(target_name);

    // A sync that names the target installs everything into it: files, native agents, hooks and
    // MCP servers.
    let progress = TerminalProgress::new(json);
    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: Some(ConfigMutation::LinkTarget {
            target: target_name.to_string(),
            local: local_only,
        }),
        options: SyncOptions {
            force,
            host,
            progress: Some(progress.shared()),
            ..SyncOptions::default()
        },
        recovery: Default::default(),
        lossiness_mode: crate::diagnostic::LossinessMode::Written,
    };
    let mut report = crate::sync::execute(ctx, &request)?;
    progress.clear();
    if !super::is_recognized_target(target_name) {
        report.diagnostics.push(Diagnostic {
            category: Some(DiagnosticCategory::Advisory),
            ..Diagnostic::warning(
                "target-unrecognized",
                format!(
                    "`{target_name}` is not a tool directory Mars knows, and it is managed anyway; if the name is a mistake, run `{}`",
                    managed_cmd(&format!("mars unlink {target_name}"))
                ),
            )
        });
    }
    let (synced, removed) = report
        .target_outcomes
        .iter()
        .find(|outcome| outcome.target == target_name)
        .map_or((0, 0), |outcome| {
            (outcome.items_synced, outcome.items_removed)
        });

    if json {
        let mut value = output::sync_report_json(&report);
        if let Some(object) = value.as_object_mut() {
            object.extend([
                ("target".to_string(), target_name.into()),
                (
                    "settings_updated".to_string(),
                    (settings_changed || local_changed).into(),
                ),
                ("local".to_string(), local_only.into()),
                ("synced".to_string(), synced.into()),
                ("removed".to_string(), removed.into()),
            ]);
        }
        output::print_json(&value);
    } else {
        if report.exit_code() == 0 {
            output::print_success(&format!(
                "managed target `{target_name}` (synced {synced}, removed {removed})"
            ));
        }
        if local_only && in_project {
            output::print_info(&format!(
                "mars.toml already links `{target_name}`: it stays a project target, shared with everyone"
            ));
        }
        output::print_sync_report(&report, false, false);
    }

    Ok(report.exit_code())
}
