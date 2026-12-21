//! `mars override` — set a local dev override for a source.

use crate::error::MarsError;
use crate::sync::{ConfigMutation, ResolutionMode, SyncOptions, SyncRequest};
use crate::types::SourceName;

use super::output;
use super::progress::TerminalProgress;
use crate::progress::ProgressSink;

/// Arguments for `mars override`.
#[derive(Debug, clap::Args)]
pub struct OverrideArgs {
    /// Source name to override.
    pub source: String,

    /// Local path to use instead.
    #[arg(long)]
    pub path: std::path::PathBuf,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

/// Run `mars override`.
pub fn run(
    args: &OverrideArgs,
    ctx: &super::MarsContext,
    explicit_root: Option<&std::path::Path>,
    json: bool,
) -> Result<i32, MarsError> {
    let local_path = super::manifest_cli_path(&args.path, explicit_root, ctx.layout.root())?;
    let progress = TerminalProgress::new(json);
    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: Some(ConfigMutation::SetOverride {
            source_name: SourceName::from(args.source.as_str()),
            local_path: local_path.clone(),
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
        output::print_success(&format!(
            "override `{}` → {}",
            args.source,
            local_path.display()
        ));
    }
    output::print_sync_report(&report, json, true, false);

    Ok(if report.recovery_halt.is_some() { 2 } else { 0 })
}
