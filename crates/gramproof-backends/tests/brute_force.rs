#![cfg(all(feature = "xgrammar-oracle", feature = "llguidance-oracle"))]

//! Brute-force agreement: on small schemas, exhaustive
//! enumeration of candidate texts through the real backend
//! oracles must agree with the checker's verdicts.
//!
//! * If enumeration finds a text the oracle accepts whose
//!   value the reference validator rejects, the checker must
//!   report UNSOUND.
//! * If the checker reports SOUND, enumeration must find no
//!   such text and no validator-valid value the oracle
//!   rejects.

use gramproof_core::oracle::SchemaOracle;
use gramproof_core::{check, CheckOptions, Verdict};
use serde_json::{json, Value};

fn string_universe() -> Vec<String> {
    let alphabet = ['a', 'b', '-', '0', '@', '.', '"', 'é'];
    let mut out = vec![String::new()];
    let mut level = vec![String::new()];
    for _ in 0..3 {
        let mut next = Vec::new();
        for prefix in &level {
            for c in alphabet {
                let candidate = format!("{prefix}{c}");
                out.push(candidate.clone());
                next.push(candidate);
            }
        }
        level = next;
    }
    out
}

fn value_universe() -> Vec<Value> {
    let mut values = vec![
        Value::Null,
        Value::Bool(true),
        Value::Bool(false),
        json!(0),
        json!(1),
        json!(-1),
        json!(2),
        json!(0.5),
        json!([]),
        json!([0]),
        json!([1, 2]),
        json!({}),
    ];
    for text in string_universe() {
        values.push(Value::String(text.clone()));
        values.push(json!({"s": text}));
        values.push(json!({"s": text, "n": 1}));
        values.push(json!({"n": 1}));
        values.push(json!([text]));
    }
    values
}

fn serializations(value: &Value) -> Vec<String> {
    let Value::Object(map) = value else {
        return vec![gramproof_core::valueset::serialize_value(value)];
    };
    let keys: Vec<&String> = map.keys().collect();
    if keys.len() > 3 {
        return vec![gramproof_core::valueset::serialize_value(value)];
    }
    let mut orders: Vec<Vec<&String>> = vec![Vec::new()];
    for key in &keys {
        let mut next = Vec::new();
        for order in &orders {
            for pos in 0..=order.len() {
                let mut inserted = order.clone();
                inserted.insert(pos, key);
                next.push(inserted);
            }
        }
        orders = next;
    }
    orders
        .iter()
        .map(|order| {
            let parts: Vec<String> = order
                .iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap(),
                        gramproof_core::valueset::serialize_value(&map[*key],)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        })
        .collect()
}

fn schemas() -> Vec<Value> {
    vec![
        json!({
            "type": "object",
            "properties": {
                "s": {"type": "string", "pattern": "^[ab-]+$", "minLength": 2},
                "n": {"type": "integer", "minimum": 0}
            },
            "required": ["s"],
            "additionalProperties": false
        }),
        json!({
            "type": "object",
            "properties": {
                "s": {"type": "string", "format": "email"}
            },
            "required": ["s"],
            "additionalProperties": false
        }),
        json!({
            "type": "array",
            "items": {"type": "string", "maxLength": 2},
            "minItems": 1,
            "maxItems": 2
        }),
        json!({
            "type": "object",
            "properties": {
                "s": {"type": "string", "pattern": "^[é\"]+$"},
                "n": {"type": "integer"}
            },
            "required": ["s", "n"],
            "additionalProperties": false
        }),
        json!({
            "anyOf": [
                {"type": "string", "pattern": "^a+$"},
                {"type": "integer", "minimum": 2}
            ]
        }),
        json!({
            "type": "object",
            "properties": {"s": {"type": "string"}},
            "additionalProperties": false
        }),
    ]
}

fn agree(doc: &Value) {
    let values = value_universe();
    let validator = SchemaOracle::build(doc).expect("validator");
    for name in ["xgrammar", "llguidance"] {
        let backend =
            gramproof_backends::backend_by_name(name).expect("backend");
        let report = check(doc, backend.as_ref(), &CheckOptions::default());
        let mut oracle = backend.oracle(doc);
        let Some(oracle) = &mut oracle else {
            continue;
        };
        let mut unsound_found = false;
        let mut incomplete_found = false;
        for value in &values {
            // Backends emit object keys in a fixed order;
            // a value counts as emittable when any key
            // order of its serialization is accepted.
            let accepted = serializations(value)
                .iter()
                .any(|text| oracle.accepts(text));
            let valid = validator.is_valid(value);
            if accepted && !valid {
                unsound_found = true;
            }
            if valid && !accepted {
                incomplete_found = true;
            }
        }
        if unsound_found {
            assert_eq!(
                report.verdict,
                Verdict::Unsound,
                "{name} on {doc}: enumeration found an unsoundness \
                     witness but verdict is {:?}",
                report.verdict
            );
        }
        if report.verdict == Verdict::Sound {
            assert!(
                !unsound_found,
                "{name} on {doc}: SOUND but enumeration found \
                     an unsoundness witness"
            );
            assert!(
                !incomplete_found,
                "{name} on {doc}: SOUND but enumeration found \
                     a completeness witness"
            );
        }
    }
}

#[test]
fn agrees_pattern_length_object() {
    agree(&schemas()[0]);
}

#[test]
fn agrees_email_object() {
    agree(&schemas()[1]);
}

#[test]
fn agrees_bounded_string_array() {
    agree(&schemas()[2]);
}

#[test]
fn agrees_non_ascii_pattern_object() {
    agree(&schemas()[3]);
}

#[test]
fn agrees_any_of() {
    agree(&schemas()[4]);
}

#[test]
fn agrees_plain_object() {
    agree(&schemas()[5]);
}
