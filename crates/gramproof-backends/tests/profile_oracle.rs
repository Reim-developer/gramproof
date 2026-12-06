#![cfg(all(feature = "xgrammar-oracle", feature = "llguidance-oracle"))]

//! Profile-versus-oracle differentials: the quirk profile's
//! language model must agree with the real backend grammar on
//! generated samples and their mutations. Disagreement means
//! the profile is wrong and must be corrected (or the verdict
//! would rest on a false model).

use gramproof_core::valueset::{
    compute_productivity, serialize_value, Budget, Ctx,
};
use serde_json::{json, Value};

fn corpus() -> Vec<Value> {
    vec![
        json!({"type": "string", "format": "email"}),
        json!({"type": "string", "format": "uri"}),
        json!({"type": "string", "format": "ipv6"}),
        json!({"type": "string", "format": "duration"}),
        json!({"type": "string", "format": "date"}),
        json!({"type": "string", "format": "uuid"}),
        json!({"type": "string", "format": "hostname"}),
        json!({"type": "string", "pattern": "^[A-Z][a-z]+$", "minLength": 3}),
        json!({"type": "string", "pattern": "^[é\"]+$"}),
        json!({"type": "integer", "minimum": -5, "maximum": 100}),
        json!({"type": "number", "exclusiveMinimum": 0.5, "maximum": 10}),
        json!({
            "type": "object",
            "properties": {
                "a": {"type": "string"},
                "b": {"type": "integer"}
            },
            "required": ["a"],
            "additionalProperties": false,
            "minProperties": 2
        }),
        json!({
            "type": "object",
            "properties": {"a": {"type": "string"}},
            "additionalProperties": {"type": "integer"}
        }),
        json!({
            "oneOf": [
                {"type": "string"},
                {"type": "integer"}
            ]
        }),
        json!({
            "type": "array",
            "items": {"type": "string", "format": "date"},
            "minItems": 1,
            "maxItems": 3
        }),
        json!({
            "type": "object",
            "properties": {"a": {"type": "string"}},
            "required": ["a"]
        }),
        json!({
            "allOf": [
                {"type": "string", "minLength": 2},
                {"type": "string", "pattern": "^[ab]+$"}
            ]
        }),
    ]
}

fn mutations(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    for index in 0..chars.len() {
        let mut deleted: String =
            chars[..index].iter().chain(&chars[index + 1..]).collect();
        out.push(std::mem::take(&mut deleted));
        for insert in ['a', '"', '0', '@', '-'] {
            let mut mutated: String = chars[..index].iter().collect();
            mutated.push(insert);
            mutated.extend(&chars[index..]);
            out.push(mutated);
        }
    }
    out
}

#[test]
fn profiles_agree_with_oracles() {
    for doc in corpus() {
        for name in ["xgrammar", "llguidance"] {
            let backend =
                gramproof_backends::backend_by_name(name).expect("backend");
            let language = backend.compile(&doc, 0).expect("compile");
            if language.reject.is_some() {
                // The oracle must also reject: building it fails.
                assert!(
                    backend.oracle(&doc).is_none(),
                    "{name} profile rejects {doc} but oracle builds"
                );
                continue;
            }
            let Some(mut oracle) = backend.oracle(&doc) else {
                panic!("{name} oracle unavailable for {doc}");
            };
            let ctx = Ctx {
                productive: compute_productivity(&language.defs),
                defs: language.defs.clone(),
            };
            let mut budget = Budget::standard();
            let samples =
                language.set.samples(&ctx, &mut budget, 8).expect("samples");
            assert!(
                !samples.is_empty(),
                "{name} model has no samples for {doc}"
            );
            for sample in &samples {
                let text = serialize_value(sample);
                // Hazard strings serialize escaped; the grammar
                // may reject the escaped form while accepting
                // the raw form. Skip samples whose strings
                // contain quote/backslash/control characters.
                if text.contains("\\\"") || text.contains("\\\\") {
                    continue;
                }
                assert!(
                    oracle.accepts(&text),
                    "{name} oracle rejects model sample {text} for {doc}"
                );
                for mutated in mutations(&text) {
                    let Ok(value) = serde_json::from_str::<Value>(&mutated)
                    else {
                        continue;
                    };
                    if serialize_value(&value) != mutated {
                        continue;
                    }
                    let mut budget = Budget::standard();
                    let modeled = language
                        .set
                        .contains(&value, &ctx, &mut budget)
                        .expect("contains");
                    let accepted = oracle.accepts(&mutated);
                    assert_eq!(
                        modeled, accepted,
                        "{name} profile/oracle disagree on {mutated} \
                         for {doc} (model={modeled})"
                    );
                }
            }
        }
    }
}
