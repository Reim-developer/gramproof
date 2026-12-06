//! Regression 003: length bounds dropped beside a pattern.
//!
//! Defect: XGrammar ignores `minLength`/`maxLength` when a
//! `pattern` is present (xgrammar issue #749), so
//! `{"order_code": "A"}` is emittable although `minLength: 3`
//! forbids it.
//!
//! Teeth: setting `drop_lengths: false` in the XGrammar
//! pattern profile makes this case fail (the checker reports
//! SOUND).

use gramproof_core::{check, CheckOptions, DirectionOutcome, Verdict};
use serde_json::json;

#[test]
fn length_drop_beside_pattern_is_unsound() {
    let doc = json!({
        "type": "object",
        "properties": {
            "order_code": {
                "type": "string",
                "pattern": "^[A-Z0-9-]+$",
                "minLength": 3
            }
        },
        "required": ["order_code"],
        "additionalProperties": false
    });
    let backend =
        gramproof_backends::backend_by_name("xgrammar").expect("xgrammar");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    assert_eq!(report.verdict, Verdict::Unsound);
    let DirectionOutcome::Witness { witness } = &report.soundness else {
        panic!("expected a soundness witness");
    };
    assert!(witness.oracle_confirmed);
    assert!(witness.validator_confirmed);
    assert_eq!(witness.text, "{\"order_code\":\"-\"}");
}

#[test]
fn llguidance_enforces_the_same_schema() {
    let doc = json!({
        "type": "object",
        "properties": {
            "order_code": {
                "type": "string",
                "pattern": "^[A-Z0-9-]+$",
                "minLength": 3
            }
        },
        "required": ["order_code"],
        "additionalProperties": false
    });
    let backend =
        gramproof_backends::backend_by_name("llguidance").expect("llguidance");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    assert_eq!(report.verdict, Verdict::Sound);
}
