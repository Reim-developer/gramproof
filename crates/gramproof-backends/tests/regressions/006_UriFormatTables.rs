//! Regression 006: backend URI format regexes were swapped
//! between the XGrammar and llguidance tables during
//! transcription, and the llguidance entry accepted any
//! bracketed host.
//!
//! Defect: the XGrammar table carried llguidance's URI regex
//! and the llguidance table carried a malformed host
//! alternative (`\[(?:[^\]])*\]`), so URI verdicts rested on
//! the wrong languages.
//!
//! Teeth: restoring either wrong regex makes the
//! profile/oracle differential below fail on the bracketed
//! host and scheme cases.

use gramproof_core::policy::CompilePolicy;
use gramproof_core::{check, CheckOptions, Verdict};
use serde_json::json;

#[test]
fn uri_format_tables_compile_and_differ() {
    for profile in [
        &gramproof_backends::xgrammar::PROFILE,
        &gramproof_backends::llguidance::PROFILE,
        &gramproof_backends::gbnf::PROFILE,
    ] {
        for (name, _) in profile.format_regexes {
            assert!(
                profile.format_dfa(name).is_some(),
                "format regex for {name} does not compile"
            );
        }
    }
    let xgrammar_uri = gramproof_backends::xgrammar::PROFILE
        .format_dfa("uri")
        .expect("xgrammar uri");
    let llguidance_uri = gramproof_backends::llguidance::PROFILE
        .format_dfa("uri")
        .expect("llguidance uri");
    // XGrammar's scheme class excludes digits; llguidance's
    // allows them. XGrammar's host has no IP-literal form;
    // llguidance's does.
    assert!(!xgrammar_uri.accepts("a1:b"));
    assert!(llguidance_uri.accepts("a1:b"));
    assert!(!xgrammar_uri.accepts("http://[::1]/x"));
    assert!(llguidance_uri.accepts("http://[::1]/x"));
    // The malformed alternative accepted any bracket content.
    assert!(!llguidance_uri.accepts("http://[not-an-ip]/x"));
}

#[test]
fn uri_schema_verdicts_use_correct_tables() {
    let doc = json!({"type": "string", "format": "uri"});
    for name in ["xgrammar", "llguidance"] {
        let backend =
            gramproof_backends::backend_by_name(name).expect("backend");
        let report = check(&doc, backend.as_ref(), &CheckOptions::default());
        // Both backends accept fragments in "uri", which the
        // schema model also accepts; verdicts must be decided
        // (not INCONCLUSIVE from a missing format model).
        assert_ne!(
            report.verdict,
            Verdict::Inconclusive,
            "{name} uri verdict should be decided"
        );
    }
}
