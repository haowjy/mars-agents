//! `mars adopt <path>` — validate, move target content into `.mars-src/`, then sync.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::config::Config;
use crate::error::MarsError;
use crate::sync::{ResolutionMode, SyncOptions, SyncRequest};
use crate::types::{DestPath, MarsContext};
use mars_schema::item::ItemKind;

use super::output;

#[derive(Debug, clap::Args)]
pub struct AdoptArgs {
    /// Path to an unmanaged item under a managed target directory.
    pub path: PathBuf,

    /// Show what would happen without moving content or syncing.
    #[arg(long)]
    pub dry_run: bool,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

#[derive(Debug)]
struct AdoptPlan {
    kind: ItemKind,
    name: String,
    source_abs: PathBuf,
    source_display: String,
    dest_abs: PathBuf,
    dest_display: String,
}

#[derive(Debug, Serialize)]
struct AdoptJson<'a> {
    ok: bool,
    kind: ItemKind,
    name: &'a str,
    source_path: &'a str,
    dest_path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sync: Option<serde_json::Value>,
}

pub fn run(
    args: &AdoptArgs,
    ctx: &MarsContext,
    explicit_root: Option<&Path>,
    json: bool,
) -> Result<i32, MarsError> {
    let config = crate::config::load(&ctx.layout)?;

    let lock = crate::lock::load(&ctx.layout)?;
    let source_abs = super::resolve_cli_path(&args.path, explicit_root)?;
    let source_display = relative_display(ctx.layout.root(), &source_abs);

    if source_abs.symlink_metadata().is_err() {
        return Err(MarsError::InvalidRequest {
            message: format!("path not found: {source_display}"),
        });
    }

    let (target_name, target_rel) = source_target_membership(ctx, &config, &source_abs)?;
    let target_dest = DestPath::new(target_rel.to_string_lossy().as_ref()).map_err(|e| {
        MarsError::InvalidRequest {
            message: format!(
                "{} resolves to invalid managed target item `{}`: {e}",
                source_display,
                target_rel.display()
            ),
        }
    })?;
    if lock
        .installed
        .contains_output(&target_name, target_dest.as_str())
    {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "{source_display} is already managed by Mars (target `{target_name}` item `{}`)",
                target_rel.display()
            ),
        });
    }

    let plan = build_plan(ctx, &source_abs, &source_display)?;

    if args.dry_run {
        return print_dry_run(&plan, json);
    }

    // Resolve and validate the existing project before moving user content.
    // The adopted item is not discoverable from `.mars-src` until after the
    // move, so the real sync still follows; rollback protects every error from
    // that second execution.
    let preflight = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: None,
        options: SyncOptions {
            dry_run: true,
            host: args.host.host()?,
            ..SyncOptions::default()
        },
        recovery: Default::default(),
        lossiness_mode: crate::diagnostic::LossinessMode::Hidden,
    };
    crate::sync::execute(ctx, &preflight)?;

    move_item(&plan.source_abs, &plan.dest_abs)?;

    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: None,
        options: SyncOptions::default(),
        recovery: Default::default(),
        lossiness_mode: crate::diagnostic::LossinessMode::Hidden,
    };
    let report = match crate::sync::execute(ctx, &request) {
        Ok(report) => report,
        Err(sync_error) => {
            return match restore_item(&plan.dest_abs, &plan.source_abs) {
                Ok(()) => Err(sync_error),
                Err(restore_error) => Err(MarsError::InvalidRequest {
                    message: format!(
                        "adoption sync failed ({sync_error}); restoring `{}` also failed \
                         ({restore_error}); your content remains at `{}`",
                        plan.source_abs.display(),
                        plan.dest_abs.display()
                    ),
                }),
            };
        }
    };

    if json {
        output::print_json(&AdoptJson {
            ok: report.exit_code() == 0,
            kind: plan.kind,
            name: &plan.name,
            source_path: &plan.source_display,
            dest_path: &plan.dest_display,
            sync: Some(output::sync_report_json(&report)),
        });
    } else {
        let moved = format!(
            "{} `{}`: {} -> {}",
            plan.kind, plan.name, plan.source_display, plan.dest_display
        );
        if report.exit_code() == 0 {
            output::print_success(&format!("adopted {moved}"));
        } else {
            // The project owns the content now, and the next sync installs it.
            output::print_info(&format!("moved {moved}"));
        }
        output::print_sync_report(&report, false, false);
    }

    Ok(report.exit_code())
}

fn source_target_membership(
    ctx: &MarsContext,
    config: &Config,
    source_abs: &Path,
) -> Result<(String, PathBuf), MarsError> {
    let source_canon = dunce::canonicalize(source_abs)
        .map_err(|error| MarsError::io("resolve", source_abs, error))?;
    for target_name in crate::config::targets::managed_targets(&config.settings) {
        let target_root = ctx.layout.target(&target_name);
        let Ok(target_canon) = dunce::canonicalize(&target_root) else {
            continue;
        };
        if let Ok(relative) = source_canon.strip_prefix(&target_canon) {
            return Ok((target_name, relative.to_path_buf()));
        }
    }

    Err(MarsError::InvalidRequest {
        message: format!(
            "{} is not inside a managed target directory",
            relative_display(ctx.layout.root(), source_abs)
        ),
    })
}

fn build_plan(
    ctx: &MarsContext,
    source_abs: &Path,
    source_display: &str,
) -> Result<AdoptPlan, MarsError> {
    let metadata = source_abs
        .symlink_metadata()
        .map_err(|error| MarsError::io("inspect", source_abs, error))?;
    let preferred_root = ctx.layout.local_source();

    let (kind, name, dest_abs) = if metadata.is_dir() {
        if !source_abs.join("SKILL.md").is_file() {
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "{source_display} is not a valid skill directory (expected a directory containing SKILL.md)"
                ),
            });
        }
        let name = source_abs
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| MarsError::InvalidRequest {
                message: format!("could not derive skill name from {source_display}"),
            })?
            .to_string();
        (
            ItemKind::Skill,
            name.clone(),
            preferred_root.join("skills").join(&name),
        )
    } else if metadata.is_file() {
        let is_agent = source_abs.extension().and_then(|ext| ext.to_str()) == Some("md")
            && source_abs
                .parent()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str())
                == Some("agents");
        if !is_agent {
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "{source_display} is not a valid agent file (expected a .md file inside agents/)"
                ),
            });
        }
        let name = source_abs
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or_else(|| MarsError::InvalidRequest {
                message: format!("could not derive agent name from {source_display}"),
            })?
            .to_string();
        (
            ItemKind::Agent,
            name.clone(),
            preferred_root.join("agents").join(format!("{name}.md")),
        )
    } else {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "{source_display} is not a valid item (expected a skill directory or agent markdown file)"
            ),
        });
    };

    if dest_abs.symlink_metadata().is_ok() {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "{} already exists; refusing to overwrite local source content",
                relative_display(ctx.layout.root(), &dest_abs)
            ),
        });
    }

    Ok(AdoptPlan {
        kind,
        name,
        source_abs: source_abs.to_path_buf(),
        source_display: source_display.to_string(),
        dest_display: relative_display(ctx.layout.root(), &dest_abs),
        dest_abs,
    })
}

fn print_dry_run(plan: &AdoptPlan, json: bool) -> Result<i32, MarsError> {
    if json {
        output::print_json(&serde_json::json!({
            "ok": true,
            "dry_run": true,
            "kind": plan.kind,
            "name": plan.name,
            "source_path": plan.source_display,
            "dest_path": plan.dest_display,
            "sync": serde_json::Value::Null,
        }));
    } else {
        output::print_info(&format!(
            "would adopt {} `{}`: {} -> {}",
            plan.kind, plan.name, plan.source_display, plan.dest_display
        ));
    }
    Ok(0)
}

fn move_item(source: &Path, dest: &Path) -> Result<(), MarsError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| MarsError::io("create directory", parent, error))?;
    }

    match std::fs::rename(source, dest) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
            Err(MarsError::InvalidRequest {
                message: format!(
                    "cannot adopt {} across filesystems in MVP; move it onto the same filesystem as the repo first",
                    source.display()
                ),
            })
        }
        Err(err) => Err(move_failed(source, dest, err)),
    }
}

fn restore_item(source: &Path, dest: &Path) -> Result<(), MarsError> {
    if dest.symlink_metadata().is_ok() {
        return Err(MarsError::InvalidRequest {
            message: format!(
                "refusing to overwrite content created at original path `{}`",
                dest.display()
            ),
        });
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| MarsError::io("create directory", parent, error))?;
    }
    std::fs::rename(source, dest).map_err(|error| move_failed(source, dest, error))
}

/// A move needs both folders writable and the OS does not say which was not, so name both ends.
fn move_failed(source: &Path, dest: &Path, error: std::io::Error) -> MarsError {
    MarsError::io(&format!("move {} to", source.display()), dest, error)
}

fn relative_display(project_root: &Path, path: &Path) -> String {
    path.strip_prefix(project_root)
        .unwrap_or(path)
        .display()
        .to_string()
}
