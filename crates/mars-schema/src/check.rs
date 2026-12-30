//! What is wrong with a package, from its files and its dependencies: `mars check` and the WASM
//! `check` share this one function. It has no host I/O, and it reports what is true of the package
//! wherever it runs. A finding that exists only because a harness target or an older Mars cannot
//! take something belongs where that target or version exists (the binary).
//!
//! A level says what the author loses: `Error`, the file or package won't load or install;
//! `Warning`, something written won't take effect; `Info`, nothing written is lost.
//!
//! Per path, a result lists `prepare`'s findings, then the three kinds of change translation made
//! that an author should see ([`CHANGE_CODES`]), then the check's own rules in the order they run
//! below, stably sorted by level. Dropping the codes of those rules and changes from a path's list
//! leaves what `prepare` returns for it, so the two never disagree about a file.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use indexmap::IndexMap;
use serde::Serialize;

use crate::claude::manifest::{MARKETPLACE_MANIFEST, MarketplaceEntry, PluginSource};
use crate::claude::translate::REPAIRED;
use crate::diagnostic::{PathSegment, SchemaDiagnostic, Severity, child_path, key_path};
use crate::discover::{Boundary, basename, holds_file, join, kept_skill_containers};
use crate::inspect::{Kind, PluginHint, inspect_listed_plugin, list_marketplace};
use crate::item::{DefinitionKind, ItemKind};
use crate::prepare::{Classification, Prepared, PreparedDefinition};
use crate::read::Reading;
use crate::selection::{
    GraphView, MissingSkill, PackageView, SelectionFacts, SelectionResult, duplicate_slugs, select,
};
use crate::set_aside::{EXECUTION_IGNORED, RESTRICTION_LOST};
use crate::skill_graph::{self, Declared};
use crate::tree::TreeSource;

/// The codes `check` takes from `Prepared::changes`.
const CHANGE_CODES: [&str; 3] = [RESTRICTION_LOST, EXECUTION_IGNORED, REPAIRED];

const MANIFEST: &str = "mars.toml";

/// What is wrong with a package.
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    /// Findings in the root's own files, by source path: what `prepare` reported for the file,
    /// then the check's own. `mars.toml` holds what applies to the whole package and comes first,
    /// then the paths in lexical order.
    pub diagnostics: IndexMap<String, Vec<SchemaDiagnostic>>,
    /// `skill-ref.dependency` only: a dependency's own Agent or skill, or its `[package.agents]`,
    /// names a skill no package ships. By the dependency's source name, then the item's output path
    /// (`agents/<slug>.md`, `skills/<slug>/SKILL.md`) or `mars.toml`.
    pub dependency_diagnostics: BTreeMap<String, BTreeMap<String, Vec<SchemaDiagnostic>>>,
    /// Every `[dependencies]` name reachable from the root that `dependencies` lacks. While it
    /// is not empty the result is not a verdict: no skill ref was judged.
    pub missing_dependencies: Vec<MissingDependency>,
    /// Every dependency reachable from the root whose `selection.unreadable` is set: an invalid
    /// or newer-schema manifest. It may be the one that ships a skill, so while this is not empty
    /// the result is not a verdict either. Same shape as `missing_dependencies`.
    pub unreadable_dependencies: Vec<MissingDependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingDependency {
    pub name: String,
    /// The package whose `mars.toml` declares it; `None` for the root.
    pub declared_in: Option<String>,
}

/// What is wrong with the package that `prepared` (with [`crate::links::package`] applied) is
/// the result of preparing from `source`. `dependencies` is the whole closure: every package
/// reachable from the root through any `[dependencies]` entry, filtered or not, by the name the
/// declaring table gives its source.
pub fn check(
    source: &impl TreeSource,
    prepared: &Prepared,
    dependencies: &BTreeMap<String, SelectionFacts>,
) -> Check {
    let mut found = Found::default();
    let mut dependency_diagnostics = BTreeMap::new();
    let mut missing_dependencies = Vec::new();
    let mut unreadable_dependencies = Vec::new();
    if matches!(
        prepared.classification,
        Classification::Schema1 | Classification::Foreign(_)
    ) {
        found.changes(prepared);
        found.requirement(prepared);
        if let Some(diagnostic) = primary_agent(prepared) {
            found.rule(MANIFEST, diagnostic);
        }
        found.definition_names(prepared);
        for (path, diagnostic) in skill_variants(source, prepared) {
            found.rule(&path, diagnostic);
        }
        let graph = Graph::of(prepared, dependencies);
        found.selection_duplicates(prepared, &graph.selection);
        found.skill_graph(prepared);
        if graph.missing.is_empty() && graph.unreadable.is_empty() {
            found.skill_refs(prepared, &graph);
            found.extended_agents(&graph);
            dependency_diagnostics = graph.dependency_findings(dependencies);
        }
        if matches!(prepared.classification, Classification::Schema1) {
            found.skill_folders(source, prepared);
        }
        missing_dependencies = graph.missing;
        unreadable_dependencies = graph.unreadable;
    }
    Check {
        diagnostics: found.merge(prepared),
        dependency_diagnostics,
        missing_dependencies,
        unreadable_dependencies,
    }
}

/// A plugin a marketplace lists, as `mars check` meets it: what `mars add` would read for it.
#[derive(Debug, Clone)]
pub struct ListedPlugin {
    pub entry: MarketplaceEntry,
    pub found: Listed,
}

#[derive(Debug, Clone)]
pub enum Listed {
    /// In the marketplace's own tree at `path` (`""` is its root), read as `hint` says: check it
    /// as a package.
    Here { path: String, hint: Box<PluginHint> },
    /// In another repository, which a check does not fetch.
    Elsewhere { repository: String },
    /// What `mars add` would refuse it for: an error.
    Refused { reason: String },
}

/// A marketplace's plugins, picked as `mars add` picks one. `diagnostics` are the marketplace
/// file's own findings.
pub struct Marketplace {
    pub plugins: Vec<ListedPlugin>,
    pub diagnostics: BTreeMap<String, Vec<SchemaDiagnostic>>,
}

/// The root as a marketplace, for `mars check`; `None` when it is not one.
pub fn marketplace(source: &impl TreeSource) -> Option<Marketplace> {
    // As the resolver asks before it lists one: no other root needs reading twice.
    if !source.is_file(MARKETPLACE_MANIFEST) {
        return None;
    }
    let listing = list_marketplace(source);
    if listing.kind != Kind::Marketplace {
        return None;
    }
    let plugins = listing
        .entries
        .iter()
        .map(|entry| {
            let inspected = inspect_listed_plugin(source, entry);
            let found = match (&entry.source, inspected.refused) {
                (_, Some(reason)) => Listed::Refused { reason },
                (PluginSource::Local { path }, None) => Listed::Here {
                    path: path.clone(),
                    hint: Box::new(PluginHint {
                        entry: entry.clone(),
                        at_marketplace_root: inspected.at_marketplace_root,
                    }),
                },
                (PluginSource::Remote { repository, .. }, None) => Listed::Elsewhere {
                    repository: repository.clone(),
                },
                // `inspect_listed_plugin` refuses every unsupported source.
                (PluginSource::Unsupported { reason }, None) => Listed::Refused {
                    reason: reason.clone(),
                },
            };
            ListedPlugin {
                entry: entry.clone(),
                found,
            }
        })
        .collect();
    let mut diagnostics = listing.diagnostics;
    if listing.entries.is_empty() {
        diagnostics
            .entry(MARKETPLACE_MANIFEST.to_owned())
            .or_default()
            .push(SchemaDiagnostic::new(
                "marketplace.empty",
                Severity::Error,
                Vec::new(),
                "the marketplace lists no plugins, so there is nothing to install".to_owned(),
            ));
    }
    Some(Marketplace {
        plugins,
        diagnostics,
    })
}

/// `package.primary-agent`: a `[package.primary] agent` that is not an Agent of `prepared`. Like
/// [`skill_variants`], for callers that read a package without running [`check`].
pub fn primary_agent(prepared: &Prepared) -> Option<SchemaDiagnostic> {
    let package = prepared
        .manifest
        .as_ref()?
        .reading
        .package
        .fields
        .as_ref()?;
    let name = package.primary_agent()?;
    let (path, written) = match package.primary {
        Some(_) => (
            [child_path("package", "primary"), key_path("agent")].concat(),
            format!("[package.primary] agent = \"{name}\""),
        ),
        None => (
            child_path("package", "primary-agent"),
            format!("[package] primary-agent = \"{name}\""),
        ),
    };
    let shipped = prepared
        .definitions
        .iter()
        .any(|definition| definition.kind == DefinitionKind::Agent && definition.slug == name);
    (!shipped).then(|| {
        SchemaDiagnostic::new(
            "package.primary-agent",
            Severity::Error,
            path,
            format!(
                "`{written}` names no agent this package ships, so it sets no default; use the file name of one of the package's own agents, without `.md`"
            ),
        )
    })
}

/// `skill.variant-invalid`: each harness variant of `prepared`'s skills that cannot be read, by
/// source path. `prepare` reads definitions, not the files beside them, so a caller that installs
/// the author's own package without running [`check`] asks for these too.
pub fn skill_variants(
    source: &impl TreeSource,
    prepared: &Prepared,
) -> Vec<(String, SchemaDiagnostic)> {
    let variants: BTreeSet<String> = prepared
        .definitions
        .iter()
        .filter(|definition| definition.kind == DefinitionKind::Skill)
        .flat_map(|definition| {
            let dir = definition
                .source_path
                .rsplit_once('/')
                .map_or("", |(dir, _)| dir);
            crate::harness::ALL
                .iter()
                .map(move |harness| join(dir, &format!("variants/{harness}/SKILL.md")))
        })
        .collect();
    prepared
        .payload
        .iter()
        .filter(|entry| variants.contains(&entry.source_path))
        .filter_map(|entry| {
            let error = crate::skill::read_variant(&source.read(&entry.source_path)?).err()?;
            Some((
                entry.source_path.clone(),
                SchemaDiagnostic::new(
                    "skill.variant-invalid",
                    Severity::Error,
                    Vec::new(),
                    format!("this skill variant cannot be read: {error}"),
                ),
            ))
        })
        .collect()
}

/// The check's own findings by source path, in the order the rules run.
#[derive(Default)]
struct Found {
    changes: BTreeMap<String, Vec<SchemaDiagnostic>>,
    rules: BTreeMap<String, Vec<SchemaDiagnostic>>,
}

impl Found {
    fn rule(&mut self, path: &str, diagnostic: SchemaDiagnostic) {
        self.rules
            .entry(path.to_owned())
            .or_default()
            .push(diagnostic);
    }

    fn merge(self, prepared: &Prepared) -> IndexMap<String, Vec<SchemaDiagnostic>> {
        let mut by_path: BTreeMap<String, Vec<SchemaDiagnostic>> = prepared
            .all_diagnostics()
            .into_iter()
            .map(|(path, found)| (path.to_owned(), found.into_iter().cloned().collect()))
            .collect();
        for (path, found) in self.changes.into_iter().chain(self.rules) {
            by_path.entry(path).or_default().extend(found);
        }
        let mut merged = IndexMap::new();
        if let Some(found) = by_path.remove(MANIFEST) {
            merged.insert(MANIFEST.to_owned(), found);
        }
        merged.extend(by_path);
        for found in merged.values_mut() {
            // `Severity` is declared most severe first.
            found.sort_by_key(|diagnostic| diagnostic.severity as u8);
        }
        merged
    }

    /// The changes translation made that the author can act on.
    fn changes(&mut self, prepared: &Prepared) {
        for (path, changes) in &prepared.changes {
            for change in changes
                .iter()
                .filter(|change| CHANGE_CODES.contains(&change.code.as_str()))
            {
                self.changes
                    .entry(path.clone())
                    .or_default()
                    .push(change.clone());
            }
        }
    }

    /// `package.requirement`.
    fn requirement(&mut self, prepared: &Prepared) {
        // A generated manifest has no `requires-*` to read.
        let Some(package) = prepared
            .manifest
            .as_ref()
            .filter(|manifest| manifest.source_path.is_some())
            .and_then(|manifest| manifest.reading.package.fields.as_ref())
        else {
            return;
        };
        for (key, message) in crate::package::requirement_errors(package) {
            self.rule(
                MANIFEST,
                SchemaDiagnostic::new(
                    "package.requirement",
                    Severity::Error,
                    vec![
                        PathSegment::Key("package".into()),
                        PathSegment::Key(key.into()),
                    ],
                    message,
                ),
            );
        }
    }

    /// `agent.description-missing`, `agent.name-missing`, `definition.name-mismatch`
    /// and `definition.duplicate-name`.
    fn definition_names(&mut self, prepared: &Prepared) {
        let items = prepared
            .definitions
            .iter()
            .filter_map(Named::of)
            .collect::<Vec<_>>();
        let agents = || items.iter().filter(|item| item.agent && !item.unfenced);

        for item in agents().filter(|item| !item.described) {
            self.rule(
                &item.definition.source_path,
                SchemaDiagnostic::new(
                    "agent.description-missing",
                    Severity::Info,
                    key_path("description"),
                    format!(
                        "agent `{}` has no `description`; Claude does not load an Agent without one",
                        item.name()
                    ),
                ),
            );
        }
        for item in agents().filter(|item| item.declared.is_none()) {
            self.rule(
                &item.definition.source_path,
                SchemaDiagnostic::new(
                    "agent.name-missing",
                    Severity::Info,
                    key_path("name"),
                    format!(
                        "agent `{}` has no `name`; the file name is used",
                        item.definition.slug
                    ),
                ),
            );
        }
        for (item, declared) in items.iter().filter_map(|item| {
            let declared = item.declared.filter(|name| *name != item.definition.slug)?;
            Some((item, declared))
        }) {
            let (noun, file) = if item.agent {
                ("agent file", format!("{}.md", item.definition.slug))
            } else {
                ("skill folder", item.definition.slug.clone())
            };
            let consequence = if item.agent {
                "the file name is the agent's name everywhere, so `name` has no effect".to_string()
            } else {
                format!(
                    "Claude lists it as `{declared}`, but skill refs and install use the folder name `{file}`"
                )
            };
            self.rule(
                &item.definition.source_path,
                SchemaDiagnostic::new(
                    "definition.name-mismatch",
                    if item.agent {
                        Severity::Warning
                    } else {
                        Severity::Info
                    },
                    key_path("name"),
                    format!("{noun} `{file}` doesn't match its `name` `{declared}`; {consequence}"),
                ),
            );
        }

        // An agent goes by its file name, and `selection.duplicate-slug` reports two with one.
        let mut by_name: BTreeMap<&str, Vec<&Named>> = BTreeMap::new();
        for item in items.iter().filter(|item| !item.agent) {
            by_name.entry(item.name()).or_default().push(item);
        }
        for item in by_name.values().filter(|named| named.len() > 1).flatten() {
            let others = by_name[item.name()]
                .iter()
                .filter(|other| other.definition.source_path != item.definition.source_path)
                .map(|other| format!("`{}`", other.definition.source_path))
                .collect::<Vec<_>>()
                .join(", ");
            self.rule(
                &item.definition.source_path,
                SchemaDiagnostic::new(
                    "definition.duplicate-name",
                    Severity::Error,
                    key_path("name"),
                    format!(
                        "skill name `{}` is also the name of {others}; `mars sync` installs both, and a harness that lists skills by `name` may load only one",
                        item.name()
                    ),
                ),
            );
        }
    }

    /// `selection.duplicate-slug`: a root item over a dependency's is only information, a slug
    /// two dependencies ship is a dependency the author declared installing less than it ships.
    fn selection_duplicates(&mut self, prepared: &Prepared, selection: &SelectionResult) {
        for duplicate in duplicate_slugs(&selection.items) {
            // Two files of the root's own are `import.duplicate-slug`, not two packages.
            if duplicate.packages.iter().flatten().next().is_none() {
                continue;
            }
            let names = duplicate
                .packages
                .iter()
                .flatten()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>();
            let dependencies = names.join(", ");
            if duplicate.packages.contains(&None) {
                let Some(root) = prepared.definitions.iter().find(|definition| {
                    ItemKind::from(definition.kind) == duplicate.kind
                        && definition.slug == duplicate.slug
                }) else {
                    continue;
                };
                self.rule(
                    &root.source_path,
                    SchemaDiagnostic::new(
                        "selection.duplicate-slug",
                        Severity::Info,
                        Vec::new(),
                        format!(
                            "{} `{}` is also shipped by {dependencies}; this package's is the one installed",
                            duplicate.kind, duplicate.slug
                        ),
                    ),
                );
            } else {
                self.rule(
                    MANIFEST,
                    SchemaDiagnostic::new(
                        "selection.duplicate-slug",
                        Severity::Warning,
                        key_path("dependencies"),
                        format!(
                            "{} `{}` is shipped by {}; one is installed",
                            duplicate.kind,
                            duplicate.slug,
                            both(&names)
                        ),
                    ),
                );
            }
        }
    }

    /// `package-agent.missing`: a `[package.agents.<name>]` of the root that no Agent goes by.
    fn extended_agents(&mut self, graph: &Graph) {
        for missing in &graph.selection.missing_agents {
            if missing.package.is_some() {
                continue;
            }
            let agent = &missing.agent;
            self.rule(
                MANIFEST,
                SchemaDiagnostic::new(
                    "package-agent.missing",
                    Severity::Warning,
                    extension_path(agent, &[]),
                    format!(
                        "`[package.agents.{agent}]` changes nothing: no agent `{agent}` is in this package or its dependencies; check the name, or add the agent's package as a dependency"
                    ),
                ),
            );
        }
    }

    /// `skill-ref.missing` and `skill-ref.provider`, for the root's Agents, skills and `[package.agents]`.
    fn skill_refs(&mut self, prepared: &Prepared, graph: &Graph) {
        for missing in graph
            .selection
            .missing_skills
            .iter()
            .filter(|missing| missing.package.is_none())
        {
            let (file, path) = if missing.extension {
                (MANIFEST, extension_path(&missing.agent, &["skills"]))
            } else {
                let Some(item) = prepared.definitions.iter().find(|definition| {
                    definition.kind == missing.requester_kind && definition.slug == missing.agent
                }) else {
                    continue;
                };
                (item.source_path.as_str(), key_path("skills"))
            };
            let code = match &missing.hint {
                Some(_) if graph.has_package => "skill-ref.provider",
                _ => "skill-ref.missing",
            };
            let message = missing_message(missing);
            self.rule(
                file,
                SchemaDiagnostic::new(code, Severity::Error, path, message),
            );
        }
    }

    /// `skill-ref.self` and `skill-ref.load-cycle`, among the root's own skills: a name resolves in
    /// its own package first, so a cycle through one of them needs no dependency to be seen.
    fn skill_graph(&mut self, prepared: &Prepared) {
        let mut skills: IndexMap<&str, (&str, Declared)> = IndexMap::new();
        for definition in &prepared.definitions {
            if let Reading::Skill(reading) = &definition.reading
                && let Some(skill) = &reading.fields
            {
                skills
                    .entry(&definition.slug)
                    .or_insert_with(|| (&definition.source_path, Declared::from(skill)));
            }
        }
        for (name, (path, declared)) in &skills {
            let lists = [
                ("load", &declared.skills.load),
                ("available", &declared.skills.available),
            ];
            for (list, _) in lists
                .iter()
                .filter(|(_, names)| names.iter().any(|n| n == name))
            {
                self.rule(
                    path,
                    SchemaDiagnostic::new(
                        "skill-ref.self",
                        Severity::Warning,
                        key_path("skills"),
                        format!(
                            "skill `{name}` names itself in `skills.{list}`, which does nothing; remove it"
                        ),
                    ),
                );
            }
        }
        let cycles = skill_graph::load_cycles(skills.keys().copied(), |name| {
            skills.get(name).map(|(_, declared)| declared)
        });
        for cycle in cycles {
            let text = skill_graph::cycle_text(&cycle);
            for name in &cycle {
                self.rule(
                    skills[name.as_str()].0,
                    SchemaDiagnostic::new(
                        "skill-ref.load-cycle",
                        Severity::Error,
                        key_path("skills"),
                        format!(
                            "skill {text}; loading any of them loads them all, so move one of these names from `skills.load` to `skills.available`"
                        ),
                    ),
                );
            }
        }
    }

    /// `skill.no-definition`: a folder directly under a `skills/` that discovery read, holding
    /// files and no `SKILL.md`.
    fn skill_folders(&mut self, source: &impl TreeSource, prepared: &Prepared) {
        let boundary = Boundary::of(source);
        let containers = kept_skill_containers(
            source,
            prepared
                .definitions
                .iter()
                .map(|definition| definition.source_path.as_str()),
        );
        for container in containers {
            for dir in source.children(&container) {
                if basename(&dir).starts_with('.')
                    || !source.is_dir(&dir)
                    || source.is_file(&join(&dir, "SKILL.md"))
                    || !boundary.admits(source, &dir, &mut Vec::new())
                    || !holds_file(source, &boundary, &dir)
                {
                    continue;
                }
                self.rule(
                    &dir,
                    SchemaDiagnostic::new(
                        "skill.no-definition",
                        Severity::Warning,
                        Vec::new(),
                        format!("`{dir}` has files and no `SKILL.md`, so none of it is installed"),
                    ),
                );
            }
        }
    }
}

/// An Agent or skill of the root that was read, with what its check rules need.
struct Named<'a> {
    definition: &'a PreparedDefinition,
    agent: bool,
    /// The author's `name`.
    declared: Option<&'a str>,
    described: bool,
    /// An Agent with no opening `---`: `frontmatter.missing` already says it has no fields.
    unfenced: bool,
}

impl<'a> Named<'a> {
    fn of(definition: &'a PreparedDefinition) -> Option<Self> {
        let (declared, described, unfenced) = match &definition.reading {
            Reading::Agent(reading) => {
                let profile = reading.fields.as_ref()?;
                (
                    profile.name.as_deref(),
                    profile.description.is_some(),
                    reading
                        .diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.code == "frontmatter.missing"),
                )
            }
            Reading::Skill(reading) => {
                let profile = reading.fields.as_ref()?;
                (
                    profile.name.as_deref(),
                    profile.description.is_some(),
                    false,
                )
            }
            Reading::Manifest(_) => return None,
        };
        Some(Self {
            agent: definition.kind == DefinitionKind::Agent,
            definition,
            declared,
            described,
            unfenced,
        })
    }

    /// The name the item goes by: an Agent's file name; a skill's `name`, else its folder name.
    fn name(&self) -> &str {
        self.declared
            .filter(|_| !self.agent)
            .unwrap_or(&self.definition.slug)
    }
}

/// Selection over the root and its dependencies, whole, as a sync of the package alone selects.
struct Graph {
    selection: SelectionResult,
    /// The root has `[package]`.
    has_package: bool,
    /// Dependencies a ref could resolve through that the caller left out.
    missing: Vec<MissingDependency>,
    /// Dependencies a ref could resolve through that could not be read; their own errors say
    /// so, and a ref that only they could satisfy is not the root's to report.
    unreadable: Vec<MissingDependency>,
}

impl Graph {
    fn of(prepared: &Prepared, dependencies: &BTreeMap<String, SelectionFacts>) -> Self {
        let has_package = prepared
            .manifest
            .as_ref()
            .is_some_and(|manifest| manifest.reading.package.fields.is_some());
        let has_dependencies = has_package && !prepared.selection.edges.is_empty();
        let mut root = prepared.selection.clone();
        let mut packages = BTreeMap::new();
        if has_dependencies {
            packages = dependencies.clone();
        } else {
            root.edges.clear();
        }

        let mut missing = Vec::new();
        let mut unreadable = Vec::new();
        let mut seen = BTreeSet::new();
        let mut queue: VecDeque<(Option<&str>, &SelectionFacts)> = VecDeque::from([(None, &root)]);
        while let Some((declared_in, facts)) = queue.pop_front() {
            for edge in &facts.edges {
                if !seen.insert(edge.name.as_str()) {
                    continue;
                }
                match packages.get(&edge.name) {
                    Some(package) => {
                        if package.unreadable {
                            unreadable.push(MissingDependency {
                                name: edge.name.clone(),
                                declared_in: declared_in.map(str::to_owned),
                            });
                        }
                        queue.push_back((Some(edge.name.as_str()), package));
                    }
                    None => missing.push(MissingDependency {
                        name: edge.name.clone(),
                        declared_in: declared_in.map(str::to_owned),
                    }),
                }
            }
        }

        let view = |facts| PackageView {
            facts,
            extra_items: Vec::new(),
        };
        let selection = select(&GraphView {
            requests: Vec::new(),
            packages: packages
                .into_iter()
                .map(|(name, facts)| (name, view(facts)))
                .collect(),
            root: Some(view(root)),
        });
        Self {
            selection,
            has_package,
            missing,
            unreadable,
        }
    }

    /// `skill-ref.dependency`: a dependency's own Agent or skill, or its `[package.agents]`, names a
    /// skill no package ships.
    fn dependency_findings(
        &self,
        dependencies: &BTreeMap<String, SelectionFacts>,
    ) -> BTreeMap<String, BTreeMap<String, Vec<SchemaDiagnostic>>> {
        let mut found: BTreeMap<String, BTreeMap<String, Vec<SchemaDiagnostic>>> = BTreeMap::new();
        for missing in &self.selection.missing_skills {
            let Some(package) = missing.package.as_deref() else {
                continue;
            };
            let (file, path) = if missing.extension {
                (MANIFEST, extension_path(&missing.agent, &["skills"]))
            } else {
                let Some(item) = dependencies.get(package).and_then(|facts| {
                    facts.definitions.iter().find(|definition| {
                        definition.kind == missing.requester_kind
                            && definition.slug == missing.agent
                    })
                }) else {
                    continue;
                };
                (item.output_path.as_str(), key_path("skills"))
            };
            found
                .entry(package.to_owned())
                .or_default()
                .entry(file.to_owned())
                .or_default()
                .push(SchemaDiagnostic::new(
                    "skill-ref.dependency",
                    Severity::Error,
                    path,
                    missing_message(missing),
                ));
        }
        found
    }
}

/// Where `mars.toml` holds `[package.agents.<agent>]`, or `key` of it.
fn extension_path(agent: &str, key: &[&str]) -> Vec<PathSegment> {
    ["package", "agents", agent]
        .iter()
        .chain(key)
        .map(|key| PathSegment::Key((*key).to_owned()))
        .collect()
}

/// The error for a ref no package ships, in the words `mars check` has always used.
fn missing_message(missing: &MissingSkill) -> String {
    let skill = &missing.skill;
    // An item of a dependency is that package's to fix, and the author's to work around.
    let requester = if missing.extension {
        format!("`[package.agents.{}]`", missing.agent)
    } else {
        format!("{} `{}`", missing.requester_kind, missing.agent)
    };
    let requester = match &missing.package {
        Some(package) => format!("{requester} of dependency `{package}`"),
        None => requester,
    };
    if let Some(hint) = &missing.hint {
        return format!(
            "{requester} references skill `{skill}`, which is not in this package or its dependencies; {hint}"
        );
    }
    let remedy = match &missing.package {
        Some(package) => {
            format!("use a version of `{package}` that ships it, or add a dependency that does")
        }
        None => "add the skill's source package as a dependency, or remove the skill reference"
            .to_string(),
    };
    let own = match &missing.package {
        Some(package) => package.as_str(),
        None => "(this package)",
    };
    let searched = std::iter::once(own)
        .chain(
            missing
                .searched
                .iter()
                .map(String::as_str)
                .filter(|name| *name != own),
        )
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{requester} references skill `{skill}` not found in local package or dependencies\n  searched: {searched}\n  hint: {remedy}"
    )
}

/// "both `a` and `b`", or "`a`, `b` and `c`" for more.
fn both(names: &[String]) -> String {
    match names {
        [first, second] => format!("both {first} and {second}"),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
        [] => String::new(),
    }
}
