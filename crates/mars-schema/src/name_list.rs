//! A list of names a layer above an Agent's file writes: `[agents.<name>] subagents`, and each list
//! of a `skills` table. It edits the list the layer below produced, as an overlay's `models` does.

use std::collections::HashSet;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The item that stands for the list the layer below produced.
pub const SPLICE: &str = "...";

/// What a [`NameList`] lists: the words its messages and its drop table use.
pub trait Listed {
    /// The key that holds the list.
    const KEY: &'static str;
    /// One item, and the key that names it in `{ <item> = "name", drop = true }`.
    const ITEM: &'static str;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Skills;

impl Listed for Skills {
    const KEY: &'static str = "skills";
    const ITEM: &'static str = "skill";
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subagents;

impl Listed for Subagents {
    const KEY: &'static str = "subagents";
    const ITEM: &'static str = "subagent";
}

/// What an item of the list may be, for a message about one that is not.
fn item_forms<K: Listed>() -> String {
    let item = K::ITEM;
    format!("a {item} name, `{SPLICE}`, or `{{ {item} = \"name\", drop = true }}`")
}

/// One item of a [`NameList`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    /// [`SPLICE`].
    Rest,
    Name(String),
    /// Takes the name out of what [`Self::Rest`] brings in; one the list below doesn't have is
    /// dropped from nothing. Where it stands in the list means nothing.
    Drop(String),
}

impl Item {
    /// The name the item keeps or drops.
    fn name(&self) -> Option<&str> {
        match self {
            Self::Rest => None,
            Self::Name(name) | Self::Drop(name) => Some(name),
        }
    }
}

/// One layer's list, as written. It names nothing twice and has at most one [`SPLICE`]; without
/// it, the list replaces the one below, and `[]` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameList<K>(Vec<Item>, PhantomData<K>);

impl<K: Listed> NameList<K> {
    fn new(items: Vec<Item>) -> Result<Self, String> {
        let (key, noun) = (K::KEY, K::ITEM);
        let mut named: Vec<&Item> = Vec::new();
        let mut splices = 0;
        for item in &items {
            let Some(name) = item.name() else {
                splices += 1;
                if splices > 1 {
                    return Err(format!("`{SPLICE}` may appear once in a `{key}` list"));
                }
                continue;
            };
            if let Some(earlier) = named.iter().find(|other| other.name() == Some(name)) {
                return Err(match (earlier, item) {
                    (Item::Name(_), Item::Name(_)) => {
                        format!("the list names {noun} `{name}` twice")
                    }
                    (Item::Drop(_), Item::Drop(_)) => {
                        format!("the list drops {noun} `{name}` twice")
                    }
                    _ => format!("the list both names and drops {noun} `{name}`"),
                });
            }
            named.push(item);
        }
        let drops = |item: &&Item| matches!(item, Item::Drop(_));
        if splices == 0 && !named.is_empty() && named.iter().all(drops) {
            return Err(format!(
                "the list only drops {key} and has no `{SPLICE}`, so it drops from nothing and leaves the list empty: add `{SPLICE}`, or write `[]` to clear it"
            ));
        }
        Ok(Self::of(items))
    }
}

impl<K> NameList<K> {
    fn of(items: Vec<Item>) -> Self {
        Self(items, PhantomData)
    }

    /// The names the list itself says to have.
    pub fn added(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|item| match item {
            Item::Name(name) => Some(name.as_str()),
            Item::Rest | Item::Drop(_) => None,
        })
    }

    /// The names the list takes out of the one below.
    pub fn dropped(&self) -> impl Iterator<Item = &str> {
        let splices = self.0.contains(&Item::Rest);
        self.0.iter().filter_map(move |item| match item {
            Item::Drop(name) if splices => Some(name.as_str()),
            Item::Drop(_) | Item::Rest | Item::Name(_) => None,
        })
    }

    /// `higher` on top of `lower`, as one list; a layer that writes none leaves the other's.
    /// Associative, so layers fold in any grouping.
    pub fn stack(higher: Option<&Self>, lower: Option<&Self>) -> Option<Self> {
        match (higher, lower) {
            (Some(higher), Some(lower)) => Some(Self::of(higher.over(&lower.0))),
            (one, other) => one.or(other).map(|list| Self::of(list.0.clone())),
        }
    }

    fn over(&self, lower: &[Item]) -> Vec<Item> {
        let named: HashSet<&str> = self.0.iter().filter_map(Item::name).collect();
        let mut items = Vec::with_capacity(self.0.len() + lower.len());
        for item in &self.0 {
            match item {
                Item::Rest => items.extend(
                    (lower.iter())
                        .filter(|below| below.name().is_none_or(|name| !named.contains(name)))
                        .cloned(),
                ),
                item => items.push(item.clone()),
            }
        }
        // With nothing left to bring in, a drop has nothing to act on.
        if !items.contains(&Item::Rest) {
            items.retain(|item| matches!(item, Item::Name(_)));
        }
        items
    }

    /// The names an Agent has when its own list is `base` and `layer` stands on top.
    pub fn apply(layer: Option<&Self>, base: &[String]) -> Vec<String> {
        let Some(layer) = layer else {
            return base.to_vec();
        };
        let mut seen = HashSet::new();
        let base: Vec<Item> = (base.iter())
            .filter(|name| seen.insert(name.as_str()))
            .map(|name| Item::Name(name.clone()))
            .collect();
        (layer.over(&base).into_iter())
            .filter_map(|item| match item {
                Item::Name(name) => Some(name),
                Item::Rest | Item::Drop(_) => None,
            })
            .collect()
    }

    /// The list with each name it keeps or drops under the name `name` gives. The first of two
    /// items that come to one name stays.
    pub fn renamed(&self, name: &impl Fn(&str) -> String) -> Self {
        let mut seen = HashSet::new();
        let items = self.0.iter().map(|item| match item {
            Item::Rest => Item::Rest,
            Item::Name(old) => Item::Name(name(old)),
            Item::Drop(old) => Item::Drop(name(old)),
        });
        Self::of(
            items
                .filter(|item| item.name().is_none_or(|new| seen.insert(new.to_owned())))
                .collect(),
        )
    }
}

/// An item with what it names, so it can be read and written in that list's words.
struct ItemOf<K>(Item, PhantomData<K>);

impl<'de, K: Listed> Deserialize<'de> for ItemOf<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ItemVisitor<K>(PhantomData<K>);

        impl<'de, K: Listed> Visitor<'de> for ItemVisitor<K> {
            type Value = Item;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&item_forms::<K>())
            }

            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Self::Value, E> {
                match name.trim() {
                    "" => Err(E::custom(format!(
                        "a {} name must be a non-empty string",
                        K::ITEM
                    ))),
                    SPLICE => Ok(Item::Rest),
                    name => Ok(Item::Name(name.to_owned())),
                }
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let noun = K::ITEM;
                let (mut named, mut drop) = (None, None);
                while let Some(key) = map.next_key::<String>()? {
                    if key == noun {
                        named = Some(map.next_value::<String>()?);
                    } else if key == "drop" {
                        drop = Some(map.next_value::<bool>()?);
                    } else {
                        map.next_value::<IgnoredAny>()?;
                        return Err(A::Error::custom(format!(
                            "a drop takes only `{noun}` and `drop`, found `{key}`"
                        )));
                    }
                }
                let name = named.as_deref().map(str::trim).unwrap_or_default();
                if name.is_empty() {
                    return Err(A::Error::custom(format!(
                        "a drop needs `{noun}`, a non-empty string"
                    )));
                }
                if drop != Some(true) {
                    return Err(A::Error::custom(format!(
                        "a table in a `{}` list drops a {noun}, so it needs `drop = true`: write `\"{name}\"` to keep the {noun}",
                        K::KEY
                    )));
                }
                Ok(Item::Drop(name.to_owned()))
            }
        }

        (deserializer.deserialize_any(ItemVisitor::<K>(PhantomData)))
            .map(|item| Self(item, PhantomData))
    }
}

impl<'de, K: Listed> Deserialize<'de> for NameList<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ListVisitor<K>(PhantomData<K>);

        impl<'de, K: Listed> Visitor<'de> for ListVisitor<K> {
            type Value = NameList<K>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "a list, each item {}", item_forms::<K>())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(ItemOf(item, _)) = seq.next_element::<ItemOf<K>>()? {
                    items.push(item);
                }
                NameList::new(items).map_err(A::Error::custom)
            }
        }

        deserializer.deserialize_seq(ListVisitor(PhantomData))
    }
}

/// `{ <item> = "name", drop = true }`.
struct DropOf<'a, K>(&'a str, PhantomData<K>);

impl<K: Listed> Serialize for DropOf<'_, K> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry(K::ITEM, self.0)?;
        map.serialize_entry("drop", &true)?;
        map.end()
    }
}

impl<K: Listed> Serialize for NameList<K> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for item in &self.0 {
            match item {
                Item::Rest => seq.serialize_element(SPLICE)?,
                Item::Name(name) => seq.serialize_element(name)?,
                Item::Drop(name) => seq.serialize_element(&DropOf::<K>(name, PhantomData))?,
            }
        }
        seq.end()
    }
}
