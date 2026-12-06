//! Regression 005: XGrammar `allOf` with multiple branches
//! widens to any value.
//!
//! Defect: `GenerateAllOf` returns the any-value grammar when
//! `allOf` has two or more branches (a warning is logged), so
//! no branch constraint is enforced.
//!
//! Teeth: setting `all_of: AllOfEffect::Intersect` in the
//! XGrammar profile makes this case fail (the checker reports
//! SOUND).

use gramproof_core::{check, CheckOptions, DirectionOutcome, Verdict};
use serde_json::json;

#[test]
fn xgrammar_multi_branch_all_of_is_unsound() {
    let doc = json!({
        "allOf": [
            {"type": "string", "minLength": 2},
            {"type": "string", "pattern": "^[ab]+$"}
        ]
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
}

#[test]
fn llguidance_intersects_all_of() {
    let doc = json!({
        "allOf": [
            {"type": "string", "minLength": 2},
            {"type": "string", "pattern": "^[ab]+$"}
        ]
    });
    let backend =
        gramproof_backends::backend_by_name("llguidance").expect("llguidance");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    assert_eq!(report.verdict, Verdict::Sound);
}
