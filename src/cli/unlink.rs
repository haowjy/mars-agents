//! `mars unlink <target>` — remove Mars-owned content from a managed target.

use crate::error::MarsError;
use crate::target_sync::removal::{remove_empty_ancestors, remove_served};

use super::output;

/// Arguments for `mars unlink`.
#[derive(Debug, clap::Args)]
pub struct UnlinkArgs {
    /// Target directory to remove (e.g. `.agents`).
    pub target: String,
    /// Remove the target from `mars.local.toml` only. A target `mars.toml` names stays linked
    /// and keeps its files.
    #[arg(long)]
    pub local: bool,
}

/// Run `mars unlink`.
pub fn run(args: &UnlinkArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let parsed_target = super::target::normalize_target_name(&args.target)?;
    let target_name = crate::config::migrations::link::normalize_link(&parsed_target).target;

    let _sync_lock = ctx.layout.acquire_sync_lock()?;

    let mut config = crate::config::load(&ctx.layout)?;
    let mut local = crate::config::load_local(&ctx.layout)?;
    let mut lock = crate::sync::recovery::load_lock(&ctx.layout)?;
    let mut settings_updated = false;
    let mut local_updated = false;
    let mut target_was_managed = false;

    if !args.local
        && crate::config::targets::unset_target(&mut config.settings.targets, &target_name)
    {
        settings_updated = true;
        target_was_managed = true;
    }
    if crate::config::targets::unset_target(&mut local.settings.targets, &target_name) {
        local_updated = true;
        target_was_managed = true;
    }

    // A kill between link's lock write and its settings write leaves a claim in the lock
    // that no settings file lists; the lock is what `unlink` has to clean up.
    if super::target::lock_claims(&lock, &target_name) {
        target_was_managed = true;
    }

    // `--local` leaves the project's own link, and what it installed, alone.
    let project_keeps = crate::config::targets::project_targets(&config).contains(&target_name);
    let target_was_managed = target_was_managed && !project_keeps;

    let target_dir = ctx.layout.target(&target_name);
    let had_dir = target_dir.exists();
    let (removed_outputs, mut diagnostics) = if target_was_managed {
        let (kept, served) = lock.split_targets(|target| target != target_name);
        lock = kept;
        let removed = remove_served(&ctx.layout, &mut lock, served)?;
        (removed.outputs.len(), removed.diagnostics)
    } else {
        (0, Vec::new())
    };
    if target_was_managed {
        remove_empty_ancestors(&target_dir, &target_dir);
    }
    let removed_dir = target_was_managed && had_dir && !target_dir.exists();

    let mut saved = Vec::new();
    if settings_updated {
        crate::config::save(&ctx.layout, &config)?;
        saved.push(format!("removal of target `{target_name}` in mars.toml"));
    }
    if local_updated {
        crate::config::save_local(&ctx.layout, &local)?;
        saved.push(format!(
            "removal of target `{target_name}` in mars.local.toml"
        ));
    }
    if target_was_managed {
        let published = crate::sync::recovery::publish(
            &ctx.layout,
            &lock,
            &crate::config::targets::project_targets(&config),
            &[],
        )
        .map_err(|error| error.after_saving(saved))?;
        diagnostics.extend(published);
    }
    let exit_code = crate::diagnostic::exit_code(&diagnostics);

    if json {
        output::print_json(&serde_json::json!({
            "ok": exit_code == 0,
            "target": target_name,
            "settings_updated": settings_updated || local_updated,
            "removed_dir": removed_dir,
            "removed_outputs": removed_outputs,
            "diagnostics": diagnostics,
        }));
    } else if exit_code != 0 {
        output::print_diagnostics(&diagnostics, false);
        output::print_error(&format!(
            "`{target_name}` is no longer a target, but not everything was written or removed; \
             fix the errors above, then run `{}`",
            crate::layout::root_cmd("sync")
        ));
    } else if target_was_managed {
        output::print_success(&format!(
            "unlinked `{target_name}` (removed {removed_outputs} managed output{})",
            if removed_outputs == 1 { "" } else { "s" }
        ));
        output::print_diagnostics(&diagnostics, false);
    } else if project_keeps && local_updated {
        output::print_success(&format!(
            "removed `{target_name}` from mars.local.toml; mars.toml still links it"
        ));
    } else if project_keeps {
        output::print_info(&format!(
            "mars.toml links `{target_name}`, not mars.local.toml: `--local` changes nothing; \
             run `mars unlink {target_name}` to remove it for everyone"
        ));
    } else {
        output::print_info(&format!(
            "`{target_name}` is not a managed target; no changes made"
        ));
    }

    Ok(exit_code)
}
