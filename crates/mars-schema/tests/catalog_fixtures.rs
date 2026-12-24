use std::collections::BTreeSet;
use std::path::Path;

use mars_schema::diagnostic::{PathSegment, Severity};
use mars_schema::field_catalog::{FieldDef, FieldShape, field_catalog};
use mars_schema::item::DefinitionKind;
use mars_schema::read::{Reading, read};
use serde_json::{Value, json};

mod common;

const KINDS: [(DefinitionKind, &str); 2] = [
    (DefinitionKind::Agent, "agents/sample.md"),
    (DefinitionKind::Skill, "skills/sample/SKILL.md"),
];

#[test]
fn catalogs_match_fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/catalog");
    for (kind, _) in KINDS {
        common::assert_file(
            &dir.join(format!("{kind}.json")),
            &common::pretty(&field_catalog(kind)),
        );
    }
}

fn read_fields(path: &str, fields: Value) -> Reading {
    read(path, &format!("---\n{fields}\n---\n")).unwrap()
}

// Each child gets a turn in an otherwise valid container. Match is a one-of object.
fn samples(key: &str, shape: &FieldShape) -> Vec<Value> {
    match shape {
        FieldShape::String { .. } => vec![json!("sample")],
        FieldShape::Bool => vec![json!(false)],
        FieldShape::Enum { values } => values.iter().map(|choice| json!(choice.value)).collect(),
        FieldShape::Any => vec![json!({"nested": [42, true, null]})],
        FieldShape::List { of } => samples(key, of)
            .into_iter()
            .map(|value| json!([value]))
            .collect(),
        FieldShape::Map { value } => {
            let entry = match key {
                "tools" => "bash",
                "harness-overrides" => "claude",
                _ => "sample",
            };
            let mut values: Vec<_> = samples(entry, value)
                .into_iter()
                .map(|value| json!({entry: value}))
                .collect();
            if key == "metadata" {
                values.push(json!({"type": "workflow"}));
            }
            values
        }
        FieldShape::Object { fields } => {
            let children: Vec<_> = fields
                .iter()
                .map(|field| (field.key, samples(field.key, &field.shape)))
                .collect();
            if key == "match" {
                return children
                    .into_iter()
                    .flat_map(|(child, samples)| {
                        samples
                            .into_iter()
                            .map(move |sample| json!({child: sample}))
                    })
                    .collect();
            }
            let base: serde_json::Map<_, _> = children
                .iter()
                .map(|(key, samples)| (key.to_string(), samples[0].clone()))
                .collect();
            children
                .into_iter()
                .flat_map(|(child, values)| {
                    let base = &base;
                    values.into_iter().map(move |value| {
                        let mut object = base.clone();
                        object.insert(child.to_string(), value);
                        Value::Object(object)
                    })
                })
                .collect()
        }
    }
}

const UNKNOWN: &str = "catalog-probe-unknown";

fn unknown_objects(
    key: &str,
    shape: &FieldShape,
    sample: &Value,
    path: Vec<PathSegment>,
) -> Vec<(Value, Vec<PathSegment>)> {
    match shape {
        FieldShape::Object { fields } => {
            let mut unknown = sample.as_object().unwrap().clone();
            let mut unknown_path = path.clone();
            if key == "match" {
                unknown.clear();
            } else {
                unknown_path.push(PathSegment::Key(UNKNOWN.to_owned()));
            }
            unknown.insert(UNKNOWN.to_owned(), json!("sample"));
            let mut probes = vec![(Value::Object(unknown), unknown_path)];
            for child in fields
                .iter()
                .filter(|child| sample.get(child.key).is_some())
            {
                let mut child_path = path.clone();
                child_path.push(PathSegment::Key(child.key.to_owned()));
                for (value, path) in
                    unknown_objects(child.key, &child.shape, &sample[child.key], child_path)
                {
                    let mut object = sample.clone();
                    object[child.key] = value;
                    probes.push((object, path));
                }
            }
            probes
        }
        FieldShape::List { of } => {
            let mut path = path;
            path.push(PathSegment::Index(0));
            unknown_objects(key, of, &sample[0], path)
                .into_iter()
                .map(|(value, path)| (json!([value]), path))
                .collect()
        }
        _ => Vec::new(),
    }
}

#[test]
fn catalogs_match_readers() {
    for (kind, path) in KINDS {
        let catalog = field_catalog(kind);
        let absent = serde_json::to_value(read_fields(path, json!({}))).unwrap();
        for FieldDef {
            key,
            shape,
            default,
            ..
        } in catalog.iter().copied()
        {
            assert_eq!(&absent["fields"][key], default, "{kind}.{key}");
            let values = samples(key, shape);
            for value in &values {
                let reading = read_fields(path, json!({(*key): value}));
                assert!(
                    !reading.diagnostics().iter().any(|diag| {
                        (diag.severity == Severity::Error || diag.code == "field.unknown")
                            && diag.path.first() == Some(&PathSegment::Key(key.to_string()))
                    }),
                    "{kind}.{key}: {value}: {:?}",
                    reading.diagnostics(),
                );
                if *key == "skills" {
                    assert_eq!(
                        &serde_json::to_value(reading).unwrap()["fields"]["skills"],
                        value
                    );
                }
            }

            for (value, issue_path) in unknown_objects(
                key,
                shape,
                &values[0],
                vec![PathSegment::Key(key.to_string())],
            ) {
                let reading = read_fields(path, json!({(*key): value}));
                // The skills object silently ignores extras; model policy match/override rejects them.
                if *key == "skills" {
                    assert!(
                        !reading
                            .diagnostics()
                            .iter()
                            .any(|diag| diag.path == issue_path)
                    );
                    assert_eq!(
                        serde_json::to_value(reading).unwrap()["fields"]["skills"],
                        values[0]
                    );
                } else {
                    let code = if issue_path.len() > 3
                        || matches!(issue_path.last(), Some(PathSegment::Key(key)) if key == "match")
                    {
                        "field.value"
                    } else {
                        "field.unknown"
                    };
                    assert!(
                        reading
                            .diagnostics()
                            .iter()
                            .any(|diag| diag.path == issue_path && diag.code == code),
                        "{issue_path:?}: {:?}",
                        reading.diagnostics()
                    );
                }
            }
        }

        // Optional Agent output keys are only present after reading a value. A skill's
        // harness-overrides is reader-only and intentionally skipped by the wire format.
        let populated = match kind {
            DefinitionKind::Agent => {
                json!({
                    "models": [{"model": "sample"}],
                    "cross-family": ["lab"],
                    "append-instructions": "sample"
                })
            }
            DefinitionKind::Skill => json!({"harness-overrides": {"claude": {"sample": true}}}),
        };
        let reading = read_fields(path, populated);
        let fields = serde_json::to_value(&reading).unwrap();
        let mut keys: BTreeSet<&str> = fields["fields"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        if let Reading::Skill(reading) = reading {
            assert!(!reading.fields.unwrap().harness_overrides.entries.is_empty());
            assert!(keys.insert("harness-overrides"));
        }
        assert_eq!(catalog.len(), keys.len(), "{kind}");
        assert_eq!(
            catalog
                .iter()
                .map(|field| field.key)
                .collect::<BTreeSet<_>>(),
            keys,
            "{kind}"
        );
    }
}
