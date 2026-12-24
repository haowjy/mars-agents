//! `append_instructions` value: a string or list of strings, where a text that is only `...`
//! stands for the text from the layer below.
//!
//! Shared across `[models.<alias>]`, `[agents.<name>]`, `models` entries, and agent profiles.

use serde::{Deserialize, Serialize};

/// The text that stands for the text from the layer below, as a list item or as the whole string,
/// with or without whitespace around it. Within a longer text it is literal.
pub const APPEND_INSTRUCTIONS_SPLICE: &str = "...";

/// One layer's authored `append_instructions`: either replaces the lower layer, or splices the
/// lower layer's text where it says `...`. Every text held is trimmed and none is empty or `...`,
/// so a value, merged or not, reads back from `mars.lock` as it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppendInstructions {
    /// No `...`: replaces the lower layer's text.
    /// Empty (`""`, `[]`, or all-whitespace items) clears the lower layer.
    Replace(Vec<String>),
    /// `...` once: `before`, then the lower layer's text, then `after`.
    Splice {
        before: Vec<String>,
        after: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppendInstructionsError {
    /// Value is neither a string nor a list of strings.
    InvalidType { found: String },
    /// `...` more than once.
    SpliceTwice,
    /// `...` in a context with no layer below (an agent profile).
    SpliceInProfile,
}

impl AppendInstructionsError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::InvalidType { .. } => {
                "`append_instructions` must be a string or a list of strings"
            }
            Self::SpliceTwice => "`...` may appear at most once in `append_instructions`",
            Self::SpliceInProfile => {
                "`...` stands for the text from the layer below; a profile has none"
            }
        }
    }
}

impl AppendInstructions {
    /// Build from the authored texts; a plain string is a list of one.
    fn from_texts<T: AsRef<str>>(
        texts: impl IntoIterator<Item = T>,
        allow_splice: bool,
    ) -> Result<Self, AppendInstructionsError> {
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut saw_splice = false;
        for text in texts {
            let text = text.as_ref().trim();
            if text.is_empty() {
                continue;
            }
            if text == APPEND_INSTRUCTIONS_SPLICE {
                if !allow_splice {
                    return Err(AppendInstructionsError::SpliceInProfile);
                }
                if saw_splice {
                    return Err(AppendInstructionsError::SpliceTwice);
                }
                saw_splice = true;
                continue;
            }
            if saw_splice {
                after.push(text.to_string());
            } else {
                before.push(text.to_string());
            }
        }
        if saw_splice {
            Ok(Self::Splice { before, after })
        } else {
            Ok(Self::Replace(before))
        }
    }

    /// Parse from a YAML value (agent profile frontmatter or `models` entry).
    /// Returns `Ok(None)` for YAML `null`.
    pub fn from_yaml(
        value: &serde_yaml::Value,
        allow_splice: bool,
    ) -> Result<Option<Self>, AppendInstructionsError> {
        match value {
            serde_yaml::Value::Null => Ok(None),
            serde_yaml::Value::String(text) => Self::from_texts([text], allow_splice).map(Some),
            serde_yaml::Value::Sequence(seq) => {
                let mut items = Vec::with_capacity(seq.len());
                for item in seq {
                    let Some(text) = item.as_str() else {
                        return Err(AppendInstructionsError::InvalidType {
                            found: crate::ordered::plain(value),
                        });
                    };
                    items.push(text);
                }
                Self::from_texts(items, allow_splice).map(Some)
            }
            other => Err(AppendInstructionsError::InvalidType {
                found: crate::ordered::plain(other),
            }),
        }
    }

    /// Layer `self` (higher) over `lower`. Associative across any number of layers:
    /// - `Replace` replaces `lower` completely (empty clears).
    /// - `Splice` over `None` keeps `Splice` so a lower layer folded in later still splices.
    /// - `Splice` over `Some(Replace(l))` yields `Replace(before + l + after)`.
    /// - `Splice` over `Some(Splice { before: lb, after: la })` yields
    ///   `Splice { before: before + lb, after: la + after }`.
    pub fn over(&self, lower: Option<&Self>) -> Self {
        match (self, lower) {
            (Self::Replace(items), _) => Self::Replace(items.clone()),
            (Self::Splice { .. }, None) => self.clone(),
            (Self::Splice { before, after }, Some(Self::Replace(lower_items))) => {
                let mut merged = Vec::with_capacity(before.len() + lower_items.len() + after.len());
                merged.extend(before.iter().cloned());
                merged.extend(lower_items.iter().cloned());
                merged.extend(after.iter().cloned());
                Self::Replace(merged)
            }
            (
                Self::Splice { before, after },
                Some(Self::Splice {
                    before: lower_before,
                    after: lower_after,
                }),
            ) => {
                let mut merged_before = Vec::with_capacity(before.len() + lower_before.len());
                merged_before.extend(before.iter().cloned());
                merged_before.extend(lower_before.iter().cloned());
                let mut merged_after = Vec::with_capacity(lower_after.len() + after.len());
                merged_after.extend(lower_after.iter().cloned());
                merged_after.extend(after.iter().cloned());
                Self::Splice {
                    before: merged_before,
                    after: merged_after,
                }
            }
        }
    }

    /// Merge two optional layers (`higher` over `lower`).
    pub fn merge_layers(lower: Option<&Self>, higher: Option<&Self>) -> Option<Self> {
        match (lower, higher) {
            (lower, Some(higher)) => Some(higher.over(lower)),
            (Some(lower), None) => Some(lower.clone()),
            (None, None) => None,
        }
    }
}

impl Serialize for AppendInstructions {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Replace(items) => match items.as_slice() {
                [] => serializer.serialize_str(""),
                [single] => serializer.serialize_str(single),
                many => many.serialize(serializer),
            },
            Self::Splice { before, after } => {
                let mut list: Vec<&str> = Vec::with_capacity(before.len() + 1 + after.len());
                list.extend(before.iter().map(String::as_str));
                list.push(APPEND_INSTRUCTIONS_SPLICE);
                list.extend(after.iter().map(String::as_str));
                list.serialize(serializer)
            }
        }
    }
}

impl<'de> Deserialize<'de> for AppendInstructions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AppendInstructionsVisitor;

        impl<'de> serde::de::Visitor<'de> for AppendInstructionsVisitor {
            type Value = AppendInstructions;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a string or a list of strings")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                AppendInstructions::from_texts([value], true)
                    .map_err(|err| E::custom(err.message()))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<String>()? {
                    items.push(item);
                }
                AppendInstructions::from_texts(items, true)
                    .map_err(|err| serde::de::Error::custom(err.message()))
            }
        }

        deserializer.deserialize_any(AppendInstructionsVisitor)
    }
}
