//! `mars check [PATH]` — validate a source package before publishing.
//!
//! Scans a directory as a mars source package
//! (`agents/*.md`, `skills/*/SKILL.md`, or a flat root `SKILL.md`) and reports what is wrong with
//! it. What its files say is `mars_schema::check::check`'s, which `@meridian-flow/mars-schema`
//! exports too: a rule about a package's files goes there, not here. This command adds what needs
//! a machine: fetching `[dependencies]`, the `requires-mars` floor, hooks, plugin output, model
//! names and the harness field-loss preview. It needs no config and never reads `mars.lock`: what a
//! consumer gets is decided by the manifests, not by what this checkout last synced.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::MarsError;
use crate::package_prepare::{DiskTreeSource, FileFindings, source_label};

use mars_schema::check::Check;
use mars_schema::diagnostic::{PathSegment, SchemaDiagnostic, Severity};
use mars_schema::keys;
use mars_schema::ordered::OrderedValue;
use mars_schema::prepare::Classification;
use mars_schema::read::Reading;

use super::output;

/// Arguments for `mars check`.
#[derive(Debug, clap::Args)]
pub struct CheckArgs {
    /// Directory to validate as a source package (default: current directory).
    pub path: Option<PathBuf>,

    /// Show per-item detail for every lossy field: dropped restrictions, approximate mappings, quiet ones, and launch-time fields handled by meridian at spawn.
    #[arg(long)]
    pub verbose: bool,

    /// Don't fetch `[dependencies]`: pass or fail on the package's own files, and warn that skill, agent and model names it doesn't define were not checked. `mars version` always runs the full check.
    #[arg(long)]
    pub offline: bool,
}

/// A finding in a file of the package, as `--json` lists it under `diagnostics`.
#[derive(Debug, Serialize)]
struct FileFinding {
    source_path: String,
    /// The dependency whose Agent it is, for `skill-ref.dependency`.
    #[serde(skip_serializing_if = "Option::is_none")]
    dependency: Option<String>,
    /// The marketplace plugin whose file it is; `source_path` is in the plugin's folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin: Option<String>,
    code: String,
    severity: Severity,
    path: Vec<PathSegment>,
    message: String,
    /// What `mars check` prints, with the code and the file. `None` for a finding the
    /// diagnostic collector prints (it merges one unknown key across files).
    #[serde(skip)]
    line: Option<String>,
}

#[derive(Debug)]
pub(crate) struct CheckReport {
    agents: usize,
    skills: usize,
    exported_hooks: usize,
    mcp_servers: usize,
    bootstrap_docs: usize,
    model_aliases: usize,
    dependencies: usize,
    /// What `mars_schema::check::check` found, in its order.
    findings: Vec<FileFinding>,
    /// What only the binary can check.
    errors: Vec<String>,
}

impl CheckReport {
    /// A root that could not be read at all.
    fn failed(error: String) -> Self {
        Self {
            agents: 0,
            skills: 0,
            exported_hooks: 0,
            mcp_servers: 0,
            bootstrap_docs: 0,
            model_aliases: 0,
            dependencies: 0,
            findings: Vec::new(),
            errors: vec![error],
        }
    }

    /// Every error: the files' first, then the binary's.
    pub(crate) fn errors(&self) -> Vec<&str> {
        self.findings
            .iter()
            .filter(|finding| finding.severity == Severity::Error)
            .filter_map(|finding| finding.line.as_deref())
            .chain(self.errors.iter().map(String::as_str))
            .collect()
    }

    /// Every warning the files carry. Info findings are not warnings.
    fn file_warnings(&self) -> impl Iterator<Item = String> + '_ {
        self.findings
            .iter()
            .filter(|finding| finding.severity == Severity::Warning)
            .filter_map(|finding| finding.line.clone())
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    agents: usize,
    skills: usize,
    errors: Vec<String>,
    warnings: Vec<String>,
    diagnostics: Vec<&'a FileFinding>,
    /// A marketplace's plugins, in its order.
    #[serde(skip_serializing_if = "Option::is_none")]
    plugins: Option<Vec<JsonPlugin>>,
}

/// One plugin of a marketplace, as `--json` lists it under `plugins`. Its findings in files are
/// the top-level `diagnostics` that name it.
#[derive(Serialize)]
struct JsonPlugin {
    name: String,
    /// The plugin's folder in the marketplace (`""` is its root); `None` for one elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    /// `false` for a plugin in another repository, which the check does not fetch.
    checked: bool,
    /// Why the plugin was not checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    not_checked: Option<String>,
    agents: usize,
    skills: usize,
    errors: Vec<String>,
    warnings: Vec<String>,
}

/// What checking one package root found, before it is printed.
struct Verdict {
    report: CheckReport,
    /// The binary's findings that are not errors, in the order they print.
    diagnostics: Vec<crate::diagnostic::Diagnostic>,
}

impl Verdict {
    /// A plugin `mars add` would refuse: nothing of it was read.
    fn refused(plugin: &str, reason: &str) -> Self {
        Self {
            report: CheckReport::failed(format!(
                "[marketplace.plugin-refused] plugin `{plugin}` cannot be installed: {reason}"
            )),
            diagnostics: Vec::new(),
        }
    }

    fn warnings(&self) -> Vec<String> {
        let mut warnings: Vec<String> = self.report.file_warnings().collect();
        warnings.extend(self.diagnostics.iter().map(ToString::to_string));
        warnings
    }

    /// The text a check prints for one root. `outer_warnings` suppresses the `all checks passed`
    /// line when warnings from an enclosing marketplace file were printed above an unheaded root.
    fn print(&self, args: &CheckArgs, outer_warnings: bool) {
        let report = &self.report;
        let errors = report.errors();
        let clean = errors.is_empty();
        let mut summary = vec![
            format!("{} agents", report.agents),
            format!("{} skills", report.skills),
        ];
        if report.exported_hooks > 0 {
            summary.push(format!("{} exported hooks", report.exported_hooks));
        }
        if report.mcp_servers > 0 {
            summary.push(format!("{} MCP servers", report.mcp_servers));
        }
        if report.bootstrap_docs > 0 {
            summary.push(format!("{} bootstrap docs", report.bootstrap_docs));
        }
        if report.model_aliases > 0 {
            summary.push(format!("{} model aliases", report.model_aliases));
        }
        if report.dependencies > 0 {
            summary.push(format!("{} dependencies", report.dependencies));
        }
        println!("  {}", summary.join(", "));
        if clean {
            let validated = if args.offline {
                "the package's own files validate"
            } else {
                "source package validates"
            };
            println!("  {validated} for .mars/ canonical store and native harness targets");
        }
        println!();

        print_findings(&report.findings);
        for e in &report.errors {
            output::print_error(e);
        }
        output::print_diagnostics(&self.diagnostics, true);
        if !clean {
            println!();
            println!("  {} error(s) found", errors.len());
        } else if !outer_warnings
            && !report
                .findings
                .iter()
                .any(|finding| finding.severity == Severity::Warning)
            && !self.diagnostics.iter().any(|diag| diag.shown(false))
        {
            output::print_success("all checks passed");
        }
    }
}

fn print_findings(findings: &[FileFinding]) {
    for finding in findings {
        let Some(line) = &finding.line else { continue };
        match finding.severity {
            Severity::Error => output::print_error(line),
            Severity::Warning => output::print_diagnostics(
                &[crate::diagnostic::Diagnostic::new(
                    crate::diagnostic::DiagnosticLevel::Warning,
                    finding.code.clone(),
                    line.as_str(),
                )],
                false,
            ),
            Severity::Info => output::print_note(line),
        }
    }
}

/// Run `mars check`. `PATH` names the directory to check; without it, `--root` does.
///
/// `PATH` wins when both are given, because a host such as Meridian appends `--root <project>`
/// to every command it forwards, and `meridian mars check <package>` must check the package.
pub fn run(args: &CheckArgs, root: Option<&Path>, json: bool) -> Result<i32, MarsError> {
    let authored_base = match args.path.as_deref().or(root) {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => std::env::current_dir()?.join(path),
        None => std::env::current_dir()?,
    };

    if !authored_base.is_dir() {
        return Err(MarsError::Config(crate::error::ConfigError::Invalid {
            message: format!("{} is not a directory", authored_base.display()),
        }));
    }

    let source = DiskTreeSource::new(&authored_base, &authored_base.display().to_string())?;
    // A root that is not a marketplace is read again below, which reports what this read met.
    let Some(marketplace) = mars_schema::check::marketplace(&source) else {
        let verdict = check_root(&authored_base, None, args)?;
        let clean = verdict.report.errors().is_empty();
        if json {
            output::print_json(&JsonReport {
                agents: verdict.report.agents,
                skills: verdict.report.skills,
                errors: verdict
                    .report
                    .errors()
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                warnings: verdict.warnings(),
                diagnostics: verdict.report.findings.iter().collect(),
                plugins: None,
            });
        } else {
            verdict.print(args, false);
        }
        return Ok(if clean { 0 } else { 1 });
    };
    if let Some(error) = source.take_error() {
        return Err(error);
    }
    Ok(check_marketplace(
        &authored_base,
        &source,
        marketplace,
        args,
        json,
    ))
}

/// Check each plugin a marketplace lists in its own folder, as `mars add` would install it. One
/// listed plugin prints as a package does; with several, each finding names its plugin.
fn check_marketplace(
    base: &Path,
    source: &DiskTreeSource,
    marketplace: mars_schema::check::Marketplace,
    args: &CheckArgs,
    json: bool,
) -> i32 {
    use mars_schema::check::Listed;

    // The marketplace file's own findings come first, named by their file.
    let mut collector = crate::diagnostic::DiagnosticCollector::new();
    let own = file_findings(
        marketplace
            .diagnostics
            .iter()
            .map(|(path, found)| (path.as_str(), None, found.as_slice())),
        base,
        &mut collector,
    );
    let mut errors: Vec<String> = own
        .iter()
        .filter(|finding| finding.severity == Severity::Error)
        .filter_map(|finding| finding.line.clone())
        .collect();
    let mut warnings: Vec<String> = own
        .iter()
        .filter(|finding| finding.severity == Severity::Warning)
        .filter_map(|finding| finding.line.clone())
        .collect();
    let notes = collector.drain();
    warnings.extend(notes.iter().map(ToString::to_string));
    let own_warnings = own
        .iter()
        .any(|finding| matches!(finding.severity, Severity::Warning | Severity::Error))
        || notes.iter().any(|diag| diag.shown(false));

    let several = marketplace.entries.len() > 1;
    let attributed = |name: &str, line: String| {
        if several {
            format!("plugin `{name}`: {line}")
        } else {
            line
        }
    };
    let mut results: Vec<(JsonPlugin, Option<Verdict>)> = Vec::new();
    for entry in &marketplace.entries {
        let name = entry.name.as_str();
        let path = match &entry.source {
            mars_schema::claude::manifest::PluginSource::Local { path } => Some(path.clone()),
            _ => None,
        };
        let found = mars_schema::check::listed_plugin(source, entry);
        let (mut verdict, not_checked) = if let Some(error) = source.take_error() {
            (
                Some(Verdict {
                    report: CheckReport::failed(error.to_string()),
                    diagnostics: Vec::new(),
                }),
                None,
            )
        } else {
            match &found {
                Listed::Here { path, hint } => {
                    let root = if path.is_empty() {
                        base.to_path_buf()
                    } else {
                        base.join(path)
                    };
                    let verdict =
                        check_root(&root, Some(hint), args).unwrap_or_else(|error| Verdict {
                            report: CheckReport::failed(error.to_string()),
                            diagnostics: Vec::new(),
                        });
                    (Some(verdict), None)
                }
                Listed::Refused { reason } => (Some(Verdict::refused(name, reason)), None),
                Listed::Elsewhere { repository } => (
                    None,
                    Some(format!(
                        "plugin `{name}` was not checked: it is in {repository}, which `mars check` does not fetch; check it there"
                    )),
                ),
            }
        };
        let mut plugin = JsonPlugin {
            name: name.to_owned(),
            path,
            checked: verdict.is_some(),
            not_checked,
            agents: 0,
            skills: 0,
            errors: Vec::new(),
            warnings: Vec::new(),
        };
        if let Some(verdict) = &mut verdict {
            for finding in &mut verdict.report.findings {
                finding.plugin = Some(name.to_owned());
            }
            plugin.agents = verdict.report.agents;
            plugin.skills = verdict.report.skills;
            plugin.errors = verdict
                .report
                .errors()
                .into_iter()
                .map(str::to_owned)
                .collect();
            plugin.warnings = verdict.warnings();
            errors.extend(
                plugin
                    .errors
                    .iter()
                    .map(|line| attributed(name, line.clone())),
            );
            warnings.extend(
                plugin
                    .warnings
                    .iter()
                    .map(|line| attributed(name, line.clone())),
            );
        }
        results.push((plugin, verdict));
    }

    if json {
        let (plugins, verdicts): (Vec<_>, Vec<_>) = results.into_iter().unzip();
        let diagnostics = own
            .iter()
            .chain(
                verdicts
                    .iter()
                    .flatten()
                    .flat_map(|verdict| &verdict.report.findings),
            )
            .collect();
        let agents = plugins.iter().map(|plugin| plugin.agents).sum();
        let skills = plugins.iter().map(|plugin| plugin.skills).sum();
        output::print_json(&JsonReport {
            agents,
            skills,
            errors: errors.clone(),
            warnings,
            diagnostics,
            plugins: Some(plugins),
        });
        return if errors.is_empty() { 0 } else { 1 };
    }

    print_findings(&own);
    output::print_diagnostics(&notes, true);
    for (index, (plugin, verdict)) in results.iter().enumerate() {
        if several {
            if index > 0 {
                println!();
            }
            match &plugin.path {
                Some(path) if !path.is_empty() => {
                    println!("plugin `{}` ({path}):", plugin.name)
                }
                _ => println!("plugin `{}`:", plugin.name),
            }
        }
        match (verdict, &plugin.not_checked) {
            (Some(verdict), _) => verdict.print(args, !several && own_warnings),
            (None, Some(note)) => output::print_note(note),
            (None, None) => {}
        }
    }
    if several && !errors.is_empty() {
        println!();
        println!(
            "{} error(s) found in the marketplace's plugins",
            errors.len()
        );
    }
    if errors.is_empty() { 0 } else { 1 }
}

/// Check one package root, or with `plugin` that plugin of a marketplace, as its consumers read it.
fn check_root(
    base: &Path,
    plugin: Option<&mars_schema::inspect::PluginHint>,
    args: &CheckArgs,
) -> Result<Verdict, MarsError> {
    let mut publish_diag = crate::diagnostic::DiagnosticCollector::new();
    let Examined {
        lens,
        prepared,
        portable_hooks,
        dependency_aliases,
        mut report,
    } = examine(base, plugin, args.offline, &mut publish_diag)?;
    let dependencies_read = dependency_aliases.is_some();
    let known_aliases = crate::models::merged_runtime_aliases(
        &dependency_aliases.unwrap_or_default(),
        lens.manifest.as_ref().map(|config| &config.models),
    );
    let models_cache = crate::models::read_cache(
        crate::layout::Layout::project(base).store(),
        &crate::models::default_catalog_providers(),
    )
    .unwrap_or_default();
    for definition in &prepared.definitions {
        let Reading::Agent(reading) = &definition.reading else {
            continue;
        };
        let Some(profile) = reading.fields.as_ref() else {
            continue;
        };
        let list = crate::build::policy::ModelList::build::<()>(profile, &[], None);
        warn_unrunnable_on_pinned_harness(
            profile,
            &list,
            &definition.source_path,
            &definition.slug,
            &known_aliases,
            &mut publish_diag,
        );
        if dependencies_read {
            crate::compiler::warn_unknown_models(
                &definition.slug,
                &list,
                &known_aliases,
                &models_cache,
                &mut publish_diag,
            );
        }
    }
    if let Some(manifest) = authored_manifest(&lens)?
        && let Some(floor) = package_floor(&manifest, &prepared, &portable_hooks)
    {
        report.errors.extend(requires_mars_shortfall(&lens, &floor));
    }
    report_plugin_state(base, &lens, &mut publish_diag)?;
    let mut diagnostics = publish_diag.drain();
    diagnostics.extend(lossiness_diagnostics_for_check(
        &lens,
        &prepared,
        base,
        args.verbose,
    )?);
    let mut surfaced = Vec::new();
    for diagnostic in diagnostics {
        if diagnostic.level == crate::diagnostic::DiagnosticLevel::Error {
            report
                .errors
                .push(format!("[{}] {}", diagnostic.code, diagnostic.message));
        } else {
            surfaced.push(diagnostic);
        }
    }
    Ok(Verdict {
        report,
        diagnostics: surfaced,
    })
}

/// An agent that pins `harness:` and lists an alias that pins another harness: that entry can
/// never run, so the list says something the agent cannot do.
fn warn_unrunnable_on_pinned_harness(
    profile: &mars_schema::agent::AgentProfile,
    list: &crate::build::policy::ModelList,
    source_path: &str,
    slug: &str,
    aliases: &indexmap::IndexMap<String, crate::models::ModelAlias>,
    diag: &mut crate::diagnostic::DiagnosticCollector,
) {
    let Some(pinned) = &profile.harness else {
        return;
    };
    for entry in list.entries() {
        let other = aliases
            .get(&entry.token)
            .and_then(|alias| alias.harness.as_deref())
            .and_then(mars_schema::harness::parse)
            .filter(|harness| harness != pinned);
        if let Some(other) = other {
            diag.warn(
                "model-needs-other-harness",
                format!(
                    "{source_path}: agent `{slug}` pins `harness: {pinned}` and lists `{}`, an alias that pins `{other}`; it can never run here",
                    entry.token
                ),
            );
        }
    }
}

/// The Mars the package needs, from the keys it uses. `None` for a tree with no `[package]`:
/// `requires-mars` is a `[package]` key. `manifest` is the `mars.toml` text, as written for
/// `mars check`.
pub(crate) fn package_floor(
    manifest: &str,
    prepared: &mars_schema::prepare::Prepared,
    portable_hooks: &[String],
) -> Option<keys::Floor> {
    let manifest: toml::Table = manifest.parse().ok()?;
    manifest.get("package")?;
    let mut uses = keys::used(&manifest, keys::Document::Package);
    for definition in &prepared.definitions {
        let reading = match &definition.reading {
            Reading::Agent(reading) => reading,
            Reading::Skill(reading) => {
                if let Some(skill) = &reading.fields {
                    let companions = [
                        ("skills", !skill.skills.all().is_empty()),
                        ("subagents", !skill.subagents.is_empty()),
                    ];
                    uses.extend(
                        (companions.into_iter())
                            .filter(|(_, used)| *used)
                            .map(|(key, _)| keys::Used::skill_companions(&definition.slug, key)),
                    );
                }
                continue;
            }
            Reading::Manifest(_) => continue,
        };
        let Some(agent) = &reading.fields else {
            continue;
        };
        if agent.models.is_some() {
            uses.push(keys::Used::profile_models(&definition.slug));
        }
        if agent
            .models
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|entry| entry.overrides.append_instructions.is_some())
        {
            uses.push(keys::Used::profile_append_instructions(
                &definition.slug,
                "models[].append-instructions",
            ));
        }
        if agent
            .model_policies
            .iter()
            .any(|rule| rule.overrides.append_instructions.is_some())
        {
            uses.push(keys::Used::profile_append_instructions(
                &definition.slug,
                "model-policies[].override.append-instructions",
            ));
        }
        // An effort value an older Mars refuses fails its whole sync, in any package. Each as its
        // author wrote it: the reading holds only the parsed request, and a
        // floor message quotes the file.
        let written = |value: &OrderedValue| match value {
            OrderedValue::Null => Some(None),
            OrderedValue::String(text) => Some(Some(text.clone())),
            _ => None,
        };
        let own = reading
            .frontmatter
            .iter()
            .find(|(key, _)| key == "effort")
            .and_then(|(_, value)| written(value))
            .filter(|_| agent.effort.is_some())
            .map(|text| ("effort", text));
        let overrides = reading
            .frontmatter
            .iter()
            .find(|(key, _)| key == "model-policies")
            .and_then(|(_, value)| match value {
                OrderedValue::Array(rules) if !agent.model_policies.is_empty() => Some(rules),
                _ => None,
            })
            .into_iter()
            .flatten()
            .filter_map(|rule| match rule {
                OrderedValue::Object(rule) => match rule.get("override")? {
                    OrderedValue::Object(overrides) => overrides.get("effort"),
                    _ => None,
                },
                _ => None,
            })
            .filter_map(written)
            .map(|text| ("model-policies override `effort`", text));
        uses.extend(own.into_iter().chain(overrides).map(|(label, text)| {
            keys::Used::profile_effort(&definition.slug, label, text.as_deref())
        }));
    }
    // Only a schema 1 package states its tool rules in a form an older Mars can misread.
    if uses.iter().any(|used| used.key == "schema") {
        for definition in &prepared.definitions {
            let Reading::Agent(reading) = &definition.reading else {
                continue;
            };
            // Each rule as its author wrote it: the reading has already turned an MCP name into the
            // form older versions need, and a floor message quotes the file.
            let rules = reading
                .frontmatter
                .iter()
                .filter(|(key, _)| key == "tools")
                .filter_map(|(_, value)| match value {
                    OrderedValue::Object(rules) => Some(rules),
                    _ => None,
                })
                .flatten();
            for (rule, action) in rules {
                if let OrderedValue::String(action) = action {
                    uses.push(keys::Used::profile_rule(&definition.slug, rule, action));
                }
            }
        }
    }
    uses.extend(portable_hooks.iter().map(|name| keys::Used::hook(name)));
    keys::floor(uses)
}

/// What `mars version` writes into `requires-mars`: the floor, when the package states less.
pub(crate) fn requires_mars_to_write(base: &Path) -> Result<Option<keys::Floor>, MarsError> {
    let mut diag = crate::diagnostic::DiagnosticCollector::new();
    let (lens, prepared) =
        crate::resolve::PublishLens::load(base, None, FileFindings::Leave, &mut diag)?;
    let portable_hooks = crate::compiler::hooks::discover_hook_items(
        base,
        "this package",
        crate::compiler::hooks::HookSource::Project,
        &mut diag,
    )
    .map(|items| {
        items
            .into_iter()
            .filter(|item| item.def.portable().is_some())
            .map(|item| item.def.name)
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let Some(manifest) = authored_manifest(&lens)? else {
        return Ok(None);
    };
    Ok(package_floor(&manifest, &prepared, &portable_hooks)
        .filter(|floor| requires_mars_shortfall(&lens, floor).is_some()))
}

fn authored_manifest(lens: &crate::resolve::PublishLens) -> Result<Option<String>, MarsError> {
    if lens.manifest.is_none() {
        return Ok(None);
    }
    Ok(Some(std::fs::read_to_string(
        lens.package_root().join("mars.toml"),
    )?))
}

fn requires_mars_shortfall(
    lens: &crate::resolve::PublishLens,
    floor: &keys::Floor,
) -> Option<String> {
    let package = lens.manifest.as_ref()?.package.as_ref()?;
    mars_schema::package::requires_mars_shortfall(package.requires_mars.as_deref(), floor)
}

fn report_plugin_state(
    base: &Path,
    lens: &crate::resolve::PublishLens,
    diag: &mut crate::diagnostic::DiagnosticCollector,
) -> Result<(), MarsError> {
    let Some(config) = lens.manifest.as_ref() else {
        return Ok(());
    };
    if config.plugin.is_none() {
        return Ok(());
    }
    let metadata = match crate::build::plugin::validate_plugin_build(config) {
        Ok(metadata) => Some(metadata),
        Err(error) => {
            diag.warn("plugin-metadata", error.to_string());
            None
        }
    };

    let Some(metadata) = metadata else {
        return Ok(());
    };
    let state = crate::build::plugin::inspect_validated(base, &metadata)?;
    if let Some(message) = state.directory.message() {
        if matches!(
            state.directory,
            crate::build::plugin::PluginDirectoryState::Missing { .. }
        ) {
            diag.info("plugin-output-missing", message);
        } else {
            diag.warn("plugin-output", message);
        }
    }
    let messages = state
        .inputs
        .iter()
        .filter_map(|state| state.message())
        .chain(state.builder.iter().filter_map(|state| state.message()))
        .chain(state.version.iter().filter_map(|state| state.message()))
        .chain(state.root_files.iter().filter_map(|state| state.message()));
    for message in messages {
        diag.warn("plugin-output", message);
    }
    Ok(())
}

fn lossiness_diagnostics_for_check(
    lens: &crate::resolve::PublishLens,
    prepared: &mars_schema::prepare::Prepared,
    authored_root: &Path,
    verbose: bool,
) -> Result<Vec<crate::diagnostic::Diagnostic>, MarsError> {
    use crate::diagnostic::LossinessMode;

    let mode = if verbose {
        LossinessMode::Verbose
    } else {
        LossinessMode::Surface
    };
    crate::compiler::lossiness_preview::collect_prepared_source_lossiness_diagnostics(
        lens,
        prepared,
        authored_root,
        mode,
        "mars check --verbose",
    )
}

struct Examined {
    lens: crate::resolve::PublishLens,
    prepared: mars_schema::prepare::Prepared,
    portable_hooks: Vec<String>,
    /// The aliases `[dependencies]` define, as a sync would record them. `None` when a declared
    /// dependency was not read, so a name the package doesn't define may still be one of theirs.
    dependency_aliases: Option<indexmap::IndexMap<String, crate::models::ModelAlias>>,
    report: CheckReport,
}

/// Prepare the package, fetch its dependencies when it has any and `offline` is not set, and ask
/// `mars_schema::check::check` what is wrong with it.
fn examine(
    base: &Path,
    plugin: Option<&mars_schema::inspect::PluginHint>,
    offline: bool,
    diag: &mut crate::diagnostic::DiagnosticCollector,
) -> Result<Examined, MarsError> {
    // Before the package is read, which stops at the first link that leaves it.
    let links = bad_links(base)?;
    let (lens, prepared) =
        match crate::resolve::PublishLens::load(base, plugin, FileFindings::Leave, diag) {
            Ok(loaded) => loaded,
            Err(error) if !links.is_empty() => {
                return Err(MarsError::InvalidRequest {
                    message: format!(
                        "{}\nThe rest of the package was not checked: {error}",
                        links.join("\n")
                    ),
                });
            }
            Err(error) => return Err(error),
        };
    let links_ok = links.is_empty();
    let mut errors = links;

    // Both are required to fetch: `[package]` makes this a publishable package, and
    // `[dependencies]` are the packages a skill could come from. Uses only `[dependencies]`: the
    // lens drops `[local-dependencies]` and `mars.local.toml`.
    let is_package = lens
        .manifest
        .as_ref()
        .is_some_and(|manifest| manifest.package.is_some());
    let has_dependencies = lens
        .manifest
        .as_ref()
        .is_some_and(|manifest| !manifest.dependencies.is_empty());
    let mut dependencies = std::collections::BTreeMap::new();
    let mut dependency_aliases = None;
    if !has_dependencies {
        dependency_aliases = Some(indexmap::IndexMap::new());
    } else if offline || !is_package {
        let names = lens
            .effective
            .dependencies
            .keys()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        if is_package {
            diag.warn(
                "dependencies-unchecked",
                format!(
                    "[dependencies-unchecked] not the full check: `--offline` did not fetch {names}, so whether the dependencies resolve, and any skill, agent or model name not defined here, were not checked\n  hint: run `{}` with network access before publishing",
                    crate::types::managed_cmd("mars check")
                ),
            );
        } else if prepared
            .definitions
            .iter()
            .any(|definition| matches!(definition.reading, Reading::Agent(_)))
        {
            // Skill refs are judged: consumers of a tree with no `[package]` get no dependencies.
            diag.warn(
                "dependencies-unchecked",
                format!(
                    "[dependencies-unchecked] not the full check: mars.toml has no `[package]` section, so Mars did not fetch {names}, and model names not defined here were not checked\n  hint: add `[package]` to make this a publishable package; without it, consumers don't receive its `[dependencies]`"
                ),
            );
        }
    } else {
        let options = crate::resolve::ResolveOptions::default();
        match crate::resolve::resolve_publish_graph_from_config(&lens, &lens.effective, &options, diag)
        {
            Ok(graph) => {
                dependency_aliases =
                    Some(crate::models::dependency_aliases(&graph, &lens.effective));
                dependencies = graph
                    .nodes
                    .iter()
                    .map(|(name, node)| {
                        (name.to_string(), crate::resolve::portable_facts(&node.prepared))
                    })
                    .collect();
            }
            Err(error) => errors.push(format!(
                "[dependency-resolution] dependency graph resolution failed: {error}\n  hint: check network access; `mars check --offline` checks only this package's own files, and `mars version --force` bypasses the publish gate"
            )),
        }
    }

    let source = DiskTreeSource::new(base, &base.display().to_string())?;
    let mut root = prepared.clone();
    root.selection = crate::resolve::portable_facts(&prepared);
    let result = mars_schema::check::check(&source, &root, &dependencies);
    if let Some(error) = source.take_error() {
        return Err(error);
    }
    // The resolver fetched the whole graph, so a package the check lacks means the two disagree
    // about it, and `mars check` never passes with a ref unjudged.
    if dependency_aliases.is_some() {
        errors.extend(result.missing_dependencies.iter().map(|missing| {
            format!(
                "[dependency-incomplete] dependency `{}` was not in the resolved graph, so skill references were not checked",
                missing.name
            )
        }));
        errors.extend(result.unreadable_dependencies.iter().map(|unreadable| {
            format!(
                "[dependency-incomplete] dependency `{}` could not be read, so skill references were not checked",
                unreadable.name
            )
        }));
    }
    if !result.missing_dependencies.is_empty() || !result.unreadable_dependencies.is_empty() {
        dependency_aliases = None;
    }
    let package_manifest = lens
        .manifest
        .as_ref()
        .filter(|manifest| manifest.package.is_some());
    if let Some(manifest) = package_manifest {
        errors.extend(crate::config::routing_less_package_aliases(
            &manifest.models,
        ));
    }
    let model_aliases = package_manifest.map_or(0, |manifest| manifest.models.len());
    let dependency_count = package_manifest.map_or(0, |manifest| manifest.dependencies.len());
    let contents = crate::discover::consumer_contents(
        base,
        "this package",
        &prepared,
        model_aliases,
        dependency_count,
        false,
        diag,
    );
    let portable_hooks = crate::compiler::hooks::check_portable_hooks(&contents.hooks, diag);
    errors.extend(contents.errors.iter().cloned());
    // A copy stops at the first bad link, which is already reported.
    if contents.errors.is_empty()
        && links_ok
        && let Err(error) = crate::staging::try_materialize(base, &prepared)
    {
        errors.push(error.to_string());
    }

    let readable = !matches!(
        prepared.classification,
        Classification::Invalid | Classification::SchemaNewer { .. }
    );
    if readable && contents.is_empty() && contents.errors.is_empty() {
        let missing_package_content = lens
            .manifest
            .as_ref()
            .filter(|manifest| manifest.package.is_none())
            .and_then(|manifest| {
                match (
                    !manifest.models.is_empty(),
                    !manifest.dependencies.is_empty(),
                ) {
                    (true, true) => Some("`[models]` and `[dependencies]`"),
                    (true, false) => Some("`[models]`"),
                    (false, true) => Some("`[dependencies]`"),
                    (false, false) => None,
                }
            });
        if let Some(what) = missing_package_content {
            errors.push(format!(
                "mars.toml has no `[package]` section, so consumers will not receive its {what} — add `[package]` to make this a publishable package"
            ));
        } else {
            errors.push(
                "nothing for consumers to receive (no agents, skills, exported hooks, MCP servers, bootstrap docs, model aliases, or dependencies) — is this a mars source package?"
                    .to_string(),
            );
        }
    }

    let report = CheckReport {
        agents: contents.agents,
        skills: contents.skills,
        exported_hooks: contents.exported_hooks,
        mcp_servers: contents.mcp_servers,
        bootstrap_docs: contents.bootstrap_docs,
        model_aliases: contents.model_aliases,
        dependencies: contents.dependencies,
        findings: file_findings(check_entries(&result), base, diag),
        errors,
    };
    Ok(Examined {
        lens,
        prepared,
        portable_hooks,
        dependency_aliases,
        report,
    })
}

/// Each link in the package that a consumer would not get, read as a download of it holds it
/// (`source::package_tree`), with the package folder as the root a link may not leave: a path
/// install refuses one that leaves it. Every link is judged, wherever it is: discovery looks for
/// items in any folder, and a hidden folder inside an item ships with it.
fn bad_links(base: &Path) -> Result<Vec<String>, MarsError> {
    let tree = crate::source::package_tree::package_tree(base)?;
    let mut errors: Vec<String> = tree
        .copies()
        .left_out
        .into_iter()
        .map(|link| {
            format!(
                "[link-left-out] `{}`: its link {}",
                link.path,
                link.reason.describe("the package folder"),
            )
        })
        .collect();
    if let Some(last) = errors.last_mut() {
        last.push_str(&format!(
            "\n  hint: a link must reach a file or folder inside the package folder, the only one a path install reads; point each one there or delete it; see {}",
            mars_schema::diagnostic::doc_ref("publishing.md", "Links inside a package"),
        ));
    }
    Ok(errors)
}

/// The first component of `path` under `base` that is a symlink, as a path under `base`.
fn symlink_within(base: &Path, path: &str) -> Option<String> {
    let mut walked = base.to_path_buf();
    let mut relative = std::path::PathBuf::new();
    for component in Path::new(path).components() {
        walked.push(component);
        relative.push(component);
        if std::fs::symlink_metadata(&walked).is_ok_and(|meta| meta.is_symlink()) {
            return Some(relative.display().to_string());
        }
    }
    None
}

/// The findings of `check` by file: the root's own, then each dependency's.
fn check_entries(result: &Check) -> Vec<(&str, Option<&str>, &[SchemaDiagnostic])> {
    let own = result
        .diagnostics
        .iter()
        .map(|(path, found)| (path.as_str(), None, found.as_slice()));
    let dependencies = result
        .dependency_diagnostics
        .iter()
        .flat_map(|(dependency, files)| {
            files.iter().map(move |(path, found)| {
                (path.as_str(), Some(dependency.as_str()), found.as_slice())
            })
        });
    own.chain(dependencies).collect()
}

/// Findings by file, each named by its file. A dependency's own Agent is named by the dependency.
fn file_findings<'a>(
    found: impl IntoIterator<Item = (&'a str, Option<&'a str>, &'a [SchemaDiagnostic])>,
    base: &Path,
    diag: &mut crate::diagnostic::DiagnosticCollector,
) -> Vec<FileFinding> {
    let label = source_label(base);
    let mut findings = Vec::new();
    for (source_path, dependency, diagnostics) in found {
        let label = match dependency {
            Some(dependency) => format!("dependency `{dependency}` {source_path}"),
            None => label(source_path),
        };
        for diagnostic in diagnostics {
            let mut message = diagnostic.message.clone();
            if diagnostic.code == "definition.duplicate-name"
                && dependency.is_none()
                && let Some(link) = symlink_within(base, source_path)
            {
                message.push_str(&format!(
                    "; `{link}` is a symlink, so the same file has two names"
                ));
            }
            // One note per unknown key, across the files that carry it.
            let line = if diagnostic.code == "field.unknown" {
                diag.schema(
                    diagnostic,
                    &label,
                    crate::diagnostic::Owner::Own { dir: base },
                );
                None
            } else {
                Some(format!("[{}] {label}: {message}", diagnostic.code))
            };
            findings.push(FileFinding {
                source_path: source_path.to_owned(),
                dependency: dependency.map(str::to_owned),
                plugin: None,
                code: diagnostic.code.clone(),
                severity: diagnostic.severity,
                path: diagnostic.path.clone(),
                message,
                line,
            });
        }
    }
    findings
}

pub(crate) fn check_dir(base: &Path) -> Result<CheckReport, MarsError> {
    let mut diag = crate::diagnostic::DiagnosticCollector::new();
    let Examined { mut report, .. } = examine(base, None, false, &mut diag)?;
    for diagnostic in diag.drain() {
        if diagnostic.level == crate::diagnostic::DiagnosticLevel::Error {
            report
                .errors
                .push(format!("[{}] {}", diagnostic.code, diagnostic.message));
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use mars_schema::diagnostic::Severity;
    use tempfile::TempDir;

    fn has_finding(report: &super::CheckReport, code: &str, severity: Severity) -> bool {
        report
            .findings
            .iter()
            .any(|finding| finding.code == code && finding.severity == severity)
    }

    fn write_agent(path: &Path, filename: &str, skills: &[&str]) {
        let agents = path.join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        let skills_str = skills.join(", ");
        std::fs::write(
            agents.join(format!("{filename}.md")),
            format!(
                "---\nname: {filename}\ndescription: test agent\nskills: [{skills_str}]\n---\n# Agent"
            ),
        )
        .unwrap();
    }

    fn write_agent_content(path: &Path, filename: &str, content: &str) {
        let agents = path.join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(agents.join(format!("{filename}.md")), content).unwrap();
    }

    fn write_dep_package(path: &Path, name: &str, version: &str, skills: &[&str]) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(
            path.join("mars.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nschema = 1\n\n[dependencies]\n"),
        )
        .unwrap();
        for skill_name in skills {
            let skill_dir = path.join("skills").join(skill_name);
            std::fs::create_dir_all(&skill_dir).unwrap();
            std::fs::write(
                skill_dir.join("SKILL.md"),
                format!("---\nname: {skill_name}\ndescription: test skill\n---\n# Skill"),
            )
            .unwrap();
        }
    }

    fn toml_path(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    #[test]
    fn check_accepts_flat_skill_repo() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("SKILL.md"),
            "---\nname: flat-skill\ndescription: flat layout\n---\n# Flat skill",
        )
        .unwrap();

        let args = super::CheckArgs {
            path: Some(dir.path().to_path_buf()),
            verbose: false,
            offline: false,
        };
        let code = super::run(&args, None, true).unwrap();
        assert_eq!(code, 0);
    }

    #[test]
    fn check_no_dependencies_errors_for_missing_skill() {
        let dir = TempDir::new().unwrap();
        write_agent(dir.path(), "coder", &["missing-skill"]);

        let report = super::check_dir(dir.path()).unwrap();
        assert!(
            has_finding(&report, "skill-ref.missing", Severity::Error),
            "expected error for missing-skill: {:?}",
            report.findings
        );
    }

    #[test]
    fn check_errors_for_malformed_agent_model_policy() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("mars.toml"),
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\nschema = 1\n",
        )
        .unwrap();
        write_agent_content(
            dir.path(),
            "browser-tester",
            "---\nname: browser-tester\ndescription: browser test\nmodel-policies:\n  - match:\n      alias: gpt55\n      model: gpt-5.5\n---\n# Browser Tester",
        );

        let report = super::check_dir(dir.path()).unwrap();

        let joined = report.errors().join("\n");
        assert!(
            joined.contains("model-policies[0].match"),
            "expected model-policies match error: {joined}"
        );
    }

    #[test]
    fn check_with_unresolvable_dep_fails_closed_with_remediation_hint() {
        let dir = TempDir::new().unwrap();
        write_agent(dir.path(), "coder", &["some-skill"]);
        std::fs::write(
            dir.path().join("mars.toml"),
            "[package]\nschema = 1\nname = \"test-pkg\"\nversion = \"0.1.0\"\n\n[dependencies]\ndep = { path = \"/nonexistent-mars-dep-xyz-abc\" }\n",
        )
        .unwrap();

        let report = super::check_dir(dir.path()).unwrap();
        assert!(
            !report.errors().is_empty(),
            "expected errors when dep cannot be resolved"
        );
        let joined = report.errors().join("\n");
        assert!(
            joined.contains("mars version --force"),
            "error must include remediation hint: {joined}"
        );
    }

    #[test]
    fn check_missing_skill_in_resolved_graph_is_error() {
        let dir = TempDir::new().unwrap();
        let dep_dir = TempDir::new().unwrap();

        write_dep_package(dep_dir.path(), "dep-pkg", "0.1.0", &["provided-skill"]);

        write_agent(dir.path(), "coder", &["missing-skill"]);
        std::fs::write(
            dir.path().join("mars.toml"),
            format!(
                "[package]\nschema = 1\nname = \"test-pkg\"\nversion = \"0.1.0\"\n\n[dependencies]\ndep = {{ path = \"{}\" }}\n",
                toml_path(dep_dir.path())
            ),
        )
        .unwrap();

        let report = super::check_dir(dir.path()).unwrap();
        assert!(
            !report.errors().is_empty(),
            "expected error for missing skill, got: {:?}",
            report.errors
        );
        let joined = report.errors().join("\n");
        assert!(
            joined.contains("coder"),
            "error must name the agent: {joined}"
        );
        assert!(
            joined.contains("missing-skill"),
            "error must name the missing skill: {joined}"
        );
        assert!(
            joined.contains("searched:"),
            "error must list searched packages: {joined}"
        );
        assert!(
            joined.contains("hint:"),
            "error must include remediation guidance: {joined}"
        );
    }

    #[test]
    fn check_skill_provided_by_path_dep_passes() {
        let dir = TempDir::new().unwrap();
        let dep_dir = TempDir::new().unwrap();

        write_dep_package(dep_dir.path(), "dep-pkg", "0.1.0", &["ext-skill"]);
        write_agent(dir.path(), "coder", &["ext-skill"]);
        std::fs::write(
            dir.path().join("mars.toml"),
            format!(
                "[package]\nschema = 1\nname = \"test-pkg\"\nversion = \"0.1.0\"\n\n[dependencies]\ndep = {{ path = \"{}\" }}\n",
                toml_path(dep_dir.path())
            ),
        )
        .unwrap();

        let report = super::check_dir(dir.path()).unwrap();
        assert!(
            report.errors().is_empty(),
            "expected no errors when skill is in dep: {:?}",
            report.errors
        );
    }

    #[test]
    fn check_local_dependency_skill_does_not_satisfy_ref() {
        let dir = TempDir::new().unwrap();
        let local_dep_dir = TempDir::new().unwrap();

        write_dep_package(local_dep_dir.path(), "local-dep", "0.1.0", &["local-skill"]);
        write_agent(dir.path(), "coder", &["local-skill"]);
        std::fs::write(
            dir.path().join("mars.toml"),
            format!(
                "[package]\nschema = 1\nname = \"test-pkg\"\nversion = \"0.1.0\"\n\n[dependencies]\n\n[local-dependencies]\nlocal-dep = {{ path = \"{}\" }}\n",
                toml_path(local_dep_dir.path())
            ),
        )
        .unwrap();

        let report = super::check_dir(dir.path()).unwrap();
        assert!(
            has_finding(&report, "skill-ref.missing", Severity::Error),
            "local-skill from [local-dependencies] must not satisfy ref in publish gate: {:?}",
            report.findings
        );
    }

    #[test]
    fn check_local_dep_skill_not_available_when_regular_dep_present() {
        let dir = TempDir::new().unwrap();
        let regular_dep_dir = TempDir::new().unwrap();
        let local_dep_dir = TempDir::new().unwrap();

        write_dep_package(
            regular_dep_dir.path(),
            "regular-dep",
            "0.1.0",
            &["unrelated-skill"],
        );
        write_dep_package(
            local_dep_dir.path(),
            "local-dep",
            "0.1.0",
            &["local-only-skill"],
        );
        write_agent(dir.path(), "coder", &["local-only-skill"]);
        std::fs::write(
            dir.path().join("mars.toml"),
            format!(
                "[package]\nschema = 1\nname = \"test-pkg\"\nversion = \"0.1.0\"\n\n[dependencies]\nregular = {{ path = \"{}\" }}\n\n[local-dependencies]\nlocal = {{ path = \"{}\" }}\n",
                toml_path(regular_dep_dir.path()),
                toml_path(local_dep_dir.path())
            ),
        )
        .unwrap();

        let report = super::check_dir(dir.path()).unwrap();
        assert!(
            !report.errors().is_empty(),
            "skill from [local-dependencies] must not satisfy ref in publish gate — expected error: {:?}",
            report.errors
        );
        let joined = report.errors().join("\n");
        assert!(
            joined.contains("local-only-skill"),
            "error must name the missing skill: {joined}"
        );
    }

    #[test]
    fn check_invalid_config_reports_error_instead_of_falling_back_to_local_only() {
        let dir = TempDir::new().unwrap();
        write_agent(dir.path(), "coder", &["missing-skill"]);
        // Intentionally invalid TOML (Windows-style path escapes in basic string).
        std::fs::write(
            dir.path().join("mars.toml"),
            "[package]\nschema = 1\nname = \"test-pkg\"\nversion = \"0.1.0\"\n\n[dependencies]\ndep = { path = \"C:\\Users\\dev\\dep\" }\n",
        )
        .unwrap();

        let error = super::check_dir(dir.path()).unwrap_err().to_string();
        assert!(
            error.contains("TOML parse error"),
            "an invalid mars.toml must fail the check, not fall back to local-only warnings: {error}"
        );
    }

    #[test]
    fn check_reports_each_file_finding_once() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("mars.toml"),
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\nschema = 1\n",
        )
        .unwrap();
        write_agent_content(
            dir.path(),
            "a",
            "---\nname: dup\ndescription: first\napproval: nonsense\n---\n# A",
        );
        write_agent_content(
            dir.path(),
            "b",
            "---\nname: dup\ndescription: second\n---\n# B",
        );

        let report = super::check_dir(dir.path()).unwrap();

        let errors = report.errors();
        assert_eq!(
            errors
                .iter()
                .filter(|error| error.starts_with("[field.value]"))
                .count(),
            1,
            "a `prepare` error prints once: {errors:?}"
        );
        let warnings: Vec<String> = report.file_warnings().collect();
        assert_eq!(
            warnings
                .iter()
                .filter(|warning| warning.starts_with("[definition.name-mismatch]"))
                .count(),
            2,
            "a mismatched name prints once per file: {warnings:?}"
        );
    }
}
