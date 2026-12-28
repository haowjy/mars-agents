//! `mars link <target>...` — add managed target directories.
//!
//! `mars link` adds the targets to `settings.targets` and syncs once, so each gets what a sync
//! installs. With `--local` it adds them to `mars.local.toml` instead, so only this machine syncs
//! them. Use `mars unlink` to remove a target.

use crate::diagnostic::{Diagnostic, DiagnosticCategory};
use crate::error::MarsError;
use crate::sync::{ConfigMutation, ResolutionMode, SyncOptions, SyncReport, SyncRequest};
use crate::types::managed_cmd;

use super::output;
use super::progress::TerminalProgress;
use crate::progress::ProgressSink;

/// Arguments for `mars link`.
#[derive(Debug, clap::Args)]
pub struct LinkArgs {
    /// Target directories to link, separated by spaces or commas: `claude codex`,
    /// `claude,codex`. A directory Mars doesn't know needs its dot: `.mytool`.
    #[arg(required = true, value_name = "TARGET")]
    pub targets: Vec<String>,
    /// Same as `mars sync --force`: adopt colliding paths in every target and reset local edits
    /// to managed items in `.mars/`.
    #[arg(long)]
    pub force: bool,
    /// Add the targets to `mars.local.toml`: this machine syncs them, and `mars.toml` and the
    /// committed `mars.lock` do not change.
    #[arg(long)]
    pub local: bool,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

/// Run `mars link`.
pub fn run(args: &LinkArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let linked = link(args, ctx, json)?;
    if json {
        output::print_json(&linked.json());
    } else {
        linked.print();
    }
    Ok(linked.report.exit_code())
}

/// A finished link, for the command that asked for it to print.
pub(super) struct Linked {
    pub report: SyncReport,
    pub targets: Vec<LinkedTarget>,
    settings_updated: bool,
    local: bool,
}

pub(super) struct LinkedTarget {
    pub directory: String,
    synced: usize,
    removed: usize,
    /// `--local` named a target `mars.toml` already links.
    stays_shared: bool,
}

pub(super) fn link(
    args: &LinkArgs,
    ctx: &super::MarsContext,
    json: bool,
) -> Result<Linked, MarsError> {
    let directories = super::target::linkable_directories(&args.targets, &ctx.layout)?;
    let host = args.host.host()?;
    let (config, local) = crate::config::load_config_with_local(&ctx.layout)?;
    let in_project = crate::config::targets::project_targets(&config);
    let settings_updated = directories.iter().any(|directory| {
        let (project, machine) =
            crate::sync::mutation::link_changes(&config, &local, directory, args.local);
        project || machine
    });

    // A sync that names a target installs everything into it: files, native agents, hooks and
    // MCP servers.
    let progress = TerminalProgress::new(json);
    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: Some(ConfigMutation::LinkTargets {
            targets: directories.clone(),
            local: args.local,
        }),
        options: SyncOptions {
            force: args.force,
            host,
            progress: Some(progress.shared()),
            ..SyncOptions::default()
        },
        recovery: Default::default(),
        lossiness_mode: crate::diagnostic::LossinessMode::Written,
    };
    let mut report = crate::sync::execute(ctx, &request)?;
    progress.clear();
    for directory in &directories {
        if !super::is_recognized_target(directory) {
            report.diagnostics.push(Diagnostic {
                category: Some(DiagnosticCategory::Advisory),
                ..Diagnostic::warning(
                    "target-unrecognized",
                    format!(
                        "`{directory}` is not a tool directory Mars knows, and it is managed anyway; if the name is a mistake, run `{}`",
                        managed_cmd(&format!("mars unlink {directory}"))
                    ),
                )
            });
        }
    }
    let targets = directories
        .into_iter()
        .map(|directory| {
            let outcome = report
                .target_outcomes
                .iter()
                .find(|outcome| outcome.target == directory);
            LinkedTarget {
                synced: outcome.map_or(0, |outcome| outcome.items_synced),
                removed: outcome.map_or(0, |outcome| outcome.items_removed),
                stays_shared: args.local && in_project.contains(&directory),
                directory,
            }
        })
        .collect();
    Ok(Linked {
        report,
        targets,
        settings_updated,
        local: args.local,
    })
}

impl Linked {
    pub(super) fn json(&self) -> serde_json::Value {
        let mut value = output::sync_report_json(&self.report);
        let count = |of: fn(&LinkedTarget) -> usize| self.targets.iter().map(of).sum::<usize>();
        let directories: Vec<&str> = self
            .targets
            .iter()
            .map(|target| target.directory.as_str())
            .collect();
        value["links"] = directories.as_slice().into();
        if let [only] = directories[..] {
            value["target"] = only.into();
        }
        value["settings_updated"] = self.settings_updated.into();
        value["local"] = self.local.into();
        value["synced"] = count(|target| target.synced).into();
        value["removed"] = count(|target| target.removed).into();
        value
    }

    pub(super) fn print(&self) {
        if self.report.exit_code() == 0 {
            for target in &self.targets {
                output::print_success(&format!(
                    "managed target `{}` (synced {}, removed {})",
                    target.directory, target.synced, target.removed
                ));
            }
        }
        for target in self.targets.iter().filter(|target| target.stays_shared) {
            output::print_info(&format!(
                "mars.toml already links `{}`: it stays a project target, shared with everyone",
                target.directory
            ));
        }
        output::print_sync_report(&self.report, false, false);
    }
}
