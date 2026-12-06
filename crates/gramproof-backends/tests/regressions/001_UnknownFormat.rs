//! Regression 001: unknown and unsupported formats.
//!
//! Defect: XGrammar silently treats an unknown `format` as
//! unconstrained (xgrammar issue #967); llama.cpp GBNF skips
//! formats it does not implement. A checker that modeled either
//! backend as enforcing the format would wrongly report SOUND.
//!
//! Teeth: setting `unknown_format: UnknownFormat::Reject` in
//! the GBNF profile (or adding `email` to `GBNF_FORMATS`)
//! makes the GBNF case fail; modeling the schema-side unknown
//! format as enforced makes the XGrammar case fail.

use gramproof_core::{check, CheckOptions, Verdict};
use serde_json::json;

#[test]
fn unknown_format_is_never_sound() {
    let doc = json!({"type": "string", "format": "anything-goes"});
    for name in ["xgrammar", "gbnf"] {
        let backend =
            gramproof_backends::backend_by_name(name).expect("backend");
        let report = check(&doc, backend.as_ref(), &CheckOptions::default());
        assert_ne!(
            report.verdict,
            Verdict::Sound,
            "{name} must not report SOUND for an unknown format"
        );
        assert_eq!(
            report.verdict,
            Verdict::Inconclusive,
            "{name}: the schema side cannot model an unknown format"
        );
    }
}

#[test]
fn gbnf_dropped_email_format_is_unsound() {
    let doc = json!({
        "type": "object",
        "properties": {
            "e": {"type": "string", "format": "email"}
        },
        "required": ["e"],
        "additionalProperties": false
    });
    let backend = gramproof_backends::backend_by_name("gbnf").expect("gbnf");
    let report = check(&doc, backend.as_ref(), &CheckOptions::default());
    assert_eq!(report.verdict, Verdict::Unsound);
    let gramproof_core::DirectionOutcome::Witness { witness } =
        &report.soundness
    else {
        panic!("expected a soundness witness");
    };
    assert!(witness.validator_confirmed);
    let value = witness.value.as_ref().expect("value witness");
    let email = value["e"].as_str().expect("string property");
    assert!(
        !email.contains('@'),
        "witness email {email:?} should violate the format"
    );
}
