//! `mars resolve` — mark conflicts as resolved after user fixes them.

use std::path::PathBuf;

use crate::error::MarsError;
use crate::hash;
use crate::lock::SharedLock;
use crate::types::DestPath;

use super::output;

/// Arguments for `mars resolve`.
#[derive(Debug, clap::Args)]
pub struct ResolveArgs {
    /// Specific file to resolve (default: all conflicted).
    pub file: Option<PathBuf>,
}

pub fn run(args: &ResolveArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    output::warn(
        "command.deprecated",
        format!(
            "`mars resolve` is deprecated and goes away in the next minor release: it records an edit to an installed item that the next `mars sync` replaces with the source. To keep a change, use an overlay (`[agents.<name>]` or `[skills.<name>]` in `mars.toml`), or edit the source: {}",
            mars_schema::diagnostic::doc_ref("config/retired-keys.md", "`mars resolve`")
        ),
    );
    let _sync_lock = ctx.layout.acquire_sync_lock()?;
    let mars_dir = ctx.layout.store();

    let config = crate::config::load(&ctx.layout)?;
    let (mut lock, mut shared) = crate::sync::recovery::load_lock(&ctx.layout, &config)?;
    let mut resolved_files = Vec::new();
    let mut still_conflicted = Vec::new();

    let items_to_check: Vec<DestPath> = if let Some(file) = &args.file {
        let rel_input = if file.is_absolute() {
            file.strip_prefix(mars_dir).map_or_else(
                |_| file.to_string_lossy().to_string(),
                |r| r.to_string_lossy().to_string(),
            )
        } else {
            file.to_string_lossy().to_string()
        };
        let rel = DestPath::new(&rel_input).map_err(|e| MarsError::Source {
            source_name: "resolve".to_string(),
            message: format!("invalid managed item path `{}`: {e}", file.display()),
        })?;
        if lock.installed.contains_dest_path(&rel) {
            vec![rel]
        } else {
            return Err(MarsError::Source {
                source_name: "resolve".to_string(),
                message: format!("{} is not a managed item", file.display()),
            });
        }
    } else {
        lock.installed.all_output_dest_paths().cloned().collect()
    };

    let ignore_rules = crate::fs::ignore::InstalledIgnoreRules::load(mars_dir);
    for dest_path_str in &items_to_check {
        let disk_path = dest_path_str.resolve(mars_dir);
        if !disk_path.exists() {
            continue;
        }

        if super::conflict_markers::file_has_conflict_markers(&disk_path) {
            still_conflicted.push(dest_path_str.clone());
            continue;
        }

        let Some((kind, output)) = lock.installed.canonical_output_mut(dest_path_str) else {
            continue;
        };
        let before = output.state.clone();
        let new_hash = hash::compute_installed_hash(
            dest_path_str.as_str(),
            &disk_path,
            kind,
            &ignore_rules,
            None,
            output.installed_checksum(),
        )?;
        if output.installed_checksum() == Some(&new_hash) {
            continue;
        }
        output.mark_installed(new_hash.clone());
        // After a pull `mars.lock` can describe a version this machine has yet to install.
        if let SharedLock::Records(records) = &mut shared
            && let Some((_, shared)) = records.canonical_output_mut(dest_path_str)
            && shared.state == before
        {
            shared.mark_installed(new_hash);
        }
        resolved_files.push(dest_path_str.to_string());
    }

    let mut diagnostics = Vec::new();
    if !resolved_files.is_empty() {
        diagnostics = crate::sync::recovery::publish(
            &ctx.layout,
            &lock,
            &shared,
            &crate::config::targets::project_targets(&config),
            &[],
            false,
        )?
        .diagnostics;
        output::print_diagnostics(&diagnostics, false);
    }

    if json {
        output::print_json(&serde_json::json!({
            "resolved": resolved_files,
            "still_conflicted": still_conflicted,
        }));
    } else {
        for file in &resolved_files {
            output::print_success(&format!("resolved {file}"));
        }
        for file in &still_conflicted {
            eprintln!("  ! {file} still has conflict markers");
        }
        if resolved_files.is_empty() && still_conflicted.is_empty() {
            output::print_info("no conflicts to resolve");
        }
    }

    if still_conflicted.is_empty() {
        Ok(crate::diagnostic::exit_code(&diagnostics))
    } else {
        Ok(1)
    }
}
