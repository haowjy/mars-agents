//! `mars rename` — rename a managed item.

use crate::error::MarsError;
use crate::sync::target::default_dest_path;
use crate::sync::{ConfigMutation, ResolutionMode, SyncOptions, SyncRequest};
use crate::types::DestPath;

use super::output;
use super::progress::TerminalProgress;
use crate::progress::ProgressSink;

/// Arguments for `mars rename`.
#[derive(Debug, clap::Args)]
pub struct RenameArgs {
    /// Current item path (e.g., agents/coder.md).
    pub from: String,
    /// New name (e.g., base-coder), or a path that ends in it (agents/base-coder.md).
    pub to: String,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

/// Run `mars rename`.
pub fn run(args: &RenameArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let read = crate::lock::load_shared(&ctx.layout, crate::lock::OnCorrupt::Fail)?;

    // Validate `from` is a managed item
    let from_dest = DestPath::new(&args.from).map_err(|e| MarsError::Source {
        source_name: "rename".to_string(),
        message: format!("invalid path `{}`: {e}", args.from),
    })?;
    // The project's own item of that name, even where this machine has another layer's in its place.
    let Some(locked_item) = read
        .shared
        .find_canonical(&from_dest)
        .or_else(|| read.lock.installed.find_canonical(&from_dest))
    else {
        return Err(MarsError::Source {
            source_name: "rename".to_string(),
            message: format!("`{}` is not a managed item", args.from),
        });
    };
    let kind = locked_item.kind;
    if mars_schema::names::install_path(kind, "").is_none() {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "`{}` is a target-scoped {} directory, not a renameable item; `mars rename` applies to agents and skills",
                args.from, locked_item.kind
            ),
        });
    };
    let mut source_name = locked_item.source.clone();
    let mut content = Some(locked_item.source_checksum.clone());
    if crate::layer::is_machine_local(&locked_item.source) {
        let displaced = read.lock.installed.yielded.iter().find(|other| {
            other.kind == kind
                && other.target == crate::lock::CANONICAL_TARGET_ROOT
                && other.name == from_dest.item_name(kind)
                && !crate::layer::is_machine_local(&other.source)
        });
        if let Some(displaced) = displaced {
            source_name = displaced.source.clone();
            content = None;
        }
    }
    if crate::layer::is_machine_local(&source_name) {
        let label = crate::layer::source_label(&locked_item.source);
        if crate::layer::is_host(&locked_item.source) {
            let item_name = from_dest.item_name(locked_item.kind);
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "`{}` is provided by {label}, not a dependency in `mars.toml`, so it cannot be renamed; pass `--exclude-provided {item_name}` to disable it",
                    args.from,
                ),
            });
        } else {
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "`{}` comes from {label}, not a dependency in `mars.toml`, so it cannot be renamed from this project",
                    args.from,
                ),
            });
        }
    }
    let refuse = |why: &str| MarsError::InvalidRequest {
        message: format!("can't rename {kind} to `{}`, which {why}", args.to),
    };
    let name = mars_schema::names::renamed_to(kind, &args.to).map_err(|why| refuse(&why))?;
    let to = default_dest_path(kind, &name);
    let progress = TerminalProgress::new(json);
    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: Some(ConfigMutation::SetRename {
            source_name,
            kind,
            content,
            from: from_dest,
            to: to.clone(),
        }),
        options: SyncOptions {
            host: args.host.host()?,
            progress: Some(progress.shared()),
            ..SyncOptions::default()
        },
        recovery: Default::default(),
        lossiness_mode: crate::diagnostic::LossinessMode::Hidden,
    };

    let report = crate::sync::execute(ctx, &request)?;
    progress.clear();

    if !json && report.exit_code() == 0 {
        output::print_info(&format!("renamed {} → {}", args.from, to));
    }

    output::print_sync_report(&report, json, false);

    Ok(report.exit_code())
}
