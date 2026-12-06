//! Regression 009: many-branch `oneOf` completes quickly.
//!
//! Defect: exact `oneOf` complemented every pairwise branch
//! intersection, and witness search distributed union members
//! without kind-conflict pruning, making 50 disjoint branches
//! effectively non-terminating.
//!
//! Teeth: removing the provably-empty intersection skip in
//! `compile_one_of` (or the kind-conflict prune in witness
//! search) makes this case time out.

use gramproof_core::{check, CheckOptions, Verdict};
use serde_json::{json, Value};

#[test]
fn many_branch_one_of_completes() {
    let branches: Vec<Value> = (0..50)
        .map(|i| json!({"type": "string", "pattern": format!("^a{i}$")}))
        .collect();
    let doc = json!({"oneOf": branches});
    let backend =
        gramproof_backends::backend_by_name("xgrammar").expect("xgrammar");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    assert_eq!(report.verdict, Verdict::Sound);
}
