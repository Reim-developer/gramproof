//! GBNF (llama.cpp) backend: quirk profile only.
//!
//! llama.cpp exposes no Rust library for its JSON Schema to
//! GBNF converter, so GBNF verdicts rest on the profile alone
//! and are reported as such.

use gramproof_core::backend::{Backend, BackendLanguage, Oracle};
use gramproof_core::policy::{AllOfEffect, OneOfEffect};
use gramproof_core::schema::{compile_schema, CompileError};
use serde_json::Value;

use crate::profile::{
    NumericBounds, PatternMode, Profile, PropCountMode, UnknownFormat,
    GBNF_FORMATS,
};

/// The GBNF profile (llama.cpp converter).
pub const PROFILE: Profile = Profile {
    format_regexes: GBNF_FORMATS,
    unknown_format: UnknownFormat::Drop,
    pattern_mode: PatternMode::GbnfAnchored,
    lengths_exclude_escapes: false,
    lengths_dropped_with_format: true,
    pattern_dropped_with_format: false,
    format_dropped_with_pattern: true,
    additional_default: false,
    sibling_dropped: false,
    all_of: AllOfEffect::GbnfMerge,
    one_of: OneOfEffect::Union,
    prop_count: PropCountMode::Drop,
    numeric_bounds: NumericBounds::IntegerOnly,
    sig_cap: Some(32),
    integer_digit_cap: Some(16),
    prefix_items: false,
    nested_refs: false,
    combinator_mix: false,
};

/// The GBNF backend.
#[derive(Debug, Default)]
pub struct GbnfBackend;

impl Backend for GbnfBackend {
    fn name(&self) -> &'static str {
        "gbnf"
    }

    fn version(&self) -> &'static str {
        "llama.cpp"
    }

    fn compile(
        &self,
        doc: &Value,
        id_base: u32,
    ) -> Result<BackendLanguage, String> {
        match compile_schema(doc, &PROFILE, id_base) {
            Ok(compiled) => Ok(BackendLanguage {
                set: compiled.set,
                defs: compiled.defs,
                hazards: compiled.hazards,
                reject: None,
            }),
            Err(CompileError::Reject(reason)) => Ok(BackendLanguage {
                set: gramproof_core::ValueSet::Empty,
                defs: Vec::new(),
                hazards: Vec::new(),
                reject: Some(reason),
            }),
            Err(CompileError::Inconclusive(reason)) => Err(reason),
        }
    }

    fn oracle(&self, _doc: &Value) -> Option<Box<dyn Oracle>> {
        None
    }
}
