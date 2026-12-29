//! The `skills` table a layer above an Agent's file writes: `[package.agents.<name>.skills]` in a
//! package and `[agents.<name>.skills]` in a config file.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::fmt;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::append_instructions::AppendInstructions;
use crate::frontmatter::SkillsSpec;
use crate::name_list::{NameList, Skills};
use crate::skill_graph::{self, Declared};

/// One layer's `load` or `available`.
pub type SkillList = NameList<Skills>;

/// A layer's `skills` table. A list it leaves out stays what the layer below has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSkillsOverlay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<SkillList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<SkillList>,
}

impl AgentSkillsOverlay {
    /// This layer on top of `lower`, as one layer. Associative.
    pub fn over(&self, lower: &Self) -> Self {
        Self {
            load: NameList::stack(self.load.as_ref(), lower.load.as_ref()),
            available: NameList::stack(self.available.as_ref(), lower.available.as_ref()),
        }
    }

    /// The skills of an Agent whose own are `base`, with this layer on top. Several layers apply
    /// one after another, lowest first.
    pub fn apply(&self, base: &SkillsSpec) -> SkillsSpec {
        SkillsSpec {
            load: NameList::apply(self.load.as_ref(), &base.load),
            available: NameList::apply(self.available.as_ref(), &base.available),
        }
    }

    /// What an Agent has with this layer, the user's, on top of `own`, and with what the skills it
    /// then loads declare ([`skill_graph::expand`]). `also_load` are skills one launch adds to
    /// `load`. A skill the layer drops does not come back through a loaded one.
    pub fn expand<D: Borrow<Declared>>(
        &self,
        own: &Declared,
        also_load: &[String],
        lookup: impl FnMut(&str) -> Option<D>,
    ) -> Declared {
        let mut skills = self.apply(&own.skills);
        skills.load.extend_from_slice(also_load);
        let own = Declared {
            skills,
            subagents: own.subagents.clone(),
        };
        skill_graph::expand(&own, &self.dropped(), lookup)
    }

    /// The skills the layer takes out of either list.
    pub fn dropped(&self) -> HashSet<String> {
        [&self.load, &self.available]
            .into_iter()
            .flatten()
            .flat_map(SkillList::dropped)
            .map(str::to_owned)
            .collect()
    }

    /// The skills the layer adds, `load`'s first.
    pub fn added(&self) -> impl Iterator<Item = &str> {
        [&self.load, &self.available]
            .into_iter()
            .flatten()
            .flat_map(SkillList::added)
    }

    /// The layer with each skill it names or drops under the name `name` gives. A package's layer
    /// uses the names its own Agents would, so it takes installed names before it applies to an
    /// installed Agent.
    pub fn renamed(&self, name: impl Fn(&str) -> String) -> Self {
        let list = |list: &Option<SkillList>| list.as_ref().map(|list| list.renamed(&name));
        Self {
            load: list(&self.load),
            available: list(&self.available),
        }
    }
}

/// `[package.agents.<name>]`: what a package adds to an Agent of its own or of another package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageAgentExtension {
    #[serde(
        default,
        deserialize_with = "skills_table",
        skip_serializing_if = "Option::is_none"
    )]
    pub skills: Option<AgentSkillsOverlay>,
    #[serde(
        default,
        rename = "append-instructions",
        alias = "append_instructions",
        skip_serializing_if = "Option::is_none"
    )]
    pub append_instructions: Option<AppendInstructions>,
}

/// Reads a `skills` table, refusing the list an Agent's frontmatter may write in its place: a
/// derived struct reads a list as its fields in order, so `skills = []` would pass and do nothing.
pub(crate) fn skills_table<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AgentSkillsOverlay>, D::Error> {
    struct Table;

    impl<'de> Visitor<'de> for Table {
        type Value = Option<AgentSkillsOverlay>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a `skills` table with `load`, `available` or both")
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            AgentSkillsOverlay::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                .map(Some)
        }
    }

    deserializer.deserialize_any(Table)
}
