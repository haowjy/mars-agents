//! `mars add <dependency>` — add or update a dependency, then sync.

use crate::error::{ConfigError, MarsError};
use crate::source::parse;
use crate::sync::mutation::link_changes;
use crate::sync::{
    ConfigMutation, DependencyUpsertChange, ResolutionMode, SyncOptions, SyncRequest,
};
use crate::types::SourceName;
use mars_schema::dependency::{Entry, Source};
use mars_schema::filter::FilterConfig;
use mars_schema::names::{ItemName, SourceSubpath};
use std::path::Path;

use super::output;
use super::progress::TerminalProgress;
use crate::progress::ProgressSink;

/// Arguments for `mars add`.
#[derive(Debug, clap::Args)]
pub struct AddArgs {
    /// Source specifiers (one or more): owner/repo, owner/repo@version, URL, or local path.
    #[arg(required = true)]
    pub sources: Vec<String>,

    /// Root the fetched source at a package subdirectory.
    #[arg(long)]
    pub subpath: Option<String>,

    /// Install one plugin from the Claude marketplace at this source.
    #[arg(long)]
    pub plugin: Option<String>,

    /// Only install specific agents from this source.
    #[arg(long, value_delimiter = ',')]
    pub agents: Vec<String>,

    /// Only install specific skills from this source.
    #[arg(long, value_delimiter = ',')]
    pub skills: Vec<String>,

    /// Exclude specific items from this source.
    #[arg(long, value_delimiter = ',')]
    pub exclude: Vec<String>,

    /// Install only skills from this source (no agents).
    #[arg(long)]
    pub only_skills: bool,

    /// Install only agents (plus their transitive skill deps) from this source.
    #[arg(long)]
    pub only_agents: bool,

    /// Apps to install the package into, as `mars link` names them: `--link claude`,
    /// `--link claude,codex`. Adds to the apps the project links and drops none. Without it, a
    /// project's first package links the app folders already in it.
    #[arg(long, value_name = "APP")]
    pub link: Vec<String>,

    /// Ignore package `requires-mars` version constraints.
    #[arg(long)]
    pub ignore_requires_mars: bool,

    /// Ignore package `requires-meridian` version constraints.
    #[arg(long)]
    pub ignore_requires_meridian: bool,

    #[command(flatten)]
    pub host: super::sync::HostArg,
}

#[derive(Debug)]
struct ParsedDependency {
    name: SourceName,
    entry: Entry,
}

pub fn run(
    args: &AddArgs,
    ctx: &super::MarsContext,
    explicit_root: Option<&Path>,
    json: bool,
) -> Result<i32, MarsError> {
    let has_filters = !args.agents.is_empty()
        || !args.skills.is_empty()
        || !args.exclude.is_empty()
        || args.only_skills
        || args.only_agents;

    if has_filters && args.sources.len() > 1 {
        return Err(MarsError::InvalidRequest {
            message: "filters may only be used when adding exactly one source".to_string(),
        });
    }
    if args.subpath.is_some() && args.sources.len() != 1 {
        return Err(MarsError::InvalidRequest {
            message: "--subpath requires exactly one source argument".to_string(),
        });
    }
    if args.plugin.is_some() && args.sources.len() != 1 {
        return Err(MarsError::InvalidRequest {
            message: "--plugin requires exactly one source argument".to_string(),
        });
    }

    let filter_config = build_filter_config(args);

    let mutations: Vec<(SourceName, Entry)> = args
        .sources
        .iter()
        .map(|source| {
            let mut parsed = parse_dependency_specifier(
                source,
                args.subpath.as_deref(),
                args.plugin.as_deref(),
            )?;
            if let Source::Path { path } = &mut parsed.entry.source {
                *path = super::manifest_cli_path(path, explicit_root, ctx.layout.root())?;
            }
            let entry = Entry {
                filter: filter_config.clone(),
                ..parsed.entry
            };
            // The rules of `mars.toml`, under the dependency's real name, before anything is written.
            let (entry, _) = Entry::read(
                parsed.name.as_ref(),
                entry.into(),
                mars_schema::dependency::Strictness::Consumer,
            )
            .map_err(crate::error::ConfigError::from)?;
            Ok((parsed.name, entry))
        })
        .collect::<Result<Vec<_>, MarsError>>()?;

    let links = links(args, ctx)?;

    let progress = TerminalProgress::new(json);

    // Adding a package already there takes the newest release its spec allows; nothing else moves.
    let request = SyncRequest {
        resolution: ResolutionMode::Maximize {
            targets: mutations.iter().map(|(name, _)| name.clone()).collect(),
            bump: false,
        },
        mutation: Some(ConfigMutation::UpsertDependencies {
            entries: mutations,
            link: links.directories,
        }),
        options: SyncOptions {
            ignore_requires_mars: args.ignore_requires_mars,
            ignore_requires_meridian: args.ignore_requires_meridian,
            host: args.host.host()?,
            progress: Some(progress.shared()),
            ..SyncOptions::default()
        },
        recovery: Default::default(),
        lossiness_mode: crate::diagnostic::LossinessMode::Written,
    };

    let report = crate::sync::execute(ctx, &request)?;
    progress.clear();

    if !json && report.exit_code() == 0 {
        print_dependency_messages(&report.dependency_changes);
        for directory in &links.added {
            let why = if links.found {
                format!(
                    " (found in this folder; `{}` undoes it)",
                    crate::layout::root_cmd(&format!("unlink {directory}"))
                )
            } else {
                String::new()
            };
            output::print_success(&format!("linked `{directory}`{why}"));
        }
    }

    if json {
        let mut value = output::sync_report_json(&report);
        let primary = (report.dependency_changes.iter())
            .find_map(|change| report.primary_agents.get(&change.name));
        if let (Some(object), Some(agent)) = (value.as_object_mut(), primary) {
            object.insert("declared_primary_agent".to_string(), agent.as_str().into());
        }
        value["links"] = links.added.into();
        value["links_found"] = links.found.into();
        output::print_json(&value);
    } else {
        output::print_sync_report(&report, false, false);
    }
    Ok(report.exit_code())
}

/// The apps an add links: all it names in `mars.toml`, the ones not named there before, and
/// whether it found them in the folder rather than being told.
#[derive(Default)]
struct Links {
    directories: Vec<String>,
    added: Vec<String>,
    found: bool,
}

/// What `--link` names, checked as `mars link` checks it. Without it, the app folders already there
/// when this is the project's first package: `targets` is unset in `mars.toml` and
/// `mars.local.toml`, and no `[package]` says the folders may be the author's, for development. A
/// project that already has packages keeps `targets` unset, because naming one app there would stop
/// launches from routing to the others. Retired and generic folders are no app's, so only a
/// harness's target directory counts.
fn links(args: &AddArgs, ctx: &super::MarsContext) -> Result<Links, MarsError> {
    let layout = &ctx.layout;
    if layout.kind() == crate::layout::RootKind::User {
        if !args.link.is_empty() {
            return Err(MarsError::InvalidRequest {
                message: format!(
                    "`--link` does not apply to the user level: it has no targets, and its packages reach the apps each project links when that project syncs. Run `{}` in a project instead",
                    crate::types::managed_cmd("mars link <app>")
                ),
            });
        }
        return Ok(Links::default());
    }
    let named = super::target::linkable_directories(&args.link, layout)?;
    // `mars add` initialized the project before this if it had none.
    let (config, local) = crate::config::load_config_with_local(layout)?;
    let found = named.is_empty();
    let chosen = config.package.is_some()
        || !config.dependencies.is_empty()
        || config.settings.targets.is_some()
        || local.settings.targets.is_some();
    let directories = if !found {
        named
    } else if chosen {
        Vec::new()
    } else {
        (mars_schema::harness::ALL.iter())
            .map(|id| crate::target::for_harness(*id).name())
            .filter(|directory| layout.target(directory).is_dir())
            .collect()
    };
    let added = (directories.iter())
        .filter(|directory| link_changes(&config, &local, directory, false).0)
        .cloned()
        .collect();
    Ok(Links {
        directories,
        added,
        found,
    })
}

fn build_filter_config(args: &AddArgs) -> FilterConfig {
    FilterConfig {
        agents: if args.agents.is_empty() {
            None
        } else {
            Some(
                args.agents
                    .iter()
                    .map(|v| ItemName::from(v.as_str()))
                    .collect(),
            )
        },
        skills: if args.skills.is_empty() {
            None
        } else {
            Some(
                args.skills
                    .iter()
                    .map(|v| ItemName::from(v.as_str()))
                    .collect(),
            )
        },
        exclude: if args.exclude.is_empty() {
            None
        } else {
            Some(
                args.exclude
                    .iter()
                    .map(|v| ItemName::from(v.as_str()))
                    .collect(),
            )
        },
        rename: None,
        only_skills: args.only_skills,
        only_agents: args.only_agents,
    }
}

fn parse_dependency_specifier(
    spec: &str,
    explicit_subpath: Option<&str>,
    plugin: Option<&str>,
) -> Result<ParsedDependency, MarsError> {
    let parsed = parse::parse(spec).map_err(|e| {
        MarsError::Config(ConfigError::Invalid {
            message: e.to_string(),
        })
    })?;

    let explicit_subpath = explicit_subpath
        .map(|value| {
            SourceSubpath::new(value).map_err(|e| {
                MarsError::Config(ConfigError::Invalid {
                    message: e.to_string(),
                })
            })
        })
        .transpose()?;
    let source = match (parsed.url.clone(), parsed.path.clone()) {
        (Some(url), None) => Source::Git {
            url: url.to_string(),
        },
        (None, Some(path)) => Source::Path { path },
        _ => {
            return Err(MarsError::InvalidRequest {
                message: format!("`{spec}` is neither a git source nor a path"),
            });
        }
    };
    let subpath = merge_subpath(parsed.subpath.clone(), explicit_subpath)?;
    let name = derive_dependency_name(&parsed, subpath.as_ref(), plugin)?;

    Ok(ParsedDependency {
        name: SourceName::from(name),
        entry: Entry {
            version: parsed.version,
            subpath,
            plugin: plugin.map(str::to_owned),
            ..Entry::from_source(source)
        },
    })
}

fn merge_subpath(
    parsed_subpath: Option<SourceSubpath>,
    explicit_subpath: Option<SourceSubpath>,
) -> Result<Option<SourceSubpath>, MarsError> {
    match (parsed_subpath, explicit_subpath) {
        (Some(parsed), Some(explicit)) if parsed != explicit => Err(MarsError::InvalidRequest {
            message: format!(
                "conflicting subpath input: source provides `{parsed}` but --subpath provides `{explicit}`"
            ),
        }),
        (Some(parsed), Some(_)) => Ok(Some(parsed)),
        (Some(parsed), None) => Ok(Some(parsed)),
        (None, Some(explicit)) => Ok(Some(explicit)),
        (None, None) => Ok(None),
    }
}

/// The repository name, then what picks a package inside it: a `subpath` or a marketplace
/// plugin (the two never combine), so each plugin of one marketplace has its own name.
fn derive_dependency_name(
    parsed: &parse::ParsedSourceSpec,
    subpath: Option<&SourceSubpath>,
    plugin: Option<&str>,
) -> Result<String, MarsError> {
    let root_name = parsed.name.split('/').next().ok_or_else(|| {
        MarsError::Config(ConfigError::Invalid {
            message: format!("cannot derive dependency name from `{}`", parsed.raw),
        })
    })?;

    Ok(match (subpath, plugin) {
        (Some(subpath), _) => format!("{root_name}/{}", subpath.as_str()),
        (None, Some(plugin)) => format!("{root_name}/{plugin}"),
        (None, None) => root_name.to_string(),
    })
}

fn print_dependency_messages(changes: &[DependencyUpsertChange]) {
    for change in changes {
        if change.already_exists {
            output::print_info(&format!(
                "dependency `{}` already exists — updated",
                change.name
            ));
            if let Some(old_filter) = &change.old_filter
                && old_filter != &change.new_filter
            {
                output::print_info(&format!(
                    "filters changed: {} → {}",
                    format_filter(old_filter),
                    format_filter(&change.new_filter)
                ));
            }
        } else {
            output::print_info(&format!("added dependency `{}`", change.name));
        }
    }
}

fn format_filter(filter: &FilterConfig) -> String {
    if filter.only_skills {
        return "only_skills=true".to_string();
    }
    if filter.only_agents {
        return "only_agents=true".to_string();
    }

    let mut parts = Vec::new();
    if let Some(agents) = &filter.agents {
        parts.push(format!("agents=[{}]", format_item_names(agents)));
    }
    if let Some(skills) = &filter.skills {
        parts.push(format!("skills=[{}]", format_item_names(skills)));
    }
    if let Some(exclude) = &filter.exclude {
        parts.push(format!("exclude=[{}]", format_item_names(exclude)));
    }

    if parts.is_empty() {
        "all".to_string()
    } else {
        parts.join(", ")
    }
}

fn format_item_names(items: &[ItemName]) -> String {
    items
        .iter()
        .map(|item| item.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_github_shorthand() {
        let parsed = parse_dependency_specifier("meridian-flow/meridian-base", None, None).unwrap();
        assert_eq!(parsed.name, "meridian-base");
        assert_eq!(
            parsed.entry.url(),
            Some("https://github.com/meridian-flow/meridian-base")
        );
        assert!(parsed.entry.path().is_none());
        assert!(parsed.entry.version.is_none());
    }

    #[test]
    fn parse_github_shorthand_with_version() {
        let parsed =
            parse_dependency_specifier("meridian-flow/meridian-base@v0.5.0", None, None).unwrap();
        assert_eq!(parsed.name, "meridian-base");
        assert_eq!(
            parsed.entry.url(),
            Some("https://github.com/meridian-flow/meridian-base")
        );
        assert_eq!(parsed.entry.version.as_deref(), Some("v0.5.0"));
    }

    #[test]
    fn parse_full_url() {
        let parsed = parse_dependency_specifier(
            "github.com/meridian-flow/meridian-dev-workflow@v2",
            None,
            None,
        )
        .unwrap();
        assert_eq!(parsed.name, "meridian-dev-workflow");
        assert_eq!(
            parsed.entry.url(),
            Some("https://github.com/meridian-flow/meridian-dev-workflow")
        );
        assert_eq!(parsed.entry.version.as_deref(), Some("v2"));
    }

    #[test]
    fn parse_https_url() {
        let parsed =
            parse_dependency_specifier("https://github.com/someone/cool-agents.git", None, None)
                .unwrap();
        assert_eq!(parsed.name, "cool-agents");
        assert_eq!(
            parsed.entry.url(),
            Some("https://github.com/someone/cool-agents")
        );
    }

    #[test]
    fn parse_ssh_url() {
        let parsed =
            parse_dependency_specifier("git@github.com:someone/cool-agents.git", None, None)
                .unwrap();
        assert_eq!(parsed.name, "cool-agents");
        assert_eq!(
            parsed.entry.url(),
            Some("git@github.com:someone/cool-agents.git")
        );
        assert!(parsed.entry.version.is_none());
    }

    #[test]
    fn parse_ssh_url_keeps_at_suffix_in_path() {
        let parsed =
            parse_dependency_specifier("git@github.com:someone/cool-agents.git@v2", None, None)
                .unwrap();
        assert_eq!(parsed.name, "cool-agents");
        assert_eq!(
            parsed.entry.url(),
            Some("git@github.com:someone/cool-agents.git")
        );
        assert_eq!(parsed.entry.version.as_deref(), Some("v2"));
    }

    #[test]
    fn parse_local_path_relative() {
        let parsed = parse_dependency_specifier("./my-agents", None, None).unwrap();
        assert_eq!(parsed.name, "my-agents");
        assert!(parsed.entry.url().is_none());
        assert_eq!(parsed.entry.path(), Some(Path::new("./my-agents")));
    }

    #[test]
    fn parse_local_path_parent() {
        let parsed = parse_dependency_specifier("../meridian-dev-workflow", None, None).unwrap();
        assert_eq!(parsed.name, "meridian-dev-workflow");
        assert!(parsed.entry.url().is_none());
        assert_eq!(
            parsed.entry.path(),
            Some(Path::new("../meridian-dev-workflow"))
        );
    }

    #[test]
    fn parse_local_path_absolute() {
        let parsed = parse_dependency_specifier("/home/dev/agents", None, None).unwrap();
        assert_eq!(parsed.name, "agents");
        assert!(parsed.entry.url().is_none());
        assert_eq!(parsed.entry.path(), Some(Path::new("/home/dev/agents")));
    }

    #[test]
    fn parse_source_embedded_subpath() {
        let parsed = parse_dependency_specifier("owner/repo/plugins/foo", None, None).unwrap();
        assert_eq!(parsed.name, "repo/plugins/foo");
        assert_eq!(
            parsed.entry.subpath.as_ref().map(SourceSubpath::as_str),
            Some("plugins/foo")
        );
    }

    #[test]
    fn parse_explicit_subpath_merges_when_source_has_none() {
        let parsed =
            parse_dependency_specifier("gitlab:group/subgroup/repo", Some("plugins/foo"), None)
                .unwrap();
        assert_eq!(parsed.name, "repo/plugins/foo");
        assert_eq!(
            parsed.entry.subpath.as_ref().map(SourceSubpath::as_str),
            Some("plugins/foo")
        );
    }

    #[test]
    fn conflicting_subpath_is_rejected() {
        let err = parse_dependency_specifier("owner/repo/plugins/foo", Some("plugins/bar"), None)
            .unwrap_err();
        assert!(matches!(err, MarsError::InvalidRequest { .. }));
    }

    #[test]
    fn format_filter_all() {
        assert_eq!(format_filter(&FilterConfig::default()), "all");
    }

    #[test]
    fn format_filter_only_modes() {
        assert_eq!(
            format_filter(&FilterConfig {
                only_skills: true,
                ..FilterConfig::default()
            }),
            "only_skills=true"
        );
        assert_eq!(
            format_filter(&FilterConfig {
                only_agents: true,
                ..FilterConfig::default()
            }),
            "only_agents=true"
        );
    }

    #[test]
    fn format_filter_lists() {
        assert_eq!(
            format_filter(&FilterConfig {
                agents: Some(vec!["reviewer".into(), "planner".into()]),
                ..FilterConfig::default()
            }),
            "agents=[reviewer,planner]"
        );
        assert_eq!(
            format_filter(&FilterConfig {
                exclude: Some(vec!["legacy".into()]),
                ..FilterConfig::default()
            }),
            "exclude=[legacy]"
        );
    }
}
