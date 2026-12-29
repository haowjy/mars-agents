//! `mars unlink <target>...` — remove Mars-owned content from managed targets.

use crate::error::MarsError;
use crate::lock::SharedLock;
use crate::target_sync::pending_targets::PendingTargets;
use crate::target_sync::removal::{remove_empty_ancestors, remove_served};

use super::output;

/// Arguments for `mars unlink`.
#[derive(Debug, clap::Args)]
pub struct UnlinkArgs {
    /// Target directories to remove, separated by spaces or commas (e.g. `.agents`).
    #[arg(required = true, value_name = "TARGET")]
    pub targets: Vec<String>,
    /// Remove the targets from `mars.local.toml` only. A target `mars.toml` names stays linked
    /// and keeps its files.
    #[arg(long)]
    pub local: bool,
}

/// What became of one named target.
struct Unlinked {
    target: String,
    was_managed: bool,
    /// `--local` leaves the project's own link, and what it installed, alone.
    project_keeps: bool,
    settings_updated: bool,
    local_updated: bool,
    removed_outputs: usize,
    removed_dir: bool,
}

/// Run `mars unlink`.
pub fn run(args: &UnlinkArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let targets = super::target::named_directories(&args.targets)?;

    let _sync_lock = ctx.layout.acquire_sync_lock()?;

    let mut config = crate::config::load(&ctx.layout)?;
    let mut local = crate::config::load_local(&ctx.layout)?;
    let (mut lock, mut shared) = crate::sync::recovery::load_lock(&ctx.layout, &config)?;
    let mut pending = PendingTargets::load(&ctx.layout)?;
    let saves = crate::conflict_saves::ConflictSaves::new(&ctx.layout, false);
    let mut diagnostics = Vec::new();
    let mut unlinked = Vec::new();

    for target in targets {
        let settings_updated = !args.local
            && crate::config::targets::unset_target(&mut config.settings.targets, &target);
        let local_updated =
            crate::config::targets::unset_target(&mut local.settings.targets, &target);
        let project_keeps = crate::config::targets::project_targets(&config).contains(&target);
        // A kill before unlink's lock write leaves a claim in the lock that no settings file
        // lists; the lock is what `unlink` has to clean up.
        let was_managed = !project_keeps
            && (settings_updated
                || local_updated
                || super::target::lock_claims(&lock.installed, &target));

        let mut removed_outputs = 0;
        let mut removed_dir = false;
        if was_managed {
            let target_dir = ctx.layout.target(&target);
            let had_dir = target_dir.exists();
            let (kept, served) = (lock.installed).split_targets(|other| other != target);
            lock.installed = kept;
            if let SharedLock::Records(records) = &mut shared {
                **records = std::mem::take(&mut **records)
                    .split_targets(|other| other != target)
                    .0;
            }
            let removed = remove_served(
                &ctx.layout,
                &mut lock.installed,
                served,
                &mut pending,
                &saves,
                false,
            )?;
            removed_outputs = removed.outputs.len();
            diagnostics.extend(removed.diagnostics);
            remove_empty_ancestors(&target_dir, &target_dir);
            removed_dir = had_dir && !target_dir.exists();
        }
        unlinked.push(Unlinked {
            target,
            was_managed,
            project_keeps,
            settings_updated,
            local_updated,
            removed_outputs,
            removed_dir,
        });
    }

    let mut saved = Vec::new();
    if let Some(removal) = removal_from("mars.toml", &unlinked, |one| one.settings_updated) {
        crate::config::save(&ctx.layout, &config)?;
        saved.push(removal);
    }
    if let Some(removal) = removal_from("mars.local.toml", &unlinked, |one| one.local_updated) {
        crate::config::save_local(&ctx.layout, &local)
            .map_err(|error| error.after_saving(saved.clone()))?;
        saved.push(removal);
    }
    if unlinked.iter().any(|one| one.was_managed) {
        let published = crate::sync::recovery::publish(
            &ctx.layout,
            &lock,
            &shared,
            &crate::config::targets::project_targets(&config),
            &[],
            false,
        )
        .map_err(|error| error.after_saving(saved))?;
        diagnostics.extend(published.diagnostics);
    }
    let exit_code = crate::diagnostic::exit_code(&diagnostics);

    if json {
        let mut value = serde_json::json!({
            "ok": exit_code == 0,
            "targets": unlinked.iter().map(|one| serde_json::json!({
                "name": one.target,
                "removed_dir": one.removed_dir,
                "removed_outputs": one.removed_outputs,
            })).collect::<Vec<_>>(),
            "settings_updated": unlinked.iter().any(|one| one.settings_updated || one.local_updated),
            "removed_dir": unlinked.iter().any(|one| one.removed_dir),
            "removed_outputs": unlinked.iter().map(|one| one.removed_outputs).sum::<usize>(),
            "diagnostics": diagnostics,
        });
        if let [only] = &unlinked[..] {
            value["target"] = only.target.as_str().into();
        }
        output::print_json(&value);
        return Ok(exit_code);
    }
    if exit_code != 0 {
        output::print_diagnostics(&diagnostics, false);
        let gone = quoted(unlinked.iter().filter(|one| one.was_managed));
        output::print_error(&format!(
            "no longer linked: {gone}, but not everything was written or removed; \
             fix the errors above, then run `{}`",
            crate::layout::root_cmd("sync")
        ));
        return Ok(exit_code);
    }
    for one in &unlinked {
        one.print();
    }
    output::print_diagnostics(&diagnostics, false);
    Ok(exit_code)
}

fn quoted<'a>(unlinked: impl Iterator<Item = &'a Unlinked>) -> String {
    unlinked
        .map(|one| format!("`{}`", one.target))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The change to `file`, or `None` when no target left it.
fn removal_from(
    file: &str,
    unlinked: &[Unlinked],
    left: impl Fn(&Unlinked) -> bool,
) -> Option<String> {
    let names = quoted(unlinked.iter().filter(|one| left(one)));
    (!names.is_empty()).then(|| format!("removal of target {names} in {file}"))
}

impl Unlinked {
    fn print(&self) {
        let Self {
            target,
            removed_outputs,
            ..
        } = self;
        if self.was_managed {
            output::print_success(&format!(
                "unlinked `{target}` (removed {removed_outputs} managed output{})",
                if *removed_outputs == 1 { "" } else { "s" }
            ));
        } else if self.project_keeps && self.local_updated {
            output::print_success(&format!(
                "removed `{target}` from mars.local.toml; mars.toml still links it"
            ));
        } else if self.project_keeps {
            output::print_info(&format!(
                "mars.toml links `{target}`, not mars.local.toml: `--local` changes nothing; \
                 run `{}` to remove it for everyone",
                crate::types::managed_cmd(&format!("mars unlink {target}"))
            ));
        } else {
            output::print_info(&format!(
                "`{target}` is not a managed target; no changes made"
            ));
        }
    }
}
