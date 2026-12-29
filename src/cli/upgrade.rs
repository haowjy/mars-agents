//! `mars upgrade` — upgrade dependencies to newest versions.

use crate::error::MarsError;
use crate::layout::RootKind;
use crate::sync::{DependencyUpsertChange, ResolutionMode, SyncOptions, SyncRequest};
use crate::types::SourceName;

use super::output;
use super::progress::TerminalProgress;
use crate::progress::ProgressSink;

/// Arguments for `mars upgrade`.
#[derive(Debug, clap::Args)]
pub struct UpgradeArgs {
    /// Specific dependencies to upgrade (default: all).
    pub names: Vec<String>,

    /// Bump direct dependency version constraints to resolved latest tags.
    #[arg(long)]
    pub bump: bool,

    /// Dry run — show what would change.
    #[arg(long)]
    pub diff: bool,

    /// Show per-item detail for every lossy field: dropped restrictions, approximate mappings, quiet ones, and launch-time fields handled by meridian at spawn.
    #[arg(long)]
    pub verbose: bool,

    /// Ignore package `requires-mars` version constraints.
    #[arg(long)]
    pub ignore_requires_mars: bool,

    /// Ignore package `requires-meridian` version constraints.
    #[arg(long)]
    pub ignore_requires_meridian: bool,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

/// Run `mars upgrade`.
pub fn run(args: &UpgradeArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let progress = TerminalProgress::new(json);
    let request = SyncRequest {
        resolution: ResolutionMode::Maximize {
            targets: args
                .names
                .iter()
                .map(|s| SourceName::from(s.as_str()))
                .collect(),
            bump: args.bump,
        },
        mutation: None,
        options: SyncOptions {
            dry_run: args.diff,
            preview_warnings: args.diff,
            ignore_requires_mars: args.ignore_requires_mars,
            ignore_requires_meridian: args.ignore_requires_meridian,
            host: args.host.host()?,
            progress: Some(progress.shared()),
            ..SyncOptions::default()
        },
        recovery: crate::sync::RecoveryPolicy::DeferOnUnreadable,
        lossiness_mode: if args.verbose {
            crate::diagnostic::LossinessMode::Verbose
        } else {
            crate::diagnostic::LossinessMode::Written
        },
    };

    let report = crate::sync::execute(ctx, &request)?;
    progress.clear();

    if args.bump && !json && report.exit_code() == 0 {
        print_bump_messages(&report.dependency_changes);
    }
    output::print_sync_report(&report, json, args.verbose);
    if !json && report.exit_code() == 0 && ctx.layout.kind() == RootKind::Project {
        let config = crate::config::load(&ctx.layout)?;
        if !crate::config::is_portable(&ctx.layout, &config) {
            output::print_info(&format!(
                "to keep mars.lock the same on every machine, set `min_mars_version = \"{}\"` in mars.toml: {}",
                mars_schema::config::PORTABLE_SINCE,
                mars_schema::diagnostic::doc_ref(
                    "config/mars-toml.md",
                    "Share mars.lock between machines"
                )
            ));
        }
    }

    Ok(report.exit_code())
}

fn print_bump_messages(changes: &[DependencyUpsertChange]) {
    for change in changes {
        if change.old_version == change.new_version {
            continue;
        }
        let from = change.old_version.as_deref().unwrap_or("latest");
        let to = change.new_version.as_deref().unwrap_or("latest");
        output::print_info(&format!(
            "bumped dependency `{}`: {from} -> {to}",
            change.name
        ));
    }
}

#[cfg(test)]
mod tests {
    use crate::cli::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_upgrade_diff() {
        let cli = Cli::try_parse_from(["mars", "upgrade", "--diff", "base"]).unwrap();
        let Command::Upgrade(args) = cli.command else {
            panic!("expected upgrade command");
        };
        assert!(args.diff);
        assert_eq!(args.names, vec!["base"]);
    }
}
