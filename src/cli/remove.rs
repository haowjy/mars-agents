//! `mars remove <dependency>` — remove a dependency from config and prune its items.

use crate::error::MarsError;
use crate::sync::{ConfigMutation, ResolutionMode, SyncOptions, SyncRequest};
use crate::types::SourceName;

use super::output;
use super::progress::TerminalProgress;
use crate::progress::ProgressSink;

/// Arguments for `mars remove`.
#[derive(Debug, clap::Args)]
pub struct RemoveArgs {
    /// Name of the source to remove.
    pub source: String,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

/// Run `mars remove`.
pub fn run(args: &RemoveArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let progress = TerminalProgress::new(json);
    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: Some(ConfigMutation::RemoveDependency {
            name: SourceName::from(args.source.as_str()),
        }),
        options: SyncOptions {
            host: args.host.host()?,
            progress: Some(progress.shared()),
            ..SyncOptions::default()
        },
        recovery: crate::sync::RecoveryPolicy::DeferOnUnreadable,
        lossiness_mode: crate::diagnostic::LossinessMode::Hidden,
    };
    let report = crate::sync::execute(ctx, &request)?;
    progress.clear();

    if !json && report.recovery_halt.is_none() {
        output::print_info(&format!("removed dependency `{}`", args.source));
    }

    output::print_sync_report(&report, json, true, false);

    Ok(if report.recovery_halt.is_some() { 2 } else { 0 })
}
