//! `mars sync` — resolve + install (make reality match config).

use crate::error::MarsError;
use crate::sync::{ResolutionMode, SyncOptions, SyncRequest};

use super::output;

/// Arguments for `mars sync`.
#[derive(Debug, clap::Args)]
pub struct SyncArgs {
    /// Overwrite local modifications for managed files.
    #[arg(long)]
    pub force: bool,

    /// Dry run — show what would change.
    #[arg(long)]
    pub diff: bool,

    /// Install exactly from lock file, error if stale.
    #[arg(long)]
    pub frozen: bool,

    /// Refresh models.dev catalog and harness probes synchronously before sync (blocks until complete).
    #[arg(long, conflicts_with = "no_refresh_models")]
    pub refresh_models: bool,

    /// Use disk-only catalog/probe caches during sync; launch no refresh worker.
    #[arg(long, conflicts_with = "refresh_models")]
    pub no_refresh_models: bool,

    /// Suppress the post-sync upgrade hint line.
    #[arg(long)]
    pub no_upgrade_hint: bool,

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
    pub host: HostArg,
}

/// `--provided-root`, taken by every command that syncs, so a host can pass it wherever it runs
/// one.
#[derive(Debug, Default, clap::Args)]
pub struct HostArg {
    /// A host's bundle, `<host>@<version>=<dir>`: its skills count as available to every agent,
    /// and a sync installs its skills, agents, hooks and MCP servers into plugin-hosted
    /// targets (`.agy`), recorded in `.mars/machine.lock`. Later syncs keep it while the
    /// directory exists.
    #[arg(long, value_name = "HOST@VERSION=DIR")]
    pub provided_root: Option<String>,

    /// Leave an item of the `--provided-root` bundle out, by name (`explorer`) or by path in the
    /// bundle (`agents/explorer.md`, `skills/<name>`); repeatable. Recorded with the bundle, so a
    /// later plain sync keeps it out; `--provided-root` without it installs everything again.
    #[arg(
        long = "exclude-provided",
        value_name = "NAME",
        action = clap::ArgAction::Append,
        requires = "provided_root"
    )]
    pub exclude_provided: Vec<String>,
}

impl HostArg {
    pub fn host(&self) -> Result<Option<crate::sync::layers::HostRoot>, MarsError> {
        self.provided_root
            .as_deref()
            .map(|raw| {
                let spec = crate::provided::ProvideSpec::parse(raw)?;
                // Checked here, where every reader of the bundle gets it, not where one installs it.
                if !spec.package_dir.is_dir() {
                    return Err(crate::error::ConfigError::Invalid {
                        message: format!(
                            "--provided-root {} is not a directory",
                            spec.package_dir.display()
                        ),
                    }
                    .into());
                }
                Ok(crate::sync::layers::HostRoot {
                    provider: spec.provider,
                    version: spec.version,
                    dir: spec.package_dir,
                    exclude: crate::provided::excluded_items(&self.exclude_provided)?,
                })
            })
            .transpose()
    }
}

/// Run `mars sync`.
pub fn run(args: &SyncArgs, ctx: &super::MarsContext, json: bool) -> Result<i32, MarsError> {
    let no_upgrade_hint = args.no_upgrade_hint || no_upgrade_hint_from_env();
    let request = SyncRequest {
        resolution: ResolutionMode::Normal,
        mutation: None,
        options: SyncOptions {
            force: args.force,
            dry_run: args.diff,
            frozen: args.frozen,
            refresh_models: args.refresh_models,
            no_refresh_models: args.no_refresh_models,
            check_upgrades: !no_upgrade_hint,
            ignore_requires_mars: args.ignore_requires_mars,
            preview_warnings: args.diff,
            ignore_requires_meridian: args.ignore_requires_meridian,
            host: args.host.host()?,
        },
        recovery: Default::default(),
        lossiness_mode: if args.verbose {
            crate::diagnostic::LossinessMode::Verbose
        } else {
            crate::diagnostic::LossinessMode::Written
        },
    };

    let report = crate::sync::execute(ctx, &request)?;

    output::print_sync_report(&report, json, no_upgrade_hint, args.verbose);

    Ok(0)
}

fn no_upgrade_hint_from_env() -> bool {
    match std::env::var("MARS_NO_UPGRADE_HINT") {
        Ok(value) => value.trim() == "1",
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::cli::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_no_refresh_models() {
        let cli = Cli::try_parse_from(["mars", "sync", "--no-refresh-models"]).unwrap();
        let Command::Sync(args) = cli.command else {
            panic!("expected sync command");
        };
        assert!(args.no_refresh_models);
    }

    #[test]
    fn parses_refresh_models() {
        let cli = Cli::try_parse_from(["mars", "sync", "--refresh-models"]).unwrap();
        let Command::Sync(args) = cli.command else {
            panic!("expected sync command");
        };
        assert!(args.refresh_models);
    }

    #[test]
    fn refresh_and_no_refresh_conflict() {
        assert!(
            Cli::try_parse_from(["mars", "sync", "--refresh-models", "--no-refresh-models"])
                .is_err()
        );
    }

    #[test]
    fn parses_no_upgrade_hint() {
        let cli = Cli::try_parse_from(["mars", "sync", "--no-upgrade-hint"]).unwrap();
        let Command::Sync(args) = cli.command else {
            panic!("expected sync command");
        };
        assert!(args.no_upgrade_hint);
    }

    #[test]
    fn parses_verbose() {
        let cli = Cli::try_parse_from(["mars", "sync", "--verbose"]).unwrap();
        let Command::Sync(args) = cli.command else {
            panic!("expected sync command");
        };
        assert!(args.verbose);
    }

    #[test]
    fn engine_ignore_flags_parse_on_all_syncing_commands() {
        for command in ["sync", "upgrade", "add", "repair"] {
            let mut argv = vec!["mars", command];
            if command == "add" {
                argv.push("owner/repo");
            }
            argv.extend(["--ignore-requires-mars", "--ignore-requires-meridian"]);
            let cli = Cli::try_parse_from(argv).unwrap();
            match cli.command {
                Command::Sync(args) => {
                    assert!(args.ignore_requires_mars);
                    assert!(args.ignore_requires_meridian);
                }
                Command::Upgrade(args) => {
                    assert!(args.ignore_requires_mars);
                    assert!(args.ignore_requires_meridian);
                }
                Command::Add(args) => {
                    assert!(args.ignore_requires_mars);
                    assert!(args.ignore_requires_meridian);
                }
                Command::Repair(args) => {
                    assert!(args.ignore_requires_mars);
                    assert!(args.ignore_requires_meridian);
                }
                _ => panic!("unexpected command"),
            }
        }
    }
}
