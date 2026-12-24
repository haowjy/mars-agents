use serde::Serialize;
use serde_yaml::Value;

use crate::diagnostic::SchemaDiagnostic;
use crate::item::DefinitionKind;

/// The preferred authored shape and the default reported by the reader.
#[derive(Serialize)]
pub struct FieldDef {
    pub key: &'static str,
    pub shape: FieldShape,
    pub default: serde_json::Value,
    pub status: FieldStatus,
    pub summary: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldStatus {
    Current,
    Deprecated { r#use: &'static str },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum FieldShape {
    #[serde(rename_all = "camelCase")]
    String {
        non_empty: bool,
        multiline: bool,
    },
    Bool,
    Enum {
        values: Vec<EnumValue>,
    },
    List {
        of: Box<Self>,
    },
    Map {
        value: Box<Self>,
    },
    Object {
        fields: Vec<FieldDef>,
    },
    Any,
}

#[derive(Clone, Serialize)]
pub struct EnumValue {
    pub value: &'static str,
    pub summary: Option<&'static str>,
}

impl EnumValue {
    pub(crate) const fn described(value: &'static str, summary: &'static str) -> Self {
        Self {
            value,
            summary: Some(summary),
        }
    }
}

impl FieldShape {
    pub(crate) fn string(non_empty: bool, multiline: bool) -> Self {
        Self::String {
            non_empty,
            multiline,
        }
    }

    pub(crate) fn choices(choices: &[EnumValue]) -> Self {
        Self::Enum {
            values: choices.to_vec(),
        }
    }

    pub(crate) fn list(self) -> Self {
        Self::List { of: Box::new(self) }
    }

    pub(crate) fn map(self) -> Self {
        Self::Map {
            value: Box::new(self),
        }
    }
}

impl FieldDef {
    pub(crate) fn new(
        key: &'static str,
        shape: FieldShape,
        default: serde_json::Value,
        summary: &'static str,
    ) -> Self {
        Self {
            key,
            shape,
            default,
            status: FieldStatus::Current,
            summary,
        }
    }
}

type ReadField<P> = fn(&'static str, &Value, &mut P, &mut Vec<SchemaDiagnostic>);

pub(crate) struct Field<P> {
    pub def: FieldDef,
    pub aliases: &'static [&'static str],
    pub read: ReadField<P>,
}

impl<P> Field<P> {
    pub(crate) fn new(
        key: &'static str,
        shape: FieldShape,
        default: serde_json::Value,
        summary: &'static str,
        read: ReadField<P>,
    ) -> Self {
        Self {
            def: FieldDef::new(key, shape, default, summary),
            aliases: &[],
            read,
        }
    }

    pub(crate) const fn with_aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }
}

/// The known frontmatter fields in editor display order. Retired keys are not fields.
pub fn field_catalog(kind: DefinitionKind) -> Vec<&'static FieldDef> {
    match kind {
        DefinitionKind::Agent => crate::agent::AGENT_FIELDS
            .iter()
            .map(|field| &field.def)
            .collect(),
        DefinitionKind::Skill => crate::skill::SKILL_FIELDS
            .iter()
            .map(|field| &field.def)
            .collect(),
    }
}

/// Define the canonical spellings once, irrespective of how a type serializes.
macro_rules! field_values {
    (($($borrow:tt)*), $receiver:ident; $($variant:ident => $text:literal, $summary:literal);+ $(;)?) => {
        pub const VALUES: &'static [&'static str] = &[$($text),+];
        pub(crate) const CHOICES: &[$crate::field_catalog::EnumValue] = &[
            $($crate::field_catalog::EnumValue::described($text, $summary)),+
        ];

        pub fn parse(value: &str) -> Option<Self> {
            match value {
                $($text => Some(Self::$variant),)+
                _ => None,
            }
        }

        pub const fn as_str($($borrow)* $receiver) -> &'static str {
            match $receiver {
                $(Self::$variant => $text,)+
            }
        }
    };
}
pub(crate) use field_values;

pub(crate) const fn joined_len(values: &[&str]) -> usize {
    let mut len = 0;
    let mut i = 0;
    while i < values.len() {
        len += values[i].len();
        if i > 0 {
            len += 2;
        }
        i += 1;
    }
    len
}

pub(crate) const fn join_values<const N: usize>(values: &[&str]) -> [u8; N] {
    let mut bytes = [0; N];
    let mut i = 0;
    let mut pos = 0;
    while i < values.len() {
        if i > 0 {
            bytes[pos] = b',';
            bytes[pos + 1] = b' ';
            pos += 2;
        }
        let value = values[i].as_bytes();
        let mut j = 0;
        while j < value.len() {
            bytes[pos] = value[j];
            pos += 1;
            j += 1;
        }
        i += 1;
    }
    assert!(pos == N);
    bytes
}

macro_rules! allowed_values_alias {
    () => {
        #[deprecated(note = "Use VALUES or field_catalog::field_catalog instead")]
        pub const ALLOWED: &'static str = {
            use $crate::field_catalog::{join_values, joined_len};
            match std::str::from_utf8(&join_values::<{ joined_len(Self::VALUES) }>(Self::VALUES)) {
                Ok(text) => text,
                Err(_) => panic!("joining UTF-8 values preserves UTF-8"),
            }
        };
    };
}
pub(crate) use allowed_values_alias;
