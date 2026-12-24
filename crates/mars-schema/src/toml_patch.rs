//! Comment-preserving TOML edits for config files (`mars.toml`, `config.toml`, `mars.local.toml`).
//!
//! Callers pass a sequence of [`TomlEditOp`]s (`set`, `remove`, `append`); comments and every
//! untouched line survive via `toml_edit`.

use serde::Deserialize;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use crate::ordered::{MAX_SAFE_INTEGER, OrderedValue};

/// One lossless edit to a TOML document.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum TomlEditOp {
    /// Set `path` to `value`, creating missing intermediate tables.
    Set {
        path: Vec<String>,
        value: OrderedValue,
    },
    /// Remove the key or table at `path`. A missing key or ancestor is a no-op.
    Remove { path: Vec<String> },
    /// Append `value` to the array at `path`, creating missing tables and an array if absent.
    Append {
        path: Vec<String>,
        value: OrderedValue,
    },
}

/// Why [`edit_toml`] could not apply an edit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TomlEditError {
    #[error("invalid TOML: {0}")]
    InvalidToml(String),
    #[error("edit path must not be empty")]
    EmptyPath,
    #[error("TOML has no null value; use `remove` to delete `{0}`")]
    NullValue(String),
    #[error("integer {0} is beyond ±(2^53 − 1) and cannot cross to JavaScript exactly")]
    IntegerTooLarge(String),
    #[error("TOML numbers must be finite")]
    NonFiniteFloat,
    #[error("{0}")]
    TypeMismatch(String),
}

impl TomlEditError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidToml(_) => "toml.invalid",
            Self::EmptyPath => "toml.invalid-path",
            Self::NullValue(_) => "toml.null-value",
            Self::IntegerTooLarge(_) => "toml.integer-too-large",
            Self::NonFiniteFloat => "toml.non-finite-float",
            Self::TypeMismatch(_) => "toml.type-mismatch",
        }
    }
}

/// Apply `ops` in order to `text`, preserving comments and every untouched line.
pub fn edit_toml(text: &str, ops: &[TomlEditOp]) -> Result<String, TomlEditError> {
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(|error| TomlEditError::InvalidToml(error.to_string()))?;

    for op in ops {
        match op {
            TomlEditOp::Set { path, value } => apply_set(&mut doc, path, value)?,
            TomlEditOp::Remove { path } => apply_remove(&mut doc, path)?,
            TomlEditOp::Append { path, value } => apply_append(&mut doc, path, value)?,
        }
    }

    Ok(doc.to_string())
}

fn split_path(path: &[String]) -> Result<(&[String], &str), TomlEditError> {
    let Some((leaf, ancestors)) = path.split_last() else {
        return Err(TomlEditError::EmptyPath);
    };
    Ok((ancestors, leaf.as_str()))
}

fn ensure_parent_table<'a>(
    doc: &'a mut DocumentMut,
    ancestors: &[String],
) -> Result<(&'a mut dyn TableLike, bool), TomlEditError> {
    let mut current: &mut dyn TableLike = doc.as_table_mut();
    let mut in_inline = false;
    let last_idx = ancestors.len().saturating_sub(1);

    for (idx, segment) in ancestors.iter().enumerate() {
        let needs_create = current.get(segment).is_none_or(Item::is_none);
        if needs_create {
            if in_inline {
                current.insert(segment, Item::Value(Value::InlineTable(InlineTable::new())));
            } else {
                let mut table = Table::new();
                if idx < last_idx {
                    table.set_implicit(true);
                }
                current.insert(segment, Item::Table(table));
            }
        }
        let item = current
            .get_mut(segment)
            .expect("inserted or existing segment");
        if item.is_inline_table() {
            in_inline = true;
        }
        let Some(next) = item.as_table_like_mut() else {
            return Err(TomlEditError::TypeMismatch(format!(
                "`{}` is not a table",
                ancestors[..=idx].join(".")
            )));
        };
        current = next;
    }

    Ok((current, in_inline))
}

fn write_leaf(parent: &mut dyn TableLike, leaf: &str, item: Item) {
    // Mutating in place keeps the existing key's decor (leading comments above the key).
    if let Some(existing) = parent.get_mut(leaf) {
        *existing = item;
    } else {
        parent.insert(leaf, item);
    }
}

fn apply_set(
    doc: &mut DocumentMut,
    path: &[String],
    value: &OrderedValue,
) -> Result<(), TomlEditError> {
    let (ancestors, leaf) = split_path(path)?;
    let dotted = path.join(".");
    let (parent, in_inline) = ensure_parent_table(doc, ancestors)?;

    if let OrderedValue::Object(map) = value {
        let existing_is_inline = parent.get(leaf).is_some_and(Item::is_inline_table);
        if in_inline || existing_is_inline {
            let mut inline = to_inline_table(map, &dotted)?;
            if let Some(old_decor) = parent
                .get(leaf)
                .and_then(Item::as_value)
                .map(|v| v.decor().clone())
            {
                *inline.decor_mut() = old_decor;
            }
            write_leaf(parent, leaf, Item::Value(Value::InlineTable(inline)));
        } else {
            let mut table = to_table(map, &dotted)?;
            if let Some(old_decor) = parent
                .get(leaf)
                .and_then(Item::as_table)
                .map(|t| t.decor().clone())
            {
                *table.decor_mut() = old_decor;
            }
            write_leaf(parent, leaf, Item::Table(table));
        }
        return Ok(());
    }

    let mut new_val = to_toml_value(value, &dotted)?;
    if let Some(old_decor) = parent
        .get(leaf)
        .and_then(Item::as_value)
        .map(|v| v.decor().clone())
    {
        *new_val.decor_mut() = old_decor;
    }
    write_leaf(parent, leaf, Item::Value(new_val));
    Ok(())
}

fn apply_remove(doc: &mut DocumentMut, path: &[String]) -> Result<(), TomlEditError> {
    let (ancestors, leaf) = split_path(path)?;
    let mut current: &mut dyn TableLike = doc.as_table_mut();

    for (idx, segment) in ancestors.iter().enumerate() {
        let Some(item) = current.get_mut(segment) else {
            return Ok(());
        };
        if item.is_none() {
            return Ok(());
        }
        let Some(next) = item.as_table_like_mut() else {
            return Err(TomlEditError::TypeMismatch(format!(
                "`{}` is not a table",
                ancestors[..=idx].join(".")
            )));
        };
        current = next;
    }

    current.remove(leaf);
    Ok(())
}

fn apply_append(
    doc: &mut DocumentMut,
    path: &[String],
    value: &OrderedValue,
) -> Result<(), TomlEditError> {
    let (ancestors, leaf) = split_path(path)?;
    let dotted = path.join(".");
    let (parent, _in_inline) = ensure_parent_table(doc, ancestors)?;
    let new_val = to_toml_value(value, &dotted)?;

    match parent.get_mut(leaf) {
        None => {
            let mut arr = Array::new();
            arr.push(new_val);
            parent.insert(leaf, Item::Value(Value::Array(arr)));
            Ok(())
        }
        Some(item) if item.is_none() => {
            let mut arr = Array::new();
            arr.push(new_val);
            *item = Item::Value(Value::Array(arr));
            Ok(())
        }
        Some(Item::Value(Value::Array(arr))) => {
            arr.push(new_val);
            Ok(())
        }
        Some(_) => Err(TomlEditError::TypeMismatch(format!(
            "`{dotted}` is not an array"
        ))),
    }
}

fn to_toml_value(value: &OrderedValue, path: &str) -> Result<Value, TomlEditError> {
    match value {
        OrderedValue::Null => Err(TomlEditError::NullValue(path.to_owned())),
        OrderedValue::Bool(b) => Ok(Value::from(*b)),
        OrderedValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                if i.unsigned_abs() > MAX_SAFE_INTEGER {
                    return Err(TomlEditError::IntegerTooLarge(n.to_string()));
                }
                return Ok(Value::from(i));
            }
            if let Some(u) = n.as_u64() {
                if u > MAX_SAFE_INTEGER {
                    return Err(TomlEditError::IntegerTooLarge(n.to_string()));
                }
                return Ok(Value::from(u as i64));
            }
            let f = n.as_f64().ok_or(TomlEditError::NonFiniteFloat)?;
            if !f.is_finite() {
                return Err(TomlEditError::NonFiniteFloat);
            }
            if f.fract() == 0.0 && f.abs() <= MAX_SAFE_INTEGER as f64 {
                Ok(Value::from(f as i64))
            } else {
                Ok(Value::from(f))
            }
        }
        OrderedValue::String(s) => Ok(Value::from(s.as_str())),
        OrderedValue::Array(items) => {
            let mut arr = Array::new();
            for item in items {
                arr.push(to_toml_value(item, path)?);
            }
            Ok(Value::Array(arr))
        }
        OrderedValue::Object(map) => Ok(Value::InlineTable(to_inline_table(map, path)?)),
    }
}

fn to_inline_table(
    map: &indexmap::IndexMap<String, OrderedValue>,
    path: &str,
) -> Result<InlineTable, TomlEditError> {
    let mut table = InlineTable::new();
    for (key, value) in map {
        let child_path = format!("{path}.{key}");
        table.insert(key, to_toml_value(value, &child_path)?);
    }
    table.fmt();
    Ok(table)
}

fn to_table(
    map: &indexmap::IndexMap<String, OrderedValue>,
    path: &str,
) -> Result<Table, TomlEditError> {
    let mut table = Table::new();
    for (key, value) in map {
        let child_path = format!("{path}.{key}");
        match value {
            OrderedValue::Object(inner) => {
                table.insert(key, Item::Table(to_table(inner, &child_path)?));
            }
            other => {
                table.insert(key, Item::Value(to_toml_value(other, &child_path)?));
            }
        }
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn val(v: serde_json::Value) -> OrderedValue {
        serde_json::from_value(v).expect("json converts to OrderedValue")
    }

    #[test]
    fn set_remove_and_append_keep_comments_and_untouched_lines() {
        let input = "\
# Top comment
[settings]
# Default model comment
default_model = \"opus\" # inline note
disabled-models = [{ lab = \"openai\" }]
custom_key = 42

[models.fable]
model = \"claude-fable-5-1\"
";
        let out = edit_toml(
            input,
            &[
                TomlEditOp::Set {
                    path: vec!["settings".into(), "default_model".into()],
                    value: val(json!("sonnet")),
                },
                TomlEditOp::Append {
                    path: vec!["settings".into(), "disabled-models".into()],
                    value: val(json!({ "model-glob": "grok-*" })),
                },
                TomlEditOp::Remove {
                    path: vec!["models".into(), "fable".into()],
                },
            ],
        )
        .expect("edit succeeds");

        assert!(out.contains("# Top comment"));
        assert!(out.contains("# Default model comment"));
        assert!(out.contains("default_model = \"sonnet\" # inline note"));
        assert!(out.contains("custom_key = 42"));
        assert!(!out.contains("fable"));
        // Reads back cleanly with the appended entry.
        let parsed: toml::Value = toml::from_str(&out).expect("valid TOML");
        let disabled = parsed["settings"]["disabled-models"]
            .as_array()
            .expect("array");
        assert_eq!(disabled.len(), 2);
        assert_eq!(disabled[0]["lab"].as_str(), Some("openai"));
        assert_eq!(disabled[1]["model-glob"].as_str(), Some("grok-*"));
    }

    #[test]
    fn append_creates_missing_table_and_array() {
        let out = edit_toml(
            "",
            &[TomlEditOp::Append {
                path: vec!["settings".into(), "disabled-models".into()],
                value: val(json!({ "lab": "anthropic" })),
            }],
        )
        .expect("edit succeeds");
        let parsed: toml::Value = toml::from_str(&out).expect("valid TOML");
        assert_eq!(
            parsed["settings"]["disabled-models"][0]["lab"].as_str(),
            Some("anthropic")
        );
    }

    #[test]
    fn remove_missing_key_is_noop() {
        let input = "# keep me\n[settings]\ndefault_model = \"sonnet\"\n";
        let out = edit_toml(
            input,
            &[TomlEditOp::Remove {
                path: vec!["settings".into(), "disabled-models".into()],
            }],
        )
        .expect("noop");
        assert_eq!(out, input);
    }

    #[test]
    fn errors_on_non_array_append_and_null_set() {
        let err = edit_toml(
            "[settings]\ndisabled-models = \"anthropic\"\n",
            &[TomlEditOp::Append {
                path: vec!["settings".into(), "disabled-models".into()],
                value: val(json!({ "lab": "openai" })),
            }],
        )
        .unwrap_err();
        assert_eq!(err.code(), "toml.type-mismatch");

        let err = edit_toml(
            "",
            &[TomlEditOp::Set {
                path: vec!["settings".into(), "default_model".into()],
                value: OrderedValue::Null,
            }],
        )
        .unwrap_err();
        assert_eq!(err.code(), "toml.null-value");
    }
}
