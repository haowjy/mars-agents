//! `mars rename` — rename a managed item.

use crate::error::MarsError;
use crate::sync::target::{RenamableKind, default_dest_path, parse_rename_dest};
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
    /// New item path (e.g., agents/base-coder.md).
    pub to: String,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

/// Run `mars rename`.
pub fn run(args: &RenameArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let lock = crate::lock::load(&ctx.layout)?;

    // Validate `from` is a managed item
    let from_dest = DestPath::new(&args.from).map_err(|e| MarsError::Source {
        source_name: "rename".to_string(),
        message: format!("invalid path `{}`: {e}", args.from),
    })?;
    let Some(locked_item) = lock.find_canonical(&from_dest) else {
        return Err(MarsError::Source {
            source_name: "rename".to_string(),
            message: format!("`{}` is not a managed item", args.from),
        });
    };
    let Some(kind) = RenamableKind::of(locked_item.kind) else {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "`{}` is a target-scoped {} directory, not a renameable item; `mars rename` applies to agents and skills",
                args.from, locked_item.kind
            ),
        });
    };
    let source_name = if crate::layer::is_machine_local(&locked_item.source) {
        if let Some(displaced) = lock.find_displaced(&from_dest) {
            displaced.source
        } else if crate::layer::is_host(&locked_item.source) {
            let item_name = from_dest.item_name(locked_item.kind);
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "`{}` is provided by {}, not a dependency in `mars.toml`, so it cannot be renamed; pass `--exclude-provided {item_name}` to disable it",
                    args.from,
                    crate::layer::source_label(&locked_item.source),
                ),
            });
        } else {
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "`{}` comes from {}, not a dependency in `mars.toml`, so it cannot be renamed from this project",
                    args.from,
                    crate::layer::source_label(&locked_item.source),
                ),
            });
        }
    } else {
        locked_item.source.clone()
    };
    let to = parse_rename_dest(kind, &args.to, &source_name)?;
    if to != default_dest_path(kind, &to.item_name(locked_item.kind)) {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "`{}` is not a place for {} {}: write it as `{}`",
                args.to,
                if locked_item.kind == mars_schema::item::ItemKind::Agent {
                    "an"
                } else {
                    "a"
                },
                locked_item.kind,
                default_dest_path(kind, "<name>"),
            ),
        });
    }
    let progress = TerminalProgress::new(json);
    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: Some(ConfigMutation::SetRename {
            source_name,
            kind: locked_item.kind,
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

    if !json {
        output::print_info(&format!("renamed {} → {}", args.from, to));
    }

    output::print_sync_report(&report, json, false);

    Ok(0)
}
