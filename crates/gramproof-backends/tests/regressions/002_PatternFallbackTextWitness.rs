//! Regression 002: non-ASCII pattern fallback emits invalid
//! JSON text.
//!
//! Defect: XGrammar falls back to a CFG pattern encoding when
//! the pattern contains non-ASCII bytes; the fallback does not
//! exclude the quote character, so the decoder can emit text
//! such as `{"t": "a"b", ...}` that is not valid JSON
//! (xgrammar issue #1083).
//!
//! Teeth: removing the `RawStringBreakout` hazard from the
//! XGrammar pattern profile (treating the fallback language as
//! ordinary strings) makes this case fail: the checker then
//! reports INCOMPLETE or SOUND instead of UNSOUND with a text
//! witness.

use gramproof_core::{check, CheckOptions, DirectionOutcome, Verdict};
use serde_json::json;

#[test]
fn non_ascii_pattern_yields_text_witness() {
    let doc = json!({
        "type": "object",
        "properties": {
            "t": {"type": "string", "pattern": "^[é\"]+$"},
            "u": {"type": "integer"}
        },
        "required": ["t", "u"],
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
    // The witness is raw text the decoder can emit; it must not
    // parse as a schema-valid value.
    let parses_valid = serde_json::from_str::<serde_json::Value>(&witness.text)
        .map(|value| {
            gramproof_core::oracle::SchemaOracle::build(&doc)
                .map(|oracle| oracle.is_valid(&value))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    assert!(
        !parses_valid,
        "text witness {:?} must not be schema-valid JSON",
        witness.text
    );
}
