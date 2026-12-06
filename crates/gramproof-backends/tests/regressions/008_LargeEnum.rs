//! Regression 008: large enumerations complete quickly.
//!
//! Defect: enumeration complements folded one singleton
//! complement per value through full intersections, and
//! string-set construction alternated one literal NFA per
//! value, both quadratic in the enumeration size.
//!
//! Teeth: restoring the per-value complement fold in
//! `ValueSet::complement` makes this case time out.

use gramproof_core::{check, CheckOptions, Verdict};
use serde_json::{json, Value};

#[test]
fn large_enum_completes() {
    let values: Vec<Value> = (0..5000)
        .map(|i| Value::String(format!("value-{i}")))
        .collect();
    let doc = json!({"enum": values});
    let backend = gramproof_backends::backend_by_name("gbnf").expect("gbnf");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    assert_eq!(report.verdict, Verdict::Sound);
}
