//! Checks the order-code schema against XGrammar and prints
//! the verdict with its witness.
//!
//! The schema requires order codes of at least three
//! characters matching `^[A-Z0-9-]+$`. XGrammar drops the
//! length bound beside the pattern, so the check reports
//! UNSOUND with the minimal witness `{"order_code":"-"}`.

use gramproof_core::{check, CheckOptions};
use serde_json::json;

fn main() {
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
    let backend = gramproof_backends::backend_by_name("xgrammar")
        .expect("xgrammar backend");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    print!("{}", report.to_text());
    assert_eq!(report.verdict, gramproof_core::Verdict::Unsound);
}
