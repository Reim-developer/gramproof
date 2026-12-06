//! Compares one schema across all three backends.
//!
//! The email schema is enforced differently by each backend:
//! XGrammar and llguidance assert approximate email regexes
//! (both admit labels longer than 63 characters), while GBNF
//! drops the format entirely. The example prints one verdict
//! line per backend.

use gramproof_core::{check, CheckOptions};
use serde_json::json;

fn main() {
    let doc = json!({
        "type": "object",
        "properties": {
            "contact": {"type": "string", "format": "email"}
        },
        "required": ["contact"],
        "additionalProperties": false
    });
    for name in gramproof_backends::backend_names() {
        let backend =
            gramproof_backends::backend_by_name(name).expect("backend");
        let report = check(&doc, backend.as_ref(), &CheckOptions::default());
        println!("{name}: {:?}", report.verdict);
    }
}
