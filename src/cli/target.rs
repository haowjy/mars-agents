//! What `link`, `unlink` and `init` share: the targets a command line names, and the claim on a
//! target.
//!
//! A target is claimed by two files: `settings.targets` and its lock records. Both commands
//! write the settings before the lock. A kill between the two leaves `link` a target with no
//! records, which the next sync installs, and `unlink` a lock claiming a target no settings list,
//! which `unlink` sees through `lock_claims` and finishes. Neither needs `--force`. Keep that
//! order if either command changes.

use crate::config::targets::{named_targets, normalize_link};
use crate::diagnostic::{Diagnostic, DiagnosticCategory};
use crate::error::MarsError;
use crate::layout::Layout;
use crate::lock::InstalledRecords;
use crate::types::managed_cmd;

/// Whether the lock records outputs or config entries for `target`, whatever settings say.
pub fn lock_claims(lock: &InstalledRecords, target: &str) -> bool {
    lock.recorded_targets().contains(target)
}

/// The directory a target name means: `claude` and `.claude/` are both `.claude`.
///
/// Rejects paths (containing `/` or `\`), empty/dot names, and `.mars`, the canonical store,
/// which is not a target.
pub fn normalize_target_name(target: &str) -> Result<String, MarsError> {
    let refuse = |message: &str| {
        Err(MarsError::Link {
            target: target.to_string(),
            message: message.to_string(),
        })
    };
    let name = target.trim_end_matches('/').trim_end_matches('\\');
    if name.contains('/') || name.contains('\\') {
        return refuse("target must be a directory name, not a path");
    }
    if name.is_empty() || name == "." || name == ".." {
        return refuse("invalid target name");
    }
    let directory = normalize_link(name).target;
    if directory == crate::lock::CANONICAL_TARGET_ROOT {
        return refuse("`.mars` is the canonical store, not a target");
    }
    Ok(directory)
}

/// The names in `args`, each of which may hold several separated by commas. The empty pieces of
/// `claude, codex` are skipped; an argument with no name in it is an error.
fn split_names(args: &[String]) -> Result<Vec<&str>, MarsError> {
    let mut names = Vec::new();
    for arg in args {
        let before = names.len();
        names.extend(
            arg.split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty()),
        );
        if names.len() == before {
            return Err(MarsError::Link {
                target: arg.clone(),
                message: "invalid target name".to_string(),
            });
        }
    }
    Ok(names)
}

/// The directories `args` name, in order, each once.
pub fn named_directories(args: &[String]) -> Result<Vec<String>, MarsError> {
    let mut directories = Vec::new();
    for name in split_names(args)? {
        let directory = normalize_target_name(name)?;
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    Ok(directories)
}

/// The directories `args` ask to link in the project at `layout`, or the reason one cannot be.
/// Reads only, and `layout` may have no project yet, so a command calls it before it writes.
///
/// A name without its dot must be one Mars knows or one the project already links: anything else
/// is more likely a typo than a directory.
pub fn linkable_directories(args: &[String], layout: &Layout) -> Result<Vec<String>, MarsError> {
    let mut directories = Vec::new();
    let mut unknown: Vec<(&str, String)> = Vec::new();
    for name in split_names(args)? {
        let directory = normalize_target_name(name)?;
        if !directories.contains(&directory) {
            directories.push(directory.clone());
        }
        if !name.starts_with('.')
            && !super::is_recognized_target(&directory)
            && !unknown.iter().any(|(_, dir)| dir == &directory)
        {
            unknown.push((name, directory));
        }
    }
    if let Some(retired) = directories
        .iter()
        .find_map(|directory| mars_schema::retired::retired_target(directory))
    {
        return Err(MarsError::Link {
            target: retired.dir.to_string(),
            message: retired.message(&crate::types::managed_cmd(&format!(
                "mars unlink {}",
                retired.dir
            ))),
        });
    }
    if !unknown.is_empty() && layout.manifest().exists() {
        let (config, local) = crate::config::load_config_with_local(layout)?;
        let linked = named_targets(&config, &local);
        unknown.retain(|(_, directory)| !linked.contains(directory));
    }
    let Some((_, first_dir)) = unknown.first() else {
        return Ok(directories);
    };
    let names: Vec<&str> = unknown.iter().map(|(name, _)| *name).collect();
    Err(MarsError::Link {
        target: names.join(", "),
        message: format!(
            "not a name Mars knows, so nothing was linked. Known names: {}. To link a directory of your own, write its dot: `{first_dir}`",
            super::recognized_names().join(", ")
        ),
    })
}

/// Warn for each directory a command linked that Mars does not recognize as a tool directory.
pub fn warn_unrecognized_targets(directories: &[String], diagnostics: &mut Vec<Diagnostic>) {
    for directory in directories {
        if !super::is_recognized_target(directory) {
            diagnostics.push(Diagnostic {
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
}

#[cfg(test)]
mod tests {
    use super::normalize_target_name;

    #[test]
    fn normalize_strips_trailing_slash() {
        assert_eq!(normalize_target_name(".claude/").unwrap(), ".claude");
    }

    #[test]
    fn normalize_rejects_path() {
        assert!(normalize_target_name("foo/bar").is_err());
    }

    #[test]
    fn normalize_rejects_empty() {
        assert!(normalize_target_name("").is_err());
    }

    #[test]
    fn normalize_rejects_dots() {
        assert!(normalize_target_name(".").is_err());
        assert!(normalize_target_name("..").is_err());
    }
}
