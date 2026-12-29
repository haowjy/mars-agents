//! Target-state validation: skill reference checks and config-side dangle
//! detection after renames.
//!
//! Called from `build_target` against the post-prune, post-rewrite target state.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;

use crate::compiler::skills::graph::SkillGraph;
use crate::config::{ConfigFile, EffectiveDependency};
use crate::diagnostic::{Diagnostic, DiagnosticCollector, DiagnosticLevel, Owner};
use crate::error::MarsError;
use crate::layer::Layer;
use crate::local_source::{LocalDiscoveredItem, LocalItemContent};
use crate::lock::RecordRef;
use crate::resolve::ResolvedGraph;
use crate::sync::LoadedConfig;
use crate::sync::layers::HostSkills;
use crate::sync::target::{ExplicitRename, TargetItem, TargetState, default_dest_path};
use crate::types::{DestPath, SourceName};
use mars_schema::filter::FilterMode;
use mars_schema::item::{DefinitionKind, ItemKind};
use mars_schema::prepare::PreparedDefinition;
use mars_schema::skill_graph;
use mars_schema::skill_overlay::AgentSkillsOverlay;

/// The project's own source, whose items are not a graph node: its `[package] uses-providers`
/// (`None` without a `[package]` table) and the folder its items are authored in, the package
/// root for a package and `.mars-src` otherwise.
pub(crate) struct OwnSource<'a> {
    pub dir: std::path::PathBuf,
    pub declared: Option<&'a [String]>,
}

impl<'a> OwnSource<'a> {
    pub(crate) fn new(layout: &crate::layout::Layout, declared: Option<&'a [String]>) -> Self {
        let dir = match declared {
            Some(_) => layout.root().to_path_buf(),
            None => layout.local_source(),
        };
        Self { dir, declared }
    }
}

/// The one judge of the skill refs of Agents and skills in a sync and a plugin build, against what is
/// installed, and the only place that combines a package's declaration with this machine:
/// selection places refs and never judges them, and `provided` (the skills a host makes available
/// here, whatever the targets; `None` where they must not count, as in plugin builds) is read only
/// here. A ref's declaration is its source's
/// `[package] uses-providers`, `None` for a source without a `[package]` table.
pub(crate) fn validate_skill_refs(
    target: &TargetState,
    graph: &ResolvedGraph,
    provided: Option<&HostSkills>,
    own: &OwnSource<'_>,
    held_back_skills: &HashSet<String>,
    config: &ConfigSkills<'_>,
    diag: &mut DiagnosticCollector,
) {
    let available_skills: HashSet<String> = target
        .items
        .values()
        .filter(|item| item.id.kind == ItemKind::Skill)
        .map(|item| item.id.name.to_string())
        .chain(held_back_skills.iter().cloned())
        .collect();
    // A project copy that gave way to the user level's is still what everyone else gets.
    let displaced: HashSet<&str> = target
        .displaced_items()
        .iter()
        .filter(|item| item.id.kind == ItemKind::Skill)
        .map(|item| item.id.name.as_str())
        .collect();
    let user_only: HashMap<&str, &str> = target
        .items
        .values()
        .filter(|item| {
            item.id.kind == ItemKind::Skill
                && matches!(
                    Layer::of(item.source_name.as_str()),
                    Layer::User | Layer::UserOwn
                )
                && !displaced.contains(item.id.name.as_str())
        })
        .map(|item| (item.id.name.as_str(), item.source_name.as_str()))
        .collect();

    let excluded = excluded_skills(graph, config.dependencies);
    let source = |name: &SourceName| match graph.nodes.get(name) {
        Some(node) => (node.owner(), node.declared()),
        None => (Owner::Own { dir: &own.dir }, own.declared),
    };
    let skills = (target.items.values()).filter(|item| item.id.kind == ItemKind::Skill);
    for item in target.agents().chain(skills) {
        let agent = item.id.name.as_str();
        let content = item.content();
        let (kind, installed) = if item.id.kind == ItemKind::Skill {
            let skill = mars_schema::skill::read(&content).fields;
            (DefinitionKind::Skill, skill.map(|skill| skill.skills))
        } else {
            let agent = mars_schema::agent::read(&content).fields;
            (DefinitionKind::Agent, agent.map(|agent| agent.skills))
        };
        let installed = installed.unwrap_or_default();
        let overlay = match kind {
            DefinitionKind::Agent => (config.overlay)(item),
            DefinitionKind::Skill => None,
        };
        let skills = match overlay {
            Some(overlay) => overlay.apply(&installed),
            None => installed.clone(),
        };
        let installed = installed.all();
        let project_agent = !crate::layer::is_machine_local(item.source_name.as_str());
        for skill_name in &skills.all() {
            let from_config =
                (!installed.contains(skill_name)).then(|| (config.file)(agent, skill_name));
            let package = (item.packages_add.skills.iter())
                .find(|(skill, _)| skill == skill_name)
                .map(|(_, by)| by);
            let (owner, declared) = match from_config {
                // A config file is nobody's package, so it declares no provider.
                Some(_) => (Owner::Own { dir: &own.dir }, None),
                None => source(package.unwrap_or(&item.source_name)),
            };
            let (named_by, listed_in) = match (&from_config, package) {
                (Some((_, file)), _) => {
                    let table = format!("`[agents.{}.skills]`", toml_edit::Key::new(agent));
                    (format!("{table} in {file}"), "that table")
                }
                (None, Some(_)) => {
                    let slug = (item.renamed.as_ref()).map_or(agent, |rename| &rename.slug);
                    let table = format!("`[package.agents.{}.skills]`", toml_edit::Key::new(slug));
                    (format!("{table}{}", owner.whose()), "that table")
                }
                (None, None) => (
                    format!("{kind} `{agent}`{}", owner.whose()),
                    match kind {
                        DefinitionKind::Agent => "the agent's `skills`",
                        DefinitionKind::Skill => "the skill's `skills`",
                    },
                ),
            };
            let tier = from_config.map(|(tier, _)| tier);
            let reference = SkillRef {
                kind,
                named_by: &named_by,
                listed_in,
                skill_name,
                owner,
                declared,
                excluded_from: excluded.get(skill_name).map(String::as_str),
                provided_here: provided.is_some_and(|names| names.contains(skill_name)),
                // A user's or a machine's own config file is not what anyone else runs with.
                user_only: user_only
                    .get(skill_name.as_str())
                    .copied()
                    .filter(|_| project_agent && tier.is_none_or(|t| t == ConfigFile::Project)),
            };
            let Some(found) = classify_skill_ref(&reference, &available_skills) else {
                continue;
            };
            match tier {
                None => diag.hold_skill_ref(owner, skill_name, &item.dest_path, found),
                // No lock record holds a config line, so it is said until it is fixed. A user
                // config serves every project, and need not fit each one.
                Some(ConfigFile::User) => diag.info(found.code, found.message),
                Some(_) => diag.extend(vec![found]),
            }
        }
    }
}

/// The skills a direct dependency has and its `exclude` leaves out, each with that dependency's
/// label.
fn excluded_skills(
    graph: &ResolvedGraph,
    dependencies: &IndexMap<SourceName, EffectiveDependency>,
) -> HashMap<String, String> {
    let mut excluded = HashMap::new();
    for (name, dependency) in dependencies {
        let (FilterMode::Exclude(names), Some(node)) = (&dependency.filter, graph.nodes.get(name))
        else {
            continue;
        };
        for definition in &node.prepared.definitions {
            let path = format!("skills/{}", definition.slug);
            if definition.kind == DefinitionKind::Skill
                && mars_schema::selection::excludes(names, &definition.slug, &path)
            {
                excluded
                    .entry(definition.slug.clone())
                    .or_insert_with(|| crate::layer::source_label(name.as_str()).to_string());
            }
        }
    }
    excluded
}

/// `skill-ref.self` and `skill-ref.load-cycle` among the installed skills. Neither changes what
/// loads: a walk ends at a skill it has seen. So each is a warning to whoever can edit one of the
/// skills, and a note on a dependency's.
pub(crate) fn report_skill_graph(
    target: &TargetState,
    graph: &ResolvedGraph,
    own_dir: &Path,
    diag: &mut DiagnosticCollector,
) {
    let skills = SkillGraph::of(target.items.values());
    let owners: HashMap<&str, Owner<'_>> = (target.items.values())
        .filter(|item| item.id.kind == ItemKind::Skill)
        .map(|item| {
            let node = graph.nodes.get(&item.source_name);
            let owner = node.map_or(Owner::Own { dir: own_dir }, |node| node.owner());
            (item.id.name.as_str(), owner)
        })
        .collect();
    let mut report = |names: &[String], code: &'static str, message: String| {
        let editable = (names.iter())
            .any(|name| !matches!(owners.get(name.as_str()), Some(Owner::Dependency(_))));
        let level = if editable {
            DiagnosticLevel::Warning
        } else {
            DiagnosticLevel::Info
        };
        let records = (names.iter())
            .map(|name| RecordRef::Item(format!("skill/{name}")))
            .collect();
        diag.hold_any(records, Diagnostic::new(level, code, message));
    };
    for (name, skill) in skills.iter() {
        if skill
            .declared
            .skills
            .all()
            .iter()
            .any(|named| named == name)
        {
            let whose = owners.get(name).map_or_else(String::new, |o| o.whose());
            report(
                &[name.to_owned()],
                "skill-ref.self",
                format!("skill `{name}`{whose} names itself in `skills`, which does nothing"),
            );
        }
    }
    let cycles = skill_graph::load_cycles(skills.iter().map(|(name, _)| name), |name| {
        skills.declared(name)
    });
    for cycle in cycles {
        let mut sources: Vec<String> = (cycle.iter())
            .filter_map(|name| owners.get(name.as_str()))
            .map(|owner| owner.whose())
            .collect();
        sources.dedup();
        // One source can be named once; several would need one each.
        let whose = match sources.as_slice() {
            [source] => source.as_str(),
            _ => "",
        };
        let message = format!(
            "skill {}{whose}; loading any of them loads them all",
            skill_graph::cycle_text(&cycle)
        );
        report(&cycle, "skill-ref.load-cycle", message);
    }
}

/// What the config files do to the skills of the installed agents: `[agents.<name>.skills]`, and
/// the `exclude` of a dependency.
pub(crate) struct ConfigSkills<'a> {
    pub dependencies: &'a IndexMap<SourceName, EffectiveDependency>,
    pub overlay: &'a dyn Fn(&TargetItem) -> Option<&'a AgentSkillsOverlay>,
    /// The file that adds a skill to an agent, and what to call it.
    pub file: &'a dyn Fn(&str, &str) -> (ConfigFile, String),
}

/// The highest config file whose `[agents.<agent>.skills]` adds `skill`.
pub(crate) fn skill_config_file(
    loaded: &LoadedConfig,
    agent: &str,
    skill: &str,
) -> (ConfigFile, String) {
    let adds = |agents: &indexmap::IndexMap<String, crate::config::AgentOverlay>| {
        agents
            .get(agent)
            .and_then(|overlay| overlay.skills.as_ref())
            .is_some_and(|skills| skills.added().any(|name| name == skill))
    };
    let tier = if adds(&loaded.local.agents) {
        ConfigFile::Local
    } else if adds(&loaded.config.agents) {
        ConfigFile::Project
    } else {
        ConfigFile::User
    };
    let file = loaded.effective.project.file(tier);
    (tier, config_label(file, tier))
}

/// Warns of a `fanout`, `[agents.<name>]` or `[skills.<name>]` name that no longer means the item it
/// was written for: a rename left it behind, or a Mars before 0.54 matched it to another item. That
/// Mars applied `[agents.<name>]` and `fanout` in native agent files by an agent's frontmatter
/// `name`, and gave both sides of a clash between packages a name of its own. Judged from what is
/// written now, never from the lock, so it is said until it is fixed. A name that fits nothing here
/// says nothing: a user-level entry serves every project.
pub(crate) fn warn_misapplied_config_names(
    explicit_renames: &[ExplicitRename],
    target: &TargetState,
    loaded: &LoadedConfig,
    diag: &mut DiagnosticCollector,
) {
    let names = ConfigNames::new(explicit_renames, target);
    let project = &loaded.effective.project;
    let files = |in_file: &dyn Fn(ConfigFile) -> bool| {
        let found: Vec<String> = [ConfigFile::Project, ConfigFile::Local]
            .into_iter()
            .filter(|tier| in_file(*tier))
            .map(|tier| config_label(project.file(tier), tier))
            .collect();
        if found.is_empty() {
            config_label(project.file(ConfigFile::User), ConfigFile::User)
        } else {
            found.join(" and ")
        }
    };

    let fanout = files(&|tier| match tier {
        ConfigFile::Local => loaded.local.settings.meridian.fanout.is_some(),
        _ => {
            loaded.config.settings.meridian.fanout.is_some()
                && loaded.local.settings.meridian.fanout.is_none()
        }
    });
    for name in project.settings.meridian_fanout_agents() {
        let location = format!("`{name}` in [settings.meridian.fanout] of {fanout}");
        names.check(name, ItemKind::Agent, &location, diag);
    }
    for name in project.agents.keys() {
        let file = files(&|tier| match tier {
            ConfigFile::Local => loaded.local.agents.contains_key(name),
            _ => loaded.config.agents.contains_key(name),
        });
        let location = format!("[agents.{}] in {file}", toml_edit::Key::new(name));
        names.check(name, ItemKind::Agent, &location, diag);
    }
    for name in project.skills.keys() {
        let file = files(&|tier| match tier {
            ConfigFile::Local => loaded.local.skills.contains_key(name),
            _ => loaded.config.skills.contains_key(name),
        });
        let location = format!("[skills.{}] in {file}", toml_edit::Key::new(name));
        names.check(name, ItemKind::Skill, &location, diag);
    }
}

fn config_label(file: Option<&Path>, tier: ConfigFile) -> String {
    match (tier, file) {
        (ConfigFile::Project, _) => crate::layout::CONFIG_FILE.to_string(),
        (ConfigFile::Local, _) => crate::layout::LOCAL_CONFIG_FILE.to_string(),
        (ConfigFile::User, Some(file)) => file.display().to_string(),
        (ConfigFile::User, None) => "your user config".to_string(),
    }
}

/// What the names in config can mean.
struct ConfigNames<'a> {
    /// The source of each installed item.
    installed: HashMap<(ItemKind, &'a str), &'a str>,
    /// The installed agents whose frontmatter `name` is another name, by that name.
    declared: HashMap<String, Vec<(&'a str, &'a str)>>,
    renames: &'a [ExplicitRename],
    /// The items two or more of the project's packages offer, by the name a Mars before 0.54 gives
    /// each copy: the name they share, and the copy's source.
    clash: HashMap<(ItemKind, String), (&'a str, &'a str)>,
}

impl<'a> ConfigNames<'a> {
    fn new(renames: &'a [ExplicitRename], target: &'a TargetState) -> Self {
        let mut installed = HashMap::new();
        let mut declared: HashMap<String, Vec<(&str, &str)>> = HashMap::new();
        let mut offered: HashMap<(ItemKind, &str), Vec<&str>> = HashMap::new();
        for item in target.items.values() {
            let (kind, name, source) = (
                item.id.kind,
                item.id.name.as_str(),
                item.source_name.as_str(),
            );
            installed.insert((kind, name), source);
            offered.entry((kind, name)).or_default().push(source);
            if kind == ItemKind::Agent
                && let Some(other) = mars_schema::agent::read(&item.content())
                    .fields
                    .and_then(|profile| profile.name)
                    .filter(|other| other != name)
            {
                declared.entry(other).or_default().push((name, source));
            }
        }
        for left_out in target.yielded_items() {
            offered
                .entry((left_out.kind, left_out.name.as_str()))
                .or_default()
                .push(left_out.source.as_str());
        }
        let mut clash = HashMap::new();
        for ((kind, name), mut sources) in offered {
            sources.retain(|source| Layer::of(source) == Layer::Project);
            if sources.len() > 1 {
                for source in sources {
                    let old = format!("{name}__{}", source.replace(['/', '\\'], "-"));
                    clash.insert((kind, old), (name, source));
                }
            }
        }
        Self {
            installed,
            declared,
            renames,
            clash,
        }
    }

    /// `location` is the entry and its file.
    fn check(&self, name: &str, kind: ItemKind, location: &str, diag: &mut DiagnosticCollector) {
        let from = |source: &str| match Layer::of(source) {
            Layer::Own => crate::layout::root_noun().to_string(),
            _ => format!("`{}`", crate::layer::source_label(source)),
        };
        let now = self.installed.get(&(kind, name)).copied();
        let declared = match kind {
            ItemKind::Agent => self.declared.get(name),
            _ => None,
        };
        if let Some(agents) = declared {
            let meant = agents
                .iter()
                .map(|(agent, source)| format!("`{agent}` from {}", from(source)))
                .collect::<Vec<_>>()
                .join(", ");
            let effect = match now {
                Some(source) => format!("applies to agent `{name}` from {}", from(source)),
                None => "applies to no agent".to_string(),
            };
            let until = match now {
                Some(_) => format!(
                    ". This warning stops once no other agent's `name` is `{name}`: correct it, or `mars rename` that agent"
                ),
                None => String::new(),
            };
            diag.warn_advisory(
                "config-agent-not-filename",
                format!(
                    "{location} {effect}. In native agent files, Mars before 0.54 applied it to {meant}, whose `name` is `{name}`; an agent now goes by its filename, so write that if you meant it{until}",
                ),
            );
            return;
        }
        if now.is_some() {
            return;
        }
        let renamed: Vec<&str> = self
            .renames
            .iter()
            .filter(|rename| rename.kind == kind && rename.original_name == name)
            .map(|rename| rename.new_name.as_str())
            .collect();
        if !renamed.is_empty() {
            diag.warn_advisory(
                "config-rename-dangle",
                format!(
                    "{location} no longer matches an installed {kind} after rename (now: {}); update the config",
                    renamed.join(", "),
                ),
            );
        } else if let Some(&(current, source)) = self.clash.get(&(kind, name.to_string())) {
            let now = match self.installed.get(&(kind, current)).copied() {
                Some(winner) if winner == source => format!("Write `{current}` instead"),
                Some(winner) => format!(
                    "That copy is not installed now: `{current}` is the one from {}. Write `{current}` if you want it there, or `rename` the copy from {} to install both",
                    from(winner),
                    from(source),
                ),
                None => "That copy is not installed now".to_string(),
            };
            diag.warn_advisory(
                "config-rename-dangle",
                format!(
                    "{location} applies to no {kind}. More than one package has `{current}`, and `{name}` is what Mars before 0.54 calls the copy from {}. {now}",
                    from(source),
                ),
            );
        }
    }
}

/// Say which dependency skills give a harness their base `SKILL.md` because their variant for it
/// cannot be read. `copies` are the harness variants this run reads, each with the target it
/// writes; a plugin build has no target, and its losses are news at once. The project's own
/// skills are not here: a broken variant of theirs stopped the run (`skill.variant-invalid` from
/// `package_prepare`).
pub(crate) fn report_skill_variants(
    target: &TargetState,
    graph: &ResolvedGraph,
    copies: &[(&'static str, Option<&str>)],
    diag: &mut DiagnosticCollector,
) -> Result<(), MarsError> {
    for item in target
        .items
        .values()
        .filter(|item| item.id.kind == ItemKind::Skill)
    {
        let Some(node) = graph.nodes.get(&item.source_name) else {
            continue;
        };
        for &(harness, target_root) in copies {
            if target_root.is_some_and(|root| {
                !crate::layer::offered_to(item.source_name.as_str(), item.id.kind, root)
            }) {
                continue;
            }
            let selected = crate::compiler::variants::select_skill(&item.source_path, "", harness)?;
            let Some(variant) = selected.unreadable else {
                continue;
            };
            let owner = node.owner();
            let fix = match owner {
                // The item is read from a snapshot of this folder.
                Owner::Own { dir } | Owner::Path { dir, .. } => {
                    let file = variant
                        .path
                        .strip_prefix(&node.rooted_ref.package_root)
                        .map_or_else(|_| variant.path.clone(), |file| dir.join(file));
                    format!("Fix `{}`", file.display())
                }
                Owner::Dependency(source) => format!(
                    "Its author has to fix it, and {} takes a newer release",
                    crate::diagnostic::newer_release(source)
                ),
            };
            diag.hold_any(
                target_root
                    .map(|root| RecordRef::output(root, item.dest_path.as_str()))
                    .into_iter()
                    .collect(),
                Diagnostic::warning(
                    "skill.variant-invalid",
                    format!(
                        "skill `{}`{}: `variants/{harness}/SKILL.md` cannot be read ({}), so \
                         {harness} gets the base skill's text instead. {fix}",
                        item.id.name,
                        owner.whose(),
                        variant.error
                    ),
                ),
            );
        }
    }
    Ok(())
}

/// Report the body links of every installed skill that stop resolving once the skills are
/// installed, judged against the whole installed tree (`target.items`, every source) after the
/// consumer's filters and renames. That is the graph's packages
/// (a plugin build's root among them) and `local_items`, the project's own `.mars-src` and
/// package skills, which sync merged into `target`. A skill that is not installed has no links
/// checked, though it can still be a link target. The rule and its coverage are
/// `mars_schema::links::check`.
pub(crate) fn report_skill_links(
    target: &TargetState,
    graph: &ResolvedGraph,
    local_items: &[LocalDiscoveredItem],
    diag: &mut DiagnosticCollector,
) {
    let installed: Vec<&str> = target
        .items
        .values()
        .map(|item| item.dest_path.as_str())
        .collect();
    let skill_dests: HashMap<(&SourceName, &Path), &DestPath> = target
        .items
        .values()
        .filter(|item| item.id.kind == ItemKind::Skill)
        .map(|item| {
            (
                (&item.source_name, item.source_path.as_path()),
                &item.dest_path,
            )
        })
        .collect();

    for (source_name, node) in &graph.nodes {
        let skills = node
            .prepared
            .definitions
            .iter()
            .map(|definition| {
                let item = crate::discover::definition_item(definition, &definition.output_path);
                let dest = skill_dests
                    .get(&(
                        source_name,
                        node.rooted_ref
                            .package_root
                            .join(item.source_path)
                            .as_path(),
                    ))
                    .map(|dest| dest.as_str());
                (definition, dest)
            })
            .collect::<Vec<_>>();
        let package = crate::package_prepare::dependency_name(&node.prepared, source_name);
        for (definition, diagnostic) in mars_schema::links::check(&skills, &installed) {
            diag.schema(
                &diagnostic,
                &format!("{package}: {}", definition.source_path),
                graph.owner(source_name),
            );
        }
    }

    // Each authored root is its own package: a link's target is named by that root's layout.
    let mut roots: Vec<(&Path, Vec<(&PreparedDefinition, DestPath)>)> = Vec::new();
    for item in local_items {
        let LocalItemContent::Prepared { definition, .. } = &item.content else {
            continue;
        };
        if definition.kind != DefinitionKind::Skill {
            continue;
        }
        let dest = default_dest_path(ItemKind::Skill, &definition.slug);
        match roots.iter_mut().find(|(root, _)| *root == item.root) {
            Some((_, skills)) => skills.push((definition, dest)),
            None => roots.push((&item.root, vec![(definition, dest)])),
        }
    }
    for (root, skills) in &roots {
        let skills = skills
            .iter()
            .map(|(definition, dest)| (*definition, Some(dest.as_str())))
            .collect::<Vec<_>>();
        for (definition, diagnostic) in mars_schema::links::check(&skills, &installed) {
            diag.schema(
                &diagnostic,
                &crate::package_prepare::source_label(root)(&definition.source_path),
                Owner::Own { dir: root },
            );
        }
    }
}

/// What a skill ref needs checked: `declared` is the `uses-providers` of the source of the Agent
/// or skill that has it, `Some` exactly when that source has a `[package]` table; a source without one (a
/// consumer project's own items, the user level's `.mars-src`) needs no declaration.
/// `provided_here` is whether a host makes the name available on this machine
/// (`sync::layers::HostSkills`).
pub(crate) struct SkillRef<'a> {
    /// What has the ref, or would through the table that `named_by` is.
    pub kind: DefinitionKind,
    /// The Agent or skill, or the table that gives an Agent the skill, and whose it is.
    pub named_by: &'a str,
    /// Where to take the name out.
    pub listed_in: &'a str,
    pub skill_name: &'a str,
    pub owner: Owner<'a>,
    pub declared: Option<&'a [String]>,
    /// The dependency whose `exclude` leaves the skill out.
    pub excluded_from: Option<&'a str>,
    pub provided_here: bool,
    /// For a project's Agent or skill, the user-level source of a skill nothing in the project supplies:
    /// it is installed here and missing for everyone else.
    pub user_only: Option<&'a str>,
}

/// The report for one skill ref that the installed skills do not satisfy, or satisfy only for this
/// user; `None` when they do for everyone.
/// The one place a ref is judged, so sync, validate and plugin builds word it alike.
pub(crate) fn classify_skill_ref(
    reference: &SkillRef<'_>,
    available_skills: &HashSet<String>,
) -> Option<Diagnostic> {
    let SkillRef {
        kind,
        named_by,
        listed_in,
        skill_name,
        owner,
        declared,
        excluded_from,
        provided_here,
        user_only,
    } = *reference;
    let (others_do, it_does) = match kind {
        DefinitionKind::Agent => ("runs the agent", "the agent runs"),
        DefinitionKind::Skill => ("loads the skill", "the skill loads"),
    };
    if let Some(source) = user_only {
        let edit_agent = match owner {
            Owner::Own { .. } | Owner::Path { .. } => format!(", or remove it from {listed_in}"),
            // An installer can't edit a package's items.
            Owner::Dependency(_) => String::new(),
        };
        return Some(Diagnostic::new(
            DiagnosticLevel::Warning,
            "user-only-skill",
            format!(
                "{named_by} uses skill `{skill_name}`, which only your {} supplies; anyone \
                 else {others_do} without it. Add the skill to this project{edit_agent}",
                crate::layer::source_label(source),
            ),
        ));
    }
    if available_skills.contains(skill_name) {
        return None;
    }
    let own_level = match owner {
        Owner::Own { .. } | Owner::Path { .. } => DiagnosticLevel::Warning,
        Owner::Dependency(_) => DiagnosticLevel::Info,
    };
    Some(match mars_schema::provider::provider_of(skill_name) {
        // The package declares the provider: the ref is valid wherever it supplies the skill, and
        // says so where it does not.
        Some(provider)
            if mars_schema::provider::deferred_provider(skill_name, declared).is_some() =>
        {
            if provided_here {
                return None;
            }
            Diagnostic::new(
                DiagnosticLevel::Warning,
                "provided-skill-unavailable",
                format!(
                    "{named_by} references skill `{skill_name}`, which provider \
                     `{provider}` supplies; it is not provided here, so {it_does} without it"
                ),
            )
        }
        // Provided here. An item whose source has no `[package]` table (a consumer project's own,
        // the user level's) needs nothing declared, so the ref is satisfied; a package that does not declare the provider
        // would not resolve it for consumers.
        Some(provider) if provided_here => {
            declared?;
            Diagnostic::new(
                own_level,
                "provided-skill-undeclared",
                format!(
                    "{named_by} references skill `{skill_name}`, provided here by \
                     `{provider}`, but this package's `[package] uses-providers` does not list \
                     `{provider}`; consumers will not resolve it"
                ),
            )
        }
        _ => {
            let excluded_from =
                excluded_from.filter(|_| mars_schema::provider::provider_of(skill_name).is_none());
            if let Some(dependency) = excluded_from {
                return Some(Diagnostic::new(
                    DiagnosticLevel::Warning,
                    "missing-skill",
                    format!(
                        "{named_by} references skill `{skill_name}`, which the `exclude` of \
                         dependency `{dependency}` leaves out; take it off that list to install it"
                    ),
                ));
            }
            let suggestion = find_suggestion(skill_name, available_skills)
                .map_or(String::new(), |name| format!(" (did you mean `{name}`?)"));
            let fix = match owner {
                Owner::Dependency(source) => format!(
                    "; its author has to ship the skill, and {} takes a newer release",
                    crate::diagnostic::newer_release(source)
                ),
                _ if !suggestion.is_empty() => String::new(),
                Owner::Own { dir } | Owner::Path { dir, .. } => {
                    match mars_schema::provider::provider_of(skill_name) {
                        // A package's consumers resolve the ref only if it is declared, as
                        // `mars check` says.
                        Some(provider) if declared.is_some() => format!(
                            "; {}",
                            mars_schema::provider::undeclared_provider_hint(provider)
                        ),
                        Some(provider) => format!(
                            "; no package ships it, and `{provider}` has not provided it here"
                        ),
                        None => format!(
                            "; create it in {}, or remove it from {listed_in}",
                            dir.join("skills").join(skill_name).display()
                        ),
                    }
                }
            };
            // It runs or loads without a skill it declares, so this is a warning whoever shipped it.
            Diagnostic::new(
                DiagnosticLevel::Warning,
                "missing-skill",
                format!("{named_by} references missing skill `{skill_name}`{suggestion}{fix}"),
            )
        }
    })
}

pub(crate) fn find_suggestion(missing: &str, available: &HashSet<String>) -> Option<String> {
    let missing_lower = missing.to_lowercase();

    let mut candidates: Vec<&String> = available.iter().collect();
    candidates.sort();

    for name in candidates {
        let name_lower = name.to_lowercase();
        if name_lower.contains(&missing_lower) || missing_lower.contains(&name_lower) {
            return Some(name.clone());
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestion_reverse_substring() {
        let available: HashSet<String> = ["planning"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            find_suggestion("plan", &available),
            Some("planning".to_string())
        );
    }

    #[test]
    fn suggestion_forward_substring() {
        let available: HashSet<String> = ["review"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            find_suggestion("review-pr", &available),
            Some("review".to_string())
        );
    }

    #[test]
    fn suggestion_case_insensitive() {
        let available: HashSet<String> = ["Planning"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            find_suggestion("plan", &available),
            Some("Planning".to_string())
        );
    }

    #[test]
    fn no_suggestion_when_no_match() {
        let available: HashSet<String> = ["review"].iter().map(|s| s.to_string()).collect();
        assert_eq!(find_suggestion("completely-different", &available), None);
    }
}
