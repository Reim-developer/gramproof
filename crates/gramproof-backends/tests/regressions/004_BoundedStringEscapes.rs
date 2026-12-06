//! Regression 004: bounded strings cannot contain escapes
//! under XGrammar.
//!
//! Defect: when `minLength`/`maxLength` are enforced,
//! XGrammar's bounded-string rule excludes escape sequences,
//! so a schema-valid string containing a quote (for example
//! `["\""]` under `maxLength: 2` items) cannot be emitted.
//! The checker must report INCOMPLETE with such a witness
//! rather than SOUND.
//!
//! Teeth: setting `lengths_exclude_escapes: false` in the
//! XGrammar profile makes this case fail (the checker reports
//! SOUND, contradicting the grammar oracle).

use gramproof_core::{check, CheckOptions, DirectionOutcome, Verdict};
use serde_json::json;

#[test]
fn bounded_string_escape_exclusion_is_incomplete() {
    let doc = json!({
        "type": "array",
        "items": {"type": "string", "maxLength": 2},
        "minItems": 1,
        "maxItems": 2
    });
    let backend =
        gramproof_backends::backend_by_name("xgrammar").expect("xgrammar");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    assert_eq!(report.verdict, Verdict::Incomplete);
    let DirectionOutcome::Witness { witness } = &report.completeness else {
        panic!("expected a completeness witness");
    };
    assert!(witness.oracle_confirmed);
    assert!(witness.validator_confirmed);
    let value = witness.value.as_ref().expect("value witness");
    let items = value.as_array().expect("array witness");
    assert!(
        items.iter().any(|item| {
            item.as_str().is_some_and(|text| {
                text.chars()
                    .any(|c| c == '"' || c == '\\' || c.is_control())
            })
        }),
        "witness {value} should contain an escape-needing character"
    );
}
