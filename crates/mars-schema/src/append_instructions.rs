//! `append_instructions` value: a string or list of strings, with `"..."` as a list item
//! standing for the text from the layer below.
//!
//! Shared across `[models.<alias>]`, `[agents.<name>]`, `models` entries, and agent profiles.

use serde::{Deserialize, Serialize};

/// The list item that stands for the text from the layer below. Only a whole list item matching
/// this token splices; `"..."` inside a text string or as a plain string value is literal.
pub const APPEND_INSTRUCTIONS_SPLICE: &str = "...";

/// One layer's authored `append_instructions`: either replaces the lower layer, or splices the
/// lower layer's text at the single `"..."` item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppendInstructions {
    /// A plain string or a list with no `"..."`: replaces the lower layer's text.
    /// Empty (`""`, `[]`, or all-whitespace items) clears the lower layer.
    Replace(Vec<String>),
    /// A list containing `"..."` once: `before`, then the lower layer's text, then `after`.
    Splice {
        before: Vec<String>,
        after: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppendInstructionsError {
    /// Value is neither a string nor a list of strings.
    InvalidType { found: String },
    /// List contains `"..."` more than once.
    SpliceTwice,
    /// List contains `"..."` in a context with no layer below (an agent profile).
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
    /// Build from a single plain string. Plain strings always replace (never splice, even if the
    /// string itself is `"..."`). Empty or whitespace-only clears.
    pub fn from_string(text: &str) -> Self {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            Self::Replace(Vec::new())
        } else {
            Self::Replace(vec![trimmed.to_string()])
        }
    }

    /// Wrap an already-resolved single block of text as a `Replace` value.
    pub fn from_resolved(text: String) -> Self {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            Self::Replace(Vec::new())
        } else {
            Self::Replace(vec![trimmed.to_string()])
        }
    }

    /// Build from a list of string items. A list item equal to `"..."` splices the layer below.
    pub fn from_list(
        items: Vec<String>,
        allow_splice: bool,
    ) -> Result<Self, AppendInstructionsError> {
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut saw_splice = false;
        for item in items {
            if item == APPEND_INSTRUCTIONS_SPLICE {
                if !allow_splice {
                    return Err(AppendInstructionsError::SpliceInProfile);
                }
                if saw_splice {
                    return Err(AppendInstructionsError::SpliceTwice);
                }
                saw_splice = true;
                continue;
            }
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            if saw_splice {
                after.push(trimmed.to_string());
            } else {
                before.push(trimmed.to_string());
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
            serde_yaml::Value::String(text) => Ok(Some(Self::from_string(text))),
            serde_yaml::Value::Sequence(seq) => {
                let mut items = Vec::with_capacity(seq.len());
                for item in seq {
                    let Some(text) = item.as_str() else {
                        return Err(AppendInstructionsError::InvalidType {
                            found: crate::ordered::plain(value),
                        });
                    };
                    items.push(text.to_string());
                }
                Self::from_list(items, allow_splice).map(Some)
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

    /// Render the final text with nothing further below this layer, joining non-empty items with
    /// a blank line. Returns `None` if empty/cleared.
    pub fn resolve(&self) -> Option<String> {
        let joined = match self {
            Self::Replace(items) => {
                if items.is_empty() {
                    return None;
                }
                items.join("\n\n")
            }
            Self::Splice { before, after } => {
                let mut parts = Vec::with_capacity(before.len() + after.len());
                parts.extend(before.iter().map(String::as_str));
                parts.extend(after.iter().map(String::as_str));
                if parts.is_empty() {
                    return None;
                }
                parts.join("\n\n")
            }
        };
        Some(joined)
    }

    /// Whether resolving this value produces non-empty text.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Replace(items) => items.is_empty(),
            Self::Splice { before, after } => before.is_empty() && after.is_empty(),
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
                Ok(AppendInstructions::from_string(value))
            }

            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(AppendInstructions::from_string(&value))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<String>()? {
                    items.push(item);
                }
                AppendInstructions::from_list(items, true)
                    .map_err(|err| serde::de::Error::custom(err.message()))
            }
        }

        deserializer.deserialize_any(AppendInstructionsVisitor)
    }
}
