//! Regression 007: recursive `$ref` schemas must not overflow
//! the stack.
//!
//! Defect: witness search unfolded `NegRef` complements of a
//! recursive definition without a depth bound, recursing
//! until the process aborted with a stack overflow.
//!
//! Teeth: removing the `MAX_WITNESS_DEPTH` checks in witness
//! search makes this case crash the test process.

use gramproof_core::{check, CheckOptions, Verdict};
use serde_json::json;

#[test]
fn recursive_ref_schema_is_decided_without_crash() {
    let doc = json!({
        "$defs": {
            "node": {
                "type": "object",
                "properties": {
                    "next": {"$ref": "#/$defs/node"},
                    "v": {"type": "integer"}
                },
                "required": ["v"],
                "additionalProperties": false
            }
        },
        "$ref": "#/$defs/node"
    });
    for name in ["xgrammar", "llguidance", "gbnf"] {
        let backend =
            gramproof_backends::backend_by_name(name).expect("backend");
        let report = check(&doc, backend.as_ref(), &CheckOptions::default());
        // Any verdict is acceptable here; the regression is
        // that check() returns at all.
        assert!(matches!(
            report.verdict,
            Verdict::Sound
                | Verdict::Unsound
                | Verdict::Incomplete
                | Verdict::Inconclusive
        ));
    }
}
