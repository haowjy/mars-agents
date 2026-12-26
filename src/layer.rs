//! The content layers a project's sync and a launch read: the project's own items (`.mars-src`
//! and unstamped target agent files adopted in place, `Own`), the user level's own items
//! (`~/.mars/.mars-src`, `UserOwn`), a host's bundle (`Host`), the project's dependencies
//! (`Project`), and the user level's installed packages (`User`). Every kind uses one rank order
//! ([`Layer::rank`]): `Own < UserOwn < Host < Project < User`. This table is the one place a
//! layer's properties live; sync layer loading and join (`sync::layers`, `sync::resolve_graph`), the claim rule ([`ClaimOrder`] at
//! sync, which also orders the sources inside a layer; `content::ContentRoots::lookup` reads what sync recorded), the machine-local split (`lock::machine`)
//! and target projection ([`offered_to`]) all read it.
//!
//! A layer other than the project's is recognized by its reserved source prefix: every source
//! it brings into a project's graph is named `<prefix><name>`, and no manifest may name a
//! dependency with one (`mars_schema::dependency::RESERVED_PREFIXES`). For any host present at
//! sync, item names ending in `__<host>` are also reserved ([`reserved_host_suffix`]).

use std::collections::HashMap;

use indexmap::IndexMap;
use mars_schema::item::ItemKind;

use crate::config::EffectiveDependency;
use crate::resolve::ResolvedGraph;
use crate::types::SourceName;

/// A content layer. Use [`Layer::rank`] for precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Layer {
    /// The project's own `.mars-src` and adopted target agent files (`_self`).
    Own,
    /// The user level's own `.mars-src` (`~/.mars/.mars-src`, `_user-self`).
    UserOwn,
    /// A host's bundle, `_provided-<host>`.
    Host,
    /// The project's dependencies in `mars.toml`.
    Project,
    /// The user level's installed packages, pinned to its own lock (`_user-<name>`).
    User,
}

pub(crate) use mars_schema::dependency::{HOST_PREFIX, USER_PREFIX};
/// The user level's own items (`~/.mars/.mars-src`) in a project.
pub(crate) const USER_SELF: &str = "_user-self";

struct Row {
    layer: Layer,
    /// `None` for the project, whose sources are named as `mars.toml` names them.
    prefix: Option<&'static str>,
    /// Whether non-agent content goes to every managed target, or only to those that take a
    /// host's content (`harness::registry::takes_provided`). Agents go to every managed target
    /// for every layer.
    every_target_non_agent: bool,
}

const LAYERS: [Row; 5] = [
    Row {
        layer: Layer::Own,
        prefix: None,
        every_target_non_agent: true,
    },
    Row {
        layer: Layer::UserOwn,
        prefix: Some(USER_PREFIX),
        every_target_non_agent: true,
    },
    Row {
        layer: Layer::Host,
        prefix: Some(HOST_PREFIX),
        every_target_non_agent: false,
    },
    Row {
        layer: Layer::Project,
        prefix: None,
        every_target_non_agent: true,
    },
    Row {
        layer: Layer::User,
        prefix: Some(USER_PREFIX),
        every_target_non_agent: true,
    },
];

impl Layer {
    /// The layer a source belongs to, by its name.
    pub(crate) fn of(source_name: &str) -> Self {
        if source_name == "_self" {
            return Self::Own;
        }
        if source_name == USER_SELF {
            return Self::UserOwn;
        }
        if source_name.starts_with(HOST_PREFIX) {
            return Self::Host;
        }
        if source_name.starts_with(USER_PREFIX) {
            return Self::User;
        }
        Self::Project
    }

    fn row(self) -> &'static Row {
        LAYERS
            .iter()
            .find(|row| row.layer == self)
            .expect("every layer has a row")
    }

    /// The layer's reserved source prefix; `None` for the project.
    pub(crate) fn prefix(self) -> Option<&'static str> {
        self.row().prefix
    }

    /// Whether this layer's records describe one machine, so they go in `.mars/machine.lock` and
    /// never in the committed `mars.lock`: every layer but the project's.
    pub(crate) fn machine_local(self) -> bool {
        self.prefix().is_some()
    }

    /// Claim rank (lower wins), the same for every item kind:
    /// `Own < UserOwn < Host < Project < User`.
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Own => 0,
            Self::UserOwn => 1,
            Self::Host => 2,
            Self::Project => 3,
            Self::User => 4,
        }
    }
}

/// The host name when `source_name` is a host's bundle (`_provided-<host>`).
pub(crate) fn host_name(source_name: &str) -> Option<&str> {
    source_name.strip_prefix(HOST_PREFIX)
}

/// The present host whose reserved `__<host>` suffix `item_name` ends with, if any.
pub(crate) fn reserved_host_suffix<'a>(item_name: &str, hosts: &[&'a str]) -> Option<&'a str> {
    hosts.iter().copied().find(|host| {
        item_name
            .strip_suffix(host)
            .is_some_and(|prefix| prefix.ends_with("__"))
    })
}

/// Whether `source_name` came from a layer other than the project's.
pub(crate) fn is_machine_local(source_name: &str) -> bool {
    Layer::of(source_name).machine_local()
}

/// Whether `source_name` is a host's bundle (`_provided-<host>`).
pub(crate) fn is_host(source_name: &str) -> bool {
    Layer::of(source_name) == Layer::Host
}

/// Whether content of `kind` from `source_name` is offered to `target`.
///
/// A host's agents go to every managed target; its skills, hooks, MCP servers and bootstrap docs
/// go only to targets that take provided content (`takes_provided`). Every other layer goes to
/// every managed target.
pub(crate) fn offered_to(source_name: &str, kind: ItemKind, target: &str) -> bool {
    kind == ItemKind::Agent
        || Layer::of(source_name).row().every_target_non_agent
        || crate::harness::registry::takes_provided(target)
}

/// Whether content of `kind` from `source_name` enters the project's canonical store (`.mars/`).
///
/// A host's agents always enter; its other kinds enter only when at least one managed target
/// takes them, so a `.claude`-only project gains the built-in agents without staging host skills
/// in `.mars/skills/`.
pub(crate) fn offered_to_store(
    source_name: &str,
    kind: ItemKind,
    managed_targets: &[String],
) -> bool {
    offered_to(source_name, kind, "")
        || managed_targets
            .iter()
            .any(|target| offered_to(source_name, kind, target))
}

/// The claim rule: of the sources that offer one name, the one that ranks first installs it and
/// the others are left out (`sync::target`). Layers rank first ([`Layer::rank`]); inside a layer
/// the package nearest the project wins, then the one its `mars.toml` lists (or reaches) earlier,
/// then the source name.
pub(crate) struct ClaimOrder<'a> {
    /// The consumer's own package: `_self` in a sync, the root package in a plugin build, where
    /// it is a graph node like its dependencies.
    own: &'a str,
    depths: HashMap<SourceName, usize>,
    decl_orders: HashMap<SourceName, usize>,
}

impl<'a> ClaimOrder<'a> {
    pub(crate) fn new(
        graph: &ResolvedGraph,
        dependencies: &IndexMap<SourceName, EffectiveDependency>,
        own: &'a str,
    ) -> Self {
        Self {
            own,
            depths: graph.dependency_depths(dependencies),
            decl_orders: graph.dependency_decl_orders(dependencies),
        }
    }

    pub(crate) fn layer(&self, source: &str) -> Layer {
        if source == self.own {
            Layer::Own
        } else {
            Layer::of(source)
        }
    }

    /// How many dependency steps `source` is from the project: 0 for its own package, 1 for one
    /// it declares.
    pub(crate) fn depth(&self, source: &str) -> usize {
        if source == self.own {
            return 0;
        }
        self.depths.get(source).copied().unwrap_or(usize::MAX)
    }

    /// The place in `mars.toml` of the first entry that reaches `source`.
    pub(crate) fn decl_order(&self, source: &str) -> usize {
        self.decl_orders.get(source).copied().unwrap_or(usize::MAX)
    }

    /// Lower wins.
    pub(crate) fn rank<'s>(&self, source: &'s str) -> (u8, usize, usize, &'s str) {
        (
            self.layer(source).rank(),
            self.depth(source),
            self.decl_order(source),
            source,
        )
    }
}

/// A source for a message to the user: the dependency name for the project's, `<name> (user
/// level)` for the user level's, the host's name (`meridian`) for a host's.
pub(crate) fn source_label(source_name: &str) -> String {
    match Layer::of(source_name) {
        Layer::Own | Layer::Project => source_name.to_string(),
        Layer::UserOwn => "user level".to_string(),
        Layer::User => format!("{} (user level)", &source_name[USER_PREFIX.len()..]),
        Layer::Host => source_name[HOST_PREFIX.len()..].to_string(),
    }
}
