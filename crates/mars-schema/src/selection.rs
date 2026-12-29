//! Item selection: which Agents, skills, hooks, MCP servers and bootstrap documents of a settled
//! dependency graph a consumer installs.
//!
//! A pure pass over the graph the resolver settled. It seeds items from the consumer's own
//! requests and from the manifest entries of the packages taken whole, then closes over the skills
//! the selected Agents and skills name. Nothing here reads the filesystem, so the answer does not depend on the order the
//! resolver met the packages in. Items are identified by package, kind and slug, and each says the
//! name it installs under ([`Rename`]); which package installs a shared name is the caller's.
//!
//! The rule, in four steps:
//!
//! 1. **Seeds.** Each of the consumer's requests seeds its package, and so does each entry of
//!    the root package's manifest, as the consumer's own request. The root package itself is
//!    selected whole. A request that takes everything, or everything except what it names, also
//!    opens its package (`FilterMode::takes_package`): every entry of an open package's manifest
//!    seeds its target in turn, through the entry's filter, and opens it by the same rule. Picking
//!    items from a package opens nothing, so it brings in none of its manifest's entries. A
//!    dependency's `exclude` narrows its own entry and
//!    blocks nothing another request or a skill ref selects; only the consumer's (or the root's) does.
//! 2. **Items per request.** `All` takes every item; `Include` takes Agents and skills by kind and
//!    slug, and the package's bootstrap documents; `Exclude` takes all but the items it names by
//!    slug or path; `only_skills` and `only_agents` take one kind. Hooks are taken by `All` and
//!    `Exclude` only.
//! 3. **Skill refs.** Every selected Agent's and skill's `skills` resolve to a package: its own, then the one
//!    its own manifest renames to that name, then its dependencies breadth first, then any other
//!    package in registry order. The skill is selected
//!    unless the consumer excluded it, and a package it lands in also selects its bootstrap
//!    documents. A ref `<skill>__<provider>` that no package ships is skipped when the requester
//!    declares the provider. Any other is a [`MissingSkill`], unless a skill selected for another
//!    reason has that name: one package's `rename` pulls nothing in for another's Agents or skills.
//!    A `[package.agents.<name>]` of any package in the graph, the root's included, names its Agent
//!    by the same steps, and the skills it adds to a selected Agent resolve from the package that
//!    wrote it, as its own Agents' would. A drop takes nothing out of the selection: a skill the
//!    Agent's file names is installed even where a package drops it.
//! 4. **MCP servers.** A package's servers come with it however it is reached: every request for
//!    it, and every manifest entry that names it, takes them all, whatever items it picks and
//!    whether or not its own package was opened. Only an `exclude` that names a server by its path
//!    leaves it out, by the rule of step 1: the consumer's always does, a dependency's only for
//!    its own entry. A bare name never means a server, because an entry written for a skill of
//!    that name would silently take the server away, or hand its name to another package's.
//!
//! Each name in one of the consumer's own requests that no item of its package has is a
//! [`ITEM_MISSING`] warning: an `agents` or `skills` entry the package does not ship, or an
//! `exclude` entry that excludes nothing. [`unmatched_names`] also has the names in a dependency's
//! own lists, which are not in the result: their path is in a manifest the caller does not own.
//!
//! **Registry order** is computed here, not supplied: a depth-first walk from the root package
//! (if any), then each request in order, descending each package's manifest entries in
//! declaration order. [`GraphView::packages`] is a set. A package no request reaches is never
//! selected from and never supplies a skill.

use std::collections::{HashMap, HashSet, VecDeque};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::append_instructions::AppendInstructions;
use crate::diagnostic::{PathSegment, SchemaDiagnostic, Severity};
use crate::filter::FilterMode;
use crate::item::{DefinitionKind, ItemKind};
use crate::names::{ItemName, RenameMap, package_renamed_to, renamed_to};
use crate::skill_overlay::{AgentSkillsOverlay, PackageAgentExtension};

/// A dependency entry as selection sees it: the package it names and the items it asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub name: String,
    pub filter: FilterMode,
    #[serde(default, skip_serializing_if = "RenameMap::is_empty")]
    pub rename: RenameMap,
}

/// An item of a package, found by the caller: what the crate does not prepare (bootstrap
/// documents, hooks, MCP servers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub kind: ItemKind,
    pub slug: String,
    /// Package-relative location, `/`-separated.
    pub path: String,
}

/// An Agent or skill of a package, with the skills it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Definition {
    pub kind: DefinitionKind,
    pub slug: String,
    pub output_path: String,
    /// The skills it names, `load` and `available` alike.
    pub skills: Vec<String>,
}

/// What selection reads of a prepared package. `prepare` computes it (`Prepared::selection`), so
/// a caller on the other side of the JSON boundary passes `prepare`'s result and derives nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionFacts {
    pub definitions: Vec<Definition>,
    /// The package's manifest entries, in declaration order: the `[dependencies]` table, never
    /// `[local-dependencies]`.
    pub edges: Vec<Request>,
    pub uses_providers: Vec<String>,
    /// The manifest's `[package.agents]`.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub agents: IndexMap<String, PackageAgentExtension>,
    /// The package could not be read (`Invalid` or `SchemaNewer`), so `definitions` is empty
    /// because nothing was read, not because it ships nothing. A check does not judge skill
    /// refs against it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreadable: bool,
}

#[derive(Debug, Clone)]
pub struct PackageView {
    pub facts: SelectionFacts,
    /// Bootstrap documents, hooks and MCP servers. They never change which Agents and skills are
    /// selected: only Agents and skills are followed, so a caller with none to give passes `[]`.
    /// An `exclude` name that only one of them has is [`ITEM_MISSING`] when it is left out here.
    pub extra_items: Vec<Item>,
}

/// A package as a caller holds it across the JSON boundary: the [`crate::prepare::Prepared`] it
/// got earlier (`prepare`'s result, as serialized) and the items preparation does not read. Only
/// `prepared.selection` is read; the rest is ignored.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageInput {
    prepared: PreparedInput,
    #[serde(default)]
    extra_items: Option<Vec<Item>>,
}

#[derive(Debug, Deserialize)]
struct PreparedInput {
    selection: SelectionFacts,
}

impl From<PackageInput> for PackageView {
    fn from(input: PackageInput) -> Self {
        Self {
            facts: input.prepared.selection,
            extra_items: input.extra_items.unwrap_or_default(),
        }
    }
}

#[derive(Debug)]
pub struct GraphView {
    /// The consumer's own entries.
    pub requests: Vec<Request>,
    /// The package being selected for, such as a project's own package: it is selected whole and
    /// its items are in the result with no package. Its manifest entries are the consumer's own
    /// requests, so its filters and `exclude` apply as in a project's own `mars.toml`. Its skill refs resolve like any package's.
    pub root: Option<PackageView>,
    /// Every package of the graph, in no particular order: [`select`] orders them (see the module
    /// documentation).
    pub packages: HashMap<String, PackageView>,
}

/// Why an item is selected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "by", rename_all = "kebab-case")]
pub enum Requester {
    /// An entry of the consumer, or of the root package: the root's manifest entries, its items
    /// and their skill refs are the consumer's own.
    Consumer,
    /// An entry of this dependency's manifest, its `[package.agents]` included. For what a
    /// `[dependencies]` entry brings, except an MCP server, the dependency is reached only through
    /// entries that take a package (`FilterMode::takes_package`).
    Package { package: String },
    /// A skill ref of this Agent or skill.
    Item {
        package: String,
        kind: ItemKind,
        slug: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelectedItem {
    /// `None` for the root's own item.
    pub package: Option<String>,
    pub kind: ItemKind,
    pub slug: String,
    /// The `rename` that gives it a name other than its slug. Serialized as that name.
    #[serde(
        rename = "name",
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_name"
    )]
    pub renamed: Option<Rename>,
    /// Location in the prepared package: an Agent's file, a skill's directory (`.` for a flat
    /// skill), a document's, hook's or MCP server's directory.
    pub path: String,
    pub required_by: Vec<Requester>,
}

impl SelectedItem {
    /// The name it installs under.
    pub fn installed_name(&self) -> &str {
        let place = self.renamed.as_ref().and_then(Rename::name);
        place.unwrap_or(&self.slug)
    }
}

fn serialize_name<S: serde::Serializer>(
    renamed: &Option<Rename>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let name = renamed.as_ref().and_then(Rename::name);
    name.serialize(serializer)
}

/// One entry's `rename` of one item. An item installs once, under the name the consumer's own
/// entry gives it, else the entry of the nearest package ([`nearness`]) that renames it. The other
/// packages' names for it lead to it too: their Agents were written to use them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    /// The package whose manifest has the entry; `None` for the consumer's own (the root's
    /// included).
    pub by: Option<String>,
    /// The item's package.
    pub package: String,
    pub kind: ItemKind,
    pub slug: String,
    /// As the entry writes it.
    pub value: String,
    /// The name it gives, or why that is no name for the item: the entry then names nothing.
    pub name: Result<String, String>,
}

impl Rename {
    pub fn name(&self) -> Option<&str> {
        self.name.as_ref().ok().map(String::as_str)
    }
}

fn names_nothing(renames: &[Rename]) -> bool {
    renames.iter().all(|rename| rename.name.is_err())
}

fn serialize_renames<S: serde::Serializer>(
    renames: &[Rename],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Given<'r> {
        by: Option<&'r str>,
        package: &'r str,
        kind: ItemKind,
        slug: &'r str,
        name: &'r str,
    }
    serializer.collect_seq(renames.iter().filter_map(|rename| {
        Some(Given {
            by: rename.by.as_deref(),
            package: &rename.package,
            kind: rename.kind,
            slug: &rename.slug,
            name: rename.name()?,
        })
    }))
}

/// The renames of one item, nearest entry first. The first with a usable name names it.
pub fn renames_of<'r>(
    renames: &'r [Rename],
    package: &str,
    kind: ItemKind,
    slug: &str,
) -> impl Iterator<Item = &'r Rename> {
    renames.iter().filter(move |rename| {
        rename.package == package && rename.kind == kind && rename.slug == slug
    })
}

/// The one decision of what an item is called.
fn naming(renames: &[Rename], package: &str, kind: ItemKind, slug: &str) -> Option<Rename> {
    renames_of(renames, package, kind, slug)
        .find(|rename| rename.name.is_ok())
        .filter(|rename| rename.name() != Some(slug))
        .cloned()
}

/// A skill ref no package ships.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingSkill {
    pub skill: String,
    /// The Agent or skill that names it.
    pub agent: String,
    /// Which of the two `agent` is.
    #[serde(rename = "requesterKind")]
    pub requester_kind: DefinitionKind,
    /// The package of that item; `None` for the root.
    pub package: Option<String>,
    /// `[package.agents.<agent>]` of `package` names the skill, not an Agent of its own.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub extension: bool,
    /// The packages looked in, sorted; the root is not among them.
    pub searched: Vec<String>,
    /// For a name shaped like a provider's, when no package declares that provider.
    pub hint: Option<String>,
}

/// A `[package.agents.<agent>]` whose Agent no package of the graph ships.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingAgent {
    pub agent: String,
    /// The package that wrote it; `None` for the root.
    pub package: Option<String>,
}

/// What the packages' `[package.agents]` say about one selected Agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtendedAgent {
    /// The Agent's package; `None` for the root's own.
    pub package: Option<String>,
    pub slug: String,
    /// The layers that edit its skills, lowest first: a package's stands above its dependencies',
    /// the root's above all, and of two that don't depend on each other the first in registry
    /// order is higher.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<SkillsExtension>,
    /// The packages' texts as one layer, in the same order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub append_instructions: Option<AppendInstructions>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillsExtension {
    /// The package that wrote it; `None` for the root.
    pub by: Option<String>,
    /// Its skills go by the names `by`'s own Agents use, so they follow the renames as the refs of
    /// an Agent of `by` do ([`AgentSkillsOverlay::renamed`]) before the layer applies.
    pub overlay: AgentSkillsOverlay,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct SelectionResult {
    /// In package order of the graph, then the package's own item order.
    pub items: Vec<SelectedItem>,
    pub missing_skills: Vec<MissingSkill>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing_agents: Vec<MissingAgent>,
    /// In the order of `items`; only Agents a package says something about.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extended_agents: Vec<ExtendedAgent>,
    /// `selection.duplicate-slug`: an Agent or skill name that two packages both install (after
    /// renames), of which the caller installs one. [`ITEM_MISSING`]: a
    /// name in the consumer's own request that no item of the package has; its path is
    /// `["dependencies", <package>, "agents" | "skills" | "exclude", <index>]`.
    pub diagnostics: Vec<SchemaDiagnostic>,
    /// Every rename of an item of the graph, selected or not, nearest entry first. Serialized
    /// without the ones that give no name, and absent when none does.
    #[serde(
        skip_serializing_if = "names_nothing",
        serialize_with = "serialize_renames"
    )]
    pub renames: Vec<Rename>,
}

impl SelectionResult {
    /// Put the consumer's own `rename` of a selected item in place of the one it had.
    pub fn set_rename(&mut self, rename: Rename) {
        let is_item = |package: &str, kind, slug: &str| {
            package == rename.package && kind == rename.kind && slug == rename.slug
        };
        self.renames
            .retain(|old| old.by.is_some() || !is_item(&old.package, old.kind, &old.slug));
        self.renames.insert(0, rename.clone());
        for item in &mut self.items {
            if is_item(
                item.package.as_deref().unwrap_or(ROOT),
                item.kind,
                &item.slug,
            ) {
                item.renamed = naming(&self.renames, &rename.package, item.kind, &item.slug);
            }
        }
    }
}

/// An item with the definition it came from, when it has one.
struct Entry<'a> {
    item: Item,
    definition: Option<&'a Definition>,
}

/// Package, kind and slug; an MCP server's path in place of its slug, because `name` in two
/// `mcp.toml` files can give one package two servers of one name, and an `exclude` can drop either.
type Key<'a> = (&'a str, ItemKind, &'a str);

fn key<'a>(package: &'a str, item: &'a Item) -> Key<'a> {
    let name = match item.kind {
        ItemKind::McpServer => &item.path,
        _ => &item.slug,
    };
    (package, item.kind, name)
}

/// The root's key among the packages. No dependency has an empty name.
const ROOT: &str = "";

/// The package of this key as a result gives it: `None` for the root.
fn named_package(package: &str) -> Option<String> {
    (package != ROOT).then(|| package.to_owned())
}

/// The packages in registry order, the root among them.
struct Graph<'v> {
    packages: HashMap<&'v str, &'v PackageView>,
    order: Vec<&'v str>,
}

impl<'v> Graph<'v> {
    fn new(view: &'v GraphView) -> Self {
        let mut packages: HashMap<&str, &PackageView> = view
            .packages
            .iter()
            .map(|(name, package)| (name.as_str(), package))
            .collect();
        if let Some(root) = &view.root {
            packages.insert(ROOT, root);
        }
        // Depth first, a package before its entries; a stack pops the first entry first.
        let mut order = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut stack: Vec<&str> = Vec::new();
        let starts = view
            .root
            .iter()
            .map(|_| ROOT)
            .chain(view.requests.iter().map(|request| request.name.as_str()));
        for start in starts {
            stack.push(start);
            while let Some(name) = stack.pop() {
                let Some((&name, package)) = packages.get_key_value(name) else {
                    continue;
                };
                if seen.insert(name) {
                    order.push(name);
                    stack.extend(
                        package
                            .facts
                            .edges
                            .iter()
                            .rev()
                            .map(|edge| edge.name.as_str()),
                    );
                }
            }
        }
        Self { packages, order }
    }

    /// The packages as layers, lowest first: each above its dependencies, and of two that don't
    /// depend on each other the first in registry order is higher.
    fn layers(&self) -> Vec<&'v str> {
        // Post-order, last entry first. A package is pushed again below its entries and placed
        // when that second visit comes.
        let mut layers = Vec::with_capacity(self.order.len());
        let mut entered: HashSet<&str> = HashSet::new();
        let mut placed: HashSet<&str> = HashSet::new();
        // `order` lists every start before what only it reaches, so its end is the lowest.
        let mut stack: Vec<&str> = self.order.clone();
        while let Some(name) = stack.pop() {
            if !entered.insert(name) {
                if placed.insert(name) {
                    layers.push(name);
                }
                continue;
            }
            stack.push(name);
            let edges = &self.packages[name].facts.edges;
            stack.extend(edges.iter().filter_map(|edge| {
                let (&name, _) = self.packages.get_key_value(edge.name.as_str())?;
                (!entered.contains(name)).then_some(name)
            }));
        }
        layers
    }
}

pub fn select(view: &GraphView) -> SelectionResult {
    let graph = Graph::new(view);
    let entries: HashMap<&str, Vec<Entry>> = graph
        .order
        .iter()
        .map(|&name| (name, package_entries(graph.packages[name])))
        .collect();

    let renames = renames(view, &graph, &entries);
    let seeds = seeds(view, &graph);
    let excluded: HashMap<&str, Vec<&FilterMode>> = {
        let mut excluded: HashMap<&str, Vec<&FilterMode>> = HashMap::new();
        for seed in &seeds {
            if seed.requester == Requester::Consumer
                && matches!(seed.filter, FilterMode::Exclude(_))
            {
                excluded.entry(seed.package).or_default().push(seed.filter);
            }
        }
        excluded
    };

    let mut selected: IndexMap<Key, Vec<Requester>> = IndexMap::new();
    let mut queue: VecDeque<Key> = VecDeque::new();
    for seed in &seeds {
        for entry in &entries[seed.package] {
            if !seed_accepts(seed.filter, &entry.item)
                || is_excluded(&excluded, seed.package, &entry.item)
            {
                continue;
            }
            let key = key(seed.package, &entry.item);
            let requesters = selected.entry(key).or_default();
            if !requesters.contains(&seed.requester) {
                requesters.push(seed.requester.clone());
            }
            if matches!(entry.item.kind, ItemKind::Agent | ItemKind::Skill) {
                queue.push_back(key);
            }
        }
    }

    let mut missing_skills = Vec::new();
    let mut missing_agents = Vec::new();
    // By the Agent they name, lowest layer first.
    let mut extensions: HashMap<Key, Vec<(&str, &str, &PackageAgentExtension)>> = HashMap::new();
    for by in graph.layers() {
        for (agent, extension) in &graph.packages[by].facts.agents {
            match resolve(
                &graph,
                &entries,
                &renames,
                &excluded,
                by,
                ItemKind::Agent,
                agent,
            ) {
                Some((package, item)) => extensions
                    .entry(key(package, item))
                    .or_default()
                    .push((by, agent, extension)),
                None => missing_agents.push(MissingAgent {
                    agent: agent.clone(),
                    package: named_package(by),
                }),
            }
        }
    }
    // A package a skill ref lands in installs its bootstrap documents, as any requested part of
    // a package does.
    let mut pulled: IndexMap<&str, Requester> = IndexMap::new();
    let mut processed: HashSet<Key> = HashSet::new();
    while let Some(key) = queue.pop_front() {
        if !processed.insert(key) {
            continue;
        }
        let (package, kind, slug) = key;
        let Some(entry) = entries[package]
            .iter()
            .find(|entry| entry.item.kind == kind && entry.item.slug == slug)
        else {
            continue;
        };
        let requester =
            named_package(package).map_or(Requester::Consumer, |package| Requester::Item {
                package,
                kind,
                slug: slug.to_string(),
            });
        let own = entry
            .definition
            .into_iter()
            .flat_map(|definition| (definition.skills.iter()).map(|name| (definition.kind, name)))
            .map(|(definition_kind, skill)| SkillRef {
                skill,
                scope: package,
                named_by: slug,
                kind: definition_kind,
                extension: false,
                requester: requester.clone(),
            });
        let added =
            extensions
                .get(&key)
                .into_iter()
                .flatten()
                .flat_map(|&(by, agent, extension)| {
                    let skills = extension.skills.iter().flat_map(AgentSkillsOverlay::added);
                    skills.map(move |skill| SkillRef {
                        skill,
                        scope: by,
                        named_by: agent,
                        kind: DefinitionKind::Agent,
                        extension: true,
                        requester: named_package(by).map_or(Requester::Consumer, |package| {
                            Requester::Package { package }
                        }),
                    })
                });
        for named in own.chain(added) {
            let Some((target, item)) = resolve(
                &graph,
                &entries,
                &renames,
                &excluded,
                named.scope,
                ItemKind::Skill,
                named.skill,
            ) else {
                missing_skills.extend(missing_skill(&graph, &named));
                continue;
            };
            if is_excluded(&excluded, target, item) {
                continue;
            }
            pulled
                .entry(target)
                .or_insert_with(|| named.requester.clone());
            let skill = (target, item.kind, item.slug.as_str());
            if skill == key {
                continue;
            }
            let requesters = selected.entry(skill).or_default();
            if !requesters.contains(&named.requester) {
                requesters.push(named.requester);
            }
            queue.push_back(skill);
        }
    }
    for (package, requester) in &pulled {
        for entry in &entries[package] {
            if entry.item.kind == ItemKind::BootstrapDoc
                && !is_excluded(&excluded, package, &entry.item)
            {
                let key = (*package, entry.item.kind, entry.item.slug.as_str());
                let requesters = selected.entry(key).or_default();
                if !requesters.contains(requester) {
                    requesters.push(requester.clone());
                }
            }
        }
    }

    for seed in &server_seeds(&graph) {
        for entry in &entries[seed.package] {
            if entry.item.kind == ItemKind::McpServer
                && seed_accepts(seed.filter, &entry.item)
                && !is_excluded(&excluded, seed.package, &entry.item)
            {
                let requesters = selected.entry(key(seed.package, &entry.item)).or_default();
                if !requesters.contains(&seed.requester) {
                    requesters.push(seed.requester.clone());
                }
            }
        }
    }

    let mut items = Vec::with_capacity(selected.len());
    let mut extended_agents = Vec::new();
    for &package in &graph.order {
        for entry in &entries[package] {
            let key = key(package, &entry.item);
            if let Some(required_by) = selected.get(&key) {
                if let Some(layers) = extensions.get(&key) {
                    extended_agents.push(ExtendedAgent {
                        package: named_package(package),
                        slug: entry.item.slug.clone(),
                        skills: (layers.iter())
                            .filter_map(|(by, _, extension)| {
                                Some(SkillsExtension {
                                    by: named_package(by),
                                    overlay: extension.skills.clone()?,
                                })
                            })
                            .collect(),
                        append_instructions: layers.iter().fold(None, |lower, (_, _, higher)| {
                            AppendInstructions::merge_layers(
                                lower.as_ref(),
                                higher.append_instructions.as_ref(),
                            )
                        }),
                    });
                }
                items.push(SelectedItem {
                    package: named_package(package),
                    kind: entry.item.kind,
                    slug: entry.item.slug.clone(),
                    renamed: naming(&renames, package, entry.item.kind, &entry.item.slug),
                    path: entry.item.path.clone(),
                    required_by: required_by.clone(),
                });
            }
        }
    }
    missing_skills.retain(|missing: &MissingSkill| {
        let named = |rename: &Rename| rename.name() == Some(&missing.skill);
        !items.iter().any(|item| {
            let package = item.package.as_deref().unwrap_or(ROOT);
            item.kind == ItemKind::Skill
                && renames_of(&renames, package, item.kind, &item.slug).any(named)
        })
    });
    let mut diagnostics = unmatched_name_diagnostics(view);
    diagnostics.extend(duplicate_slug_diagnostics(&items));
    SelectionResult {
        items,
        missing_skills,
        missing_agents,
        extended_agents,
        diagnostics,
        renames,
    }
}

/// How near the consumer each package is, nearest first when compared: its distance (1 for one of
/// `direct`), then the place in `direct` of the first entry that reaches it.
pub fn nearness<N: Clone + Eq + std::hash::Hash>(
    direct: &[N],
    dependencies: impl Fn(&N) -> Vec<N>,
) -> HashMap<N, (usize, usize)> {
    let mut depths: HashMap<N, usize> = HashMap::new();
    let mut places: HashMap<N, usize> = HashMap::new();
    let mut queue: VecDeque<N> = VecDeque::new();
    for (index, name) in direct.iter().enumerate() {
        if !depths.contains_key(name) {
            depths.insert(name.clone(), 1);
            places.insert(name.clone(), index + 1);
            queue.push_back(name.clone());
        }
    }
    let first: Vec<N> = queue.iter().cloned().collect();
    while let Some(name) = queue.pop_front() {
        for dependency in dependencies(&name) {
            if !depths.contains_key(&dependency) {
                depths.insert(dependency.clone(), depths[&name] + 1);
                queue.push_back(dependency);
            }
        }
    }
    // In the order of `direct`, so the first entry to reach a package is the one that places it.
    for entry in first {
        let place = places[&entry];
        let mut stack = vec![entry];
        while let Some(name) = stack.pop() {
            for dependency in dependencies(&name) {
                if !places.contains_key(&dependency) {
                    places.insert(dependency.clone(), place);
                    stack.push(dependency);
                }
            }
        }
    }
    depths
        .into_iter()
        .map(|(name, depth)| {
            let place = places[&name];
            (name, (depth, place))
        })
        .collect()
}

/// Each entry's rename of each item its package has, nearest entry first.
fn renames<'a>(
    view: &'a GraphView,
    graph: &Graph<'a>,
    entries: &HashMap<&str, Vec<Entry>>,
) -> Vec<Rename> {
    let consumer: Vec<&Request> = view
        .root
        .iter()
        .flat_map(|root| &root.facts.edges)
        .chain(&view.requests)
        .collect();
    let direct: Vec<&str> = consumer
        .iter()
        .map(|request| request.name.as_str())
        .filter(|name| graph.packages.contains_key(name))
        .collect();
    let near = nearness(&direct, |name| {
        graph.packages[name]
            .facts
            .edges
            .iter()
            .map(|edge| edge.name.as_str())
            .filter(|name| graph.packages.contains_key(name))
            .collect()
    });
    let mut packages: Vec<&str> = near.keys().copied().collect();
    packages.sort_by_key(|name| (near[name], *name));
    let declared = packages.into_iter().flat_map(|package| {
        graph.packages[package]
            .facts
            .edges
            .iter()
            .map(move |edge| (Some(package), edge))
    });
    let mut renames: Vec<Rename> = Vec::new();
    for (by, request) in consumer.into_iter().map(|own| (None, own)).chain(declared) {
        if request.rename.is_empty() {
            continue;
        }
        let mut ruled: Vec<(usize, &Item, &ItemName)> = entries
            .get(request.name.as_str())
            .into_iter()
            .flatten()
            .filter_map(|Entry { item, .. }| {
                let (at, value) = request.rename.rule(item.kind, &item.slug)?;
                Some((at, item, value))
            })
            .collect();
        ruled.sort_by_key(|(at, ..)| *at);
        for (_, item, value) in ruled {
            let name = match by {
                Some(by) => package_renamed_to(item.kind, value.as_str())
                    .and_then(|name| not_given(&renames, by, item.kind, name)),
                None => renamed_to(item.kind, value.as_str()),
            };
            renames.push(Rename {
                by: by.map(str::to_owned),
                package: request.name.clone(),
                kind: item.kind,
                slug: item.slug.clone(),
                value: value.to_string(),
                name,
            });
        }
    }
    renames
}

/// `name`, unless package `by` already gives it to another item: a name a package gives means one
/// item, so its Agents' refs can't mean two.
fn not_given(renames: &[Rename], by: &str, kind: ItemKind, name: String) -> Result<String, String> {
    let given = renames.iter().find(|other| {
        other.by.as_deref() == Some(by) && other.kind == kind && other.name() == Some(&name)
    });
    match given {
        Some(other) => Err(format!(
            "it already gives to `{}` of `{}`",
            other.slug, other.package
        )),
        None => Ok(name),
    }
}

/// An Agent or skill name that more than one item installs under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateSlug {
    pub kind: ItemKind,
    /// The name, which is each item's slug unless a rename gives it another.
    pub slug: String,
    /// The packages that ship it, in package order; `None` is the root.
    pub packages: Vec<Option<String>>,
}

/// The names two or more of `items` install under, in item order.
pub fn duplicate_slugs(items: &[SelectedItem]) -> Vec<DuplicateSlug> {
    let mut packages: IndexMap<(ItemKind, &str), Vec<Option<String>>> = IndexMap::new();
    for item in items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::Agent | ItemKind::Skill))
    {
        packages
            .entry((item.kind, item.installed_name()))
            .or_default()
            .push(item.package.clone());
    }
    packages
        .into_iter()
        .filter(|(_, packages)| packages.len() > 1)
        .map(|((kind, slug), packages)| DuplicateSlug {
            kind,
            slug: slug.to_string(),
            packages,
        })
        .collect()
}

fn duplicate_slug_diagnostics(items: &[SelectedItem]) -> Vec<SchemaDiagnostic> {
    duplicate_slugs(items)
        .into_iter()
        .map(|duplicate| {
            let packages = duplicate
                .packages
                .iter()
                .map(|package| package.as_deref().unwrap_or("the root package"))
                .collect::<Vec<_>>();
            SchemaDiagnostic::new(
                "selection.duplicate-slug",
                Severity::Warning,
                Vec::new(),
                format!(
                    "{} `{}` is installed from {}",
                    duplicate.kind,
                    duplicate.slug,
                    packages.join(", ")
                ),
            )
        })
        .collect()
}

/// The code of a name in the consumer's own request that no item of the package has.
pub const ITEM_MISSING: &str = "selection.item-missing";

/// The list of a request a name is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestField {
    Agents,
    Skills,
    Exclude,
}

impl RequestField {
    pub fn key(self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Skills => "skills",
            Self::Exclude => "exclude",
        }
    }

    /// Whether `name` in this list names `item`: by kind and slug in `agents` and `skills`, by
    /// slug or path in `exclude`.
    fn names(self, name: &ItemName, item: &Item) -> bool {
        match self {
            Self::Agents => item.kind == ItemKind::Agent && item.slug == name.as_str(),
            Self::Skills => item.kind == ItemKind::Skill && item.slug == name.as_str(),
            Self::Exclude => names_item(std::slice::from_ref(name), item),
        }
    }
}

/// A name in a request that no item of its package has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmatchedName {
    pub package: String,
    /// The dependency whose manifest makes the request; `None` for the consumer's own.
    pub listed_by: Option<String>,
    pub field: RequestField,
    /// The name's position in its list.
    pub index: usize,
    pub name: ItemName,
    /// For a name in `exclude`, the paths of the MCP servers with that name or directory: what
    /// the entry must say to leave one out.
    pub servers: Vec<String>,
}

/// Each name of a request that seeds items (the module's rule, step 1) that no item of its package
/// has: an `agents` or `skills` name the package does not ship, or, in the consumer's own
/// requests, an `exclude` name that matches none of its items by slug or path. A dependency's
/// `exclude` that matches nothing costs the consumer nothing. A package that could not be read has
/// no items, so its names are not judged.
pub fn unmatched_names(view: &GraphView) -> Vec<UnmatchedName> {
    let graph = Graph::new(view);
    let mut unmatched = Vec::new();
    for request in seeds(view, &graph) {
        let package = graph.packages[request.package];
        if package.facts.unreadable {
            continue;
        }
        let listed_by = match request.requester {
            Requester::Package { package } => Some(package),
            Requester::Consumer | Requester::Item { .. } => None,
        };
        let items: Vec<Item> = package_entries(package)
            .into_iter()
            .map(|entry| entry.item)
            .collect();
        let lists: &[(RequestField, &Vec<ItemName>)] = match request.filter {
            FilterMode::Include { agents, skills } => &[
                (RequestField::Agents, agents),
                (RequestField::Skills, skills),
            ],
            FilterMode::Exclude(names) if listed_by.is_none() => &[(RequestField::Exclude, names)],
            _ => &[],
        };
        for &(field, names) in lists {
            for (index, name) in names.iter().enumerate() {
                if !items.iter().any(|item| field.names(name, item)) {
                    unmatched.push(UnmatchedName {
                        package: request.package.to_string(),
                        listed_by: listed_by.clone(),
                        field,
                        index,
                        name: name.clone(),
                        servers: items
                            .iter()
                            .filter(|item| {
                                field == RequestField::Exclude
                                    && item.kind == ItemKind::McpServer
                                    && (item.slug == name.as_str()
                                        || item.path.strip_prefix("mcp/") == Some(name.as_str()))
                            })
                            .map(|item| item.path.clone())
                            .collect(),
                    });
                }
            }
        }
    }
    unmatched
}

/// The message of an [`UnmatchedName`]. It says only what the request does: another package's
/// Agent may still install a skill of that name through its skill ref.
pub fn unmatched_name_message(unmatched: &UnmatchedName) -> String {
    let UnmatchedName {
        package,
        field,
        name,
        ..
    } = unmatched;
    if let Some(listed_by) = &unmatched.listed_by {
        let kind = match field {
            RequestField::Agents => "agent",
            RequestField::Skills | RequestField::Exclude => "skill",
        };
        return format!(
            "{kind} `{name}` is not installed: `{listed_by}` takes it from `{package}`, which does not ship it"
        );
    }
    match field {
        RequestField::Agents => {
            format!("agent `{name}` is not in `{package}`; check the name in `agents`")
        }
        RequestField::Skills => {
            format!("skill `{name}` is not in `{package}`; check the name in `skills`")
        }
        RequestField::Exclude if !unmatched.servers.is_empty() => {
            let paths: Vec<String> = unmatched
                .servers
                .iter()
                .map(|path| format!("`{path}`"))
                .collect();
            format!(
                "`exclude` names `{name}`, which excludes nothing from `{package}`; to leave out its MCP server, write {}",
                paths.join(" and ")
            )
        }
        RequestField::Exclude => format!(
            "`exclude` names `{name}`, which excludes nothing from `{package}`; check the name or path"
        ),
    }
}

fn unmatched_name_diagnostics(view: &GraphView) -> Vec<SchemaDiagnostic> {
    unmatched_names(view)
        .iter()
        .filter(|unmatched| unmatched.listed_by.is_none())
        .map(|unmatched| {
            SchemaDiagnostic::new(
                ITEM_MISSING,
                Severity::Warning,
                vec![
                    PathSegment::Key("dependencies".into()),
                    PathSegment::Key(unmatched.package.clone()),
                    PathSegment::Key(unmatched.field.key().into()),
                    PathSegment::Index(unmatched.index),
                ],
                unmatched_name_message(unmatched),
            )
        })
        .collect()
}

struct Seed<'a> {
    package: &'a str,
    filter: &'a FilterMode,
    requester: Requester,
}

/// The requests that seed items: the root and its manifest entries, the consumer's own, and each
/// manifest entry of a package reached only through requests that take a package
/// (`FilterMode::takes_package`). The root's entries are
/// the consumer's own requests.
fn seeds<'a>(view: &'a GraphView, graph: &Graph<'a>) -> Vec<Seed<'a>> {
    static ALL: FilterMode = FilterMode::All;
    let mut seeds = Vec::new();
    let mut open: HashSet<&str> = HashSet::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    if view.root.is_some() {
        seeds.push(Seed {
            package: ROOT,
            filter: &ALL,
            requester: Requester::Consumer,
        });
    }
    let root_edges = view.root.iter().flat_map(|root| &root.facts.edges);
    for request in root_edges.chain(&view.requests) {
        let Some((&package, _)) = graph.packages.get_key_value(request.name.as_str()) else {
            continue;
        };
        seeds.push(Seed {
            package,
            filter: &request.filter,
            requester: Requester::Consumer,
        });
        if request.filter.takes_package() && open.insert(package) {
            queue.push_back(package);
        }
    }
    while let Some(from) = queue.pop_front() {
        for edge in &graph.packages[from].facts.edges {
            let Some((&package, _)) = graph.packages.get_key_value(edge.name.as_str()) else {
                continue;
            };
            seeds.push(Seed {
                package,
                filter: &edge.filter,
                requester: Requester::Package {
                    package: from.to_string(),
                },
            });
            if edge.filter.takes_package() && open.insert(package) {
                queue.push_back(package);
            }
        }
    }
    seeds
}

/// The manifest entries that bring a package's MCP servers: every dependency's, opened or not. The
/// consumer's and the root's own are already among [`seeds`].
fn server_seeds<'a>(graph: &Graph<'a>) -> Vec<Seed<'a>> {
    let mut seeds = Vec::new();
    for &from in graph.order.iter().filter(|&&name| name != ROOT) {
        for edge in &graph.packages[from].facts.edges {
            if let Some((&package, _)) = graph.packages.get_key_value(edge.name.as_str()) {
                seeds.push(Seed {
                    package,
                    filter: &edge.filter,
                    requester: Requester::Package {
                        package: from.to_string(),
                    },
                });
            }
        }
    }
    seeds
}

fn package_entries<'a>(package: &'a PackageView) -> Vec<Entry<'a>> {
    let definitions = package.facts.definitions.iter().map(|definition| {
        let (kind, path) = match definition.kind {
            DefinitionKind::Agent => (ItemKind::Agent, definition.output_path.clone()),
            DefinitionKind::Skill => (
                ItemKind::Skill,
                match definition.output_path.rsplit_once('/') {
                    Some((parent, _)) if !parent.is_empty() => parent.to_string(),
                    _ => ".".to_string(),
                },
            ),
        };
        Entry {
            item: Item {
                kind,
                slug: definition.slug.clone(),
                path,
            },
            definition: Some(definition),
        }
    });
    let extras = package.extra_items.iter().map(|item| Entry {
        item: item.clone(),
        definition: None,
    });
    definitions.chain(extras).collect()
}

/// Whether a request's filter takes the item. Hooks are not selectable by name or category, only by
/// taking everything; an MCP server comes with any request that doesn't exclude it.
fn seed_accepts(filter: &FilterMode, item: &Item) -> bool {
    match filter {
        FilterMode::Exclude(excluded) => !names_item(excluded, item),
        _ if item.kind == ItemKind::McpServer => true,
        FilterMode::All => true,
        FilterMode::Include { agents, skills } => match item.kind {
            ItemKind::Agent => agents.iter().any(|name| name.as_str() == item.slug),
            ItemKind::Skill => skills.iter().any(|name| name.as_str() == item.slug),
            // Package-level documents travel with any requested part of the package.
            ItemKind::BootstrapDoc => true,
            ItemKind::Hook | ItemKind::McpServer => false,
        },
        FilterMode::OnlySkills => item.kind == ItemKind::Skill,
        FilterMode::OnlyAgents => item.kind == ItemKind::Agent,
    }
}

fn names_item(excluded: &[ItemName], item: &Item) -> bool {
    match item.kind {
        ItemKind::McpServer => excluded.iter().any(|name| name.as_str() == item.path),
        _ => excludes(excluded, &item.slug, &item.path),
    }
}

/// Whether an exclude list names the item with this slug and package-relative path: an entry
/// names any item but an MCP server by slug or by path (a server only by path: the module's step 4).
/// Sync's `FilterMode::Exclude` and launch lookup's `--exclude-provided` both read a list by this
/// rule.
pub fn excludes(excluded: &[ItemName], slug: &str, path: &str) -> bool {
    excluded
        .iter()
        .any(|name| name.as_str() == slug || name.as_str() == path)
}

fn is_excluded(excluded: &HashMap<&str, Vec<&FilterMode>>, package: &str, item: &Item) -> bool {
    excluded.get(package).is_some_and(|filters| {
        filters.iter().any(|filter| match filter {
            FilterMode::Exclude(names) => names_item(names, item),
            _ => false,
        })
    })
}

/// A skill an Agent or skill names, and who names it.
struct SkillRef<'a> {
    skill: &'a str,
    /// The package the name is resolved from.
    scope: &'a str,
    /// The Agent or skill, as `scope` calls it.
    named_by: &'a str,
    kind: DefinitionKind,
    /// `scope`'s `[package.agents]` names the skill, not an Agent of its own.
    extension: bool,
    requester: Requester,
}

/// The Agent or skill that `name` means in package `from`: its own, then the one its own entry
/// renames to that, then its dependencies' breadth first, then any other package's in registry
/// order.
fn resolve<'a, 'e>(
    graph: &Graph<'a>,
    entries: &'e HashMap<&'a str, Vec<Entry<'a>>>,
    renames: &[Rename],
    excluded: &HashMap<&str, Vec<&FilterMode>>,
    from: &'a str,
    kind: ItemKind,
    name: &str,
) -> Option<(&'a str, &'e Item)> {
    let item = |package: &'a str, slug: &str| {
        entries[package]
            .iter()
            .map(|entry| &entry.item)
            .find(|item| item.kind == kind && item.slug == slug)
            .map(|item| (package, item))
    };
    if let Some(own) = item(from, name) {
        return Some(own);
    }
    for rename in renames.iter().filter(|rename| {
        rename.kind == kind
            && rename.name() == Some(name)
            && rename.by.as_deref().unwrap_or(ROOT) == from
    }) {
        // One the consumer excluded is not there under this name either.
        if let Some((&package, _)) = graph.packages.get_key_value(rename.package.as_str())
            && let Some((package, item)) = item(package, &rename.slug)
            && !is_excluded(excluded, package, item)
        {
            return Some((package, item));
        }
    }

    // Breadth first keeps direct dependencies ahead of transitive ones.
    let mut closure: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::from([from]);
    let mut queue: VecDeque<&str> = VecDeque::from([from]);
    while let Some(package) = queue.pop_front() {
        if package != from {
            closure.push(package);
        }
        for edge in &graph.packages[package].facts.edges {
            if let Some((&name, _)) = graph.packages.get_key_value(edge.name.as_str())
                && seen.insert(name)
            {
                queue.push_back(name);
            }
        }
    }
    let others = graph.order.iter().filter(|&&other| !seen.contains(other));
    closure
        .iter()
        .chain(others)
        .find_map(|package| item(package, name))
}

/// The finding for a ref no package ships. `None` for `<skill>__<provider>` where the package that
/// names it declares the provider.
fn missing_skill(graph: &Graph, named: &SkillRef) -> Option<MissingSkill> {
    let providers = &graph.packages[named.scope].facts.uses_providers;
    if crate::provider::deferred_provider(named.skill, Some(providers)).is_some() {
        return None;
    }
    let mut searched: Vec<String> = graph
        .order
        .iter()
        .filter_map(|&name| named_package(name))
        .collect();
    searched.sort();
    Some(MissingSkill {
        skill: named.skill.to_string(),
        agent: named.named_by.to_string(),
        requester_kind: named.kind,
        package: named_package(named.scope),
        extension: named.extension,
        searched,
        hint: crate::provider::provider_of(named.skill)
            .map(crate::provider::undeclared_provider_hint),
    })
}
