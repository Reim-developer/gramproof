//! Compiles a schema to its value set and prints a member.
//!
//! Shows the core automaton API without a backend: schema
//! compilation, witness construction, and membership testing.

use gramproof_core::compile_schema;
use gramproof_core::policy::SchemaPolicy;
use gramproof_core::valueset::{compute_productivity, Budget, Ctx};
use serde_json::json;

fn main() {
    let doc = json!({
        "type": "object",
        "properties": {
            "name": {"type": "string", "pattern": "^[A-Z][a-z]+$"},
            "age": {"type": "integer", "minimum": 0, "maximum": 150}
        },
        "required": ["name", "age"],
        "additionalProperties": false
    });
    let compiled =
        compile_schema(&doc, &SchemaPolicy, 0).expect("schema compiles");
    let ctx = Ctx {
        productive: compute_productivity(&compiled.defs),
        defs: compiled.defs.clone(),
    };
    let mut budget = Budget::standard();
    let witness = compiled
        .set
        .witness(&ctx, &mut budget)
        .expect("witness search")
        .expect("schema is satisfiable");
    println!("witness: {witness}");
    let mut budget = Budget::standard();
    assert!(compiled
        .set
        .contains(&witness, &ctx, &mut budget)
        .expect("membership"));
    let invalid = json!({"name": "alice", "age": 30});
    let mut budget = Budget::standard();
    assert!(!compiled
        .set
        .contains(&invalid, &ctx, &mut budget)
        .expect("membership"));
    println!("membership checks passed");
}
