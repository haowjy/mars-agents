//! The `skills` table a layer above an Agent's file writes: `[package.agents.<name>.skills]` in a
//! package and `[agents.<name>.skills]` in a config file. Each of its lists edits the list the
//! layer below produced, as an overlay's `models` does.

use std::collections::HashSet;
use std::fmt;

use serde::de::{Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::append_instructions::AppendInstructions;
use crate::frontmatter::SkillsSpec;

/// The item that stands for the list the layer below produced.
pub const SKILLS_SPLICE: &str = "...";

/// What an item of a `skills` list may be, for a message about one that is not.
const ITEM_FORMS: &str = "a skill name, `...`, or `{ skill = \"name\", drop = true }`";

/// One item of a [`SkillList`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillItem {
    /// [`SKILLS_SPLICE`].
    Rest,
    Skill(String),
    /// Takes the skill out of what [`Self::Rest`] brings in; one the list below doesn't have is
    /// dropped from nothing. Where it stands in the list means nothing.
    Drop(String),
}

impl SkillItem {
    /// The skill the item names, kept or dropped.
    fn skill(&self) -> Option<&str> {
        match self {
            Self::Rest => None,
            Self::Skill(name) | Self::Drop(name) => Some(name),
        }
    }
}

/// One layer's `load` or `available`, as written. It names no skill twice and has at most one
/// [`SkillItem::Rest`]; without it, the list replaces the one below, and `[]` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillList(Vec<SkillItem>);

impl SkillList {
    fn new(items: Vec<SkillItem>) -> Result<Self, String> {
        let mut named: Vec<&SkillItem> = Vec::new();
        let mut splices = 0;
        for item in &items {
            let Some(name) = item.skill() else {
                splices += 1;
                if splices > 1 {
                    return Err(format!(
                        "`{SKILLS_SPLICE}` may appear once in a `skills` list"
                    ));
                }
                continue;
            };
            if let Some(earlier) = named.iter().find(|other| other.skill() == Some(name)) {
                return Err(match (earlier, item) {
                    (SkillItem::Skill(_), SkillItem::Skill(_)) => {
                        format!("the list names skill `{name}` twice")
                    }
                    (SkillItem::Drop(_), SkillItem::Drop(_)) => {
                        format!("the list drops skill `{name}` twice")
                    }
                    _ => format!("the list both names and drops skill `{name}`"),
                });
            }
            named.push(item);
        }
        let drops = |item: &&SkillItem| matches!(item, SkillItem::Drop(_));
        if splices == 0 && !named.is_empty() && named.iter().all(drops) {
            return Err(format!(
                "the list only drops skills and has no `{SKILLS_SPLICE}`, so it drops from nothing and leaves the list empty: add `{SKILLS_SPLICE}`, or write `[]` to clear it"
            ));
        }
        Ok(Self(items))
    }

    /// The skills the list itself names to have.
    pub fn added(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|item| match item {
            SkillItem::Skill(name) => Some(name.as_str()),
            SkillItem::Rest | SkillItem::Drop(_) => None,
        })
    }

    /// This list on top of `lower`, as one list. Associative, so layers fold in any grouping.
    fn over(&self, lower: &Self) -> Self {
        let named: HashSet<&str> = self.0.iter().filter_map(SkillItem::skill).collect();
        let mut items = Vec::with_capacity(self.0.len() + lower.0.len());
        for item in &self.0 {
            match item {
                SkillItem::Rest => items.extend(
                    (lower.0.iter())
                        .filter(|below| below.skill().is_none_or(|name| !named.contains(name)))
                        .cloned(),
                ),
                item => items.push(item.clone()),
            }
        }
        // With nothing left to bring in, a drop has nothing to act on.
        if !items.contains(&SkillItem::Rest) {
            items.retain(|item| matches!(item, SkillItem::Skill(_)));
        }
        Self(items)
    }

    fn apply(&self, base: &[String]) -> Vec<String> {
        let mut seen = HashSet::new();
        let base = (base.iter())
            .filter(|name| seen.insert(name.as_str()))
            .map(|name| SkillItem::Skill(name.clone()))
            .collect();
        self.over(&Self(base)).added().map(str::to_owned).collect()
    }

    /// The first of two items that come to one name stays.
    fn renamed(&self, name: &impl Fn(&str) -> String) -> Self {
        let mut seen = HashSet::new();
        let items = self.0.iter().map(|item| match item {
            SkillItem::Rest => SkillItem::Rest,
            SkillItem::Skill(skill) => SkillItem::Skill(name(skill)),
            SkillItem::Drop(skill) => SkillItem::Drop(name(skill)),
        });
        Self(
            items
                .filter(|item| {
                    item.skill()
                        .is_none_or(|skill| seen.insert(skill.to_owned()))
                })
                .collect(),
        )
    }
}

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
        let list = |higher: &Option<SkillList>, lower: &Option<SkillList>| match (higher, lower) {
            (Some(higher), Some(lower)) => Some(higher.over(lower)),
            (higher, lower) => higher.clone().or_else(|| lower.clone()),
        };
        Self {
            load: list(&self.load, &lower.load),
            available: list(&self.available, &lower.available),
        }
    }

    /// The skills of an Agent whose own are `base`, with this layer on top. Several layers apply
    /// one after another, lowest first.
    pub fn apply(&self, base: &SkillsSpec) -> SkillsSpec {
        let list = |layer: &Option<SkillList>, base: &Vec<String>| match layer {
            Some(layer) => layer.apply(base),
            None => base.clone(),
        };
        SkillsSpec {
            load: list(&self.load, &base.load),
            available: list(&self.available, &base.available),
        }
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

impl<'de> Deserialize<'de> for SkillItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ItemVisitor;

        impl<'de> Visitor<'de> for ItemVisitor {
            type Value = SkillItem;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(ITEM_FORMS)
            }

            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Self::Value, E> {
                match name.trim() {
                    "" => Err(E::custom("a skill name must be a non-empty string")),
                    SKILLS_SPLICE => Ok(SkillItem::Rest),
                    name => Ok(SkillItem::Skill(name.to_owned())),
                }
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let (mut skill, mut drop) = (None, None);
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "skill" => skill = Some(map.next_value::<String>()?),
                        "drop" => drop = Some(map.next_value::<bool>()?),
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                            return Err(A::Error::custom(format!(
                                "a drop takes only `skill` and `drop`, found `{key}`"
                            )));
                        }
                    }
                }
                let skill = skill.as_deref().map(str::trim).unwrap_or_default();
                if skill.is_empty() {
                    return Err(A::Error::custom("a drop needs `skill`, a non-empty string"));
                }
                if drop != Some(true) {
                    return Err(A::Error::custom(format!(
                        "a table in a `skills` list drops a skill, so it needs `drop = true`: write `\"{skill}\"` to keep the skill"
                    )));
                }
                Ok(SkillItem::Drop(skill.to_owned()))
            }
        }

        deserializer.deserialize_any(ItemVisitor)
    }
}

impl Serialize for SkillItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Rest => serializer.serialize_str(SKILLS_SPLICE),
            Self::Skill(name) => serializer.serialize_str(name),
            Self::Drop(name) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("skill", name)?;
                map.serialize_entry("drop", &true)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for SkillList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ListVisitor;

        impl<'de> Visitor<'de> for ListVisitor {
            type Value = SkillList;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "a list, each item {ITEM_FORMS}")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                SkillList::new(items).map_err(A::Error::custom)
            }
        }

        deserializer.deserialize_seq(ListVisitor)
    }
}

impl Serialize for SkillList {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
