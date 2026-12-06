//! llguidance backend: quirk profile plus parser oracle.

use gramproof_core::backend::{Backend, BackendLanguage, Oracle};
use gramproof_core::policy::{AllOfEffect, OneOfEffect};
use gramproof_core::schema::{compile_schema, CompileError};
use serde_json::Value;

use crate::profile::{
    NumericBounds, PatternMode, Profile, PropCountMode, UnknownFormat,
    LLGUIDANCE_FORMATS,
};

/// The llguidance 1.9.1 profile.
pub const PROFILE: Profile = Profile {
    format_regexes: LLGUIDANCE_FORMATS,
    unknown_format: UnknownFormat::Reject,
    pattern_mode: PatternMode::Exact,
    lengths_exclude_escapes: false,
    lengths_dropped_with_format: false,
    pattern_dropped_with_format: false,
    format_dropped_with_pattern: false,
    additional_default: true,
    sibling_dropped: false,
    all_of: AllOfEffect::Intersect,
    one_of: OneOfEffect::DisjointUnionOrReject,
    prop_count: PropCountMode::LlguidanceRule,
    numeric_bounds: NumericBounds::All,
    sig_cap: None,
    integer_digit_cap: None,
    prefix_items: true,
    nested_refs: true,
    combinator_mix: true,
};

/// The llguidance backend.
#[derive(Debug, Default)]
pub struct LlguidanceBackend;

impl Backend for LlguidanceBackend {
    fn name(&self) -> &'static str {
        "llguidance"
    }

    fn version(&self) -> &'static str {
        "1.9.1"
    }

    fn compile(
        &self,
        doc: &Value,
        id_base: u32,
    ) -> Result<BackendLanguage, String> {
        let compiled = match compile_schema(doc, &PROFILE, id_base) {
            Ok(compiled) => compiled,
            Err(CompileError::Reject(reason)) => {
                return Ok(BackendLanguage {
                    set: gramproof_core::ValueSet::Empty,
                    defs: Vec::new(),
                    hazards: Vec::new(),
                    reject: Some(reason),
                });
            }
            Err(CompileError::Inconclusive(reason)) => {
                return Err(reason);
            }
        };
        // Ground-truth reject detection: llguidance rejects some
        // schemas the profile cannot predict exactly (oneOf
        // disjointness verification, pattern support). Building
        // the real parser surfaces those rejections.
        #[cfg(feature = "llguidance-oracle")]
        {
            let doc_owned = doc.clone();
            match crate::build_with_timeout(move || {
                oracle_impl::build_parser(&doc_owned)
            }) {
                Some(Ok(())) => {}
                Some(Err(reason)) => {
                    return Ok(BackendLanguage {
                        set: gramproof_core::ValueSet::Empty,
                        defs: Vec::new(),
                        hazards: Vec::new(),
                        reject: Some(reason),
                    });
                }
                None => {
                    return Err("llguidance parser construction exceeded \
                         the time budget"
                        .into());
                }
            }
        }
        Ok(BackendLanguage {
            set: compiled.set,
            defs: compiled.defs,
            hazards: compiled.hazards,
            reject: None,
        })
    }

    fn oracle(&self, doc: &Value) -> Option<Box<dyn Oracle>> {
        #[cfg(feature = "llguidance-oracle")]
        {
            let doc = doc.clone();
            crate::build_with_timeout(move || {
                oracle_impl::LlguidanceOracle::new(&doc)
            })
            .and_then(Result::ok)
            .map(|oracle| Box::new(oracle) as Box<dyn Oracle>)
        }
        #[cfg(not(feature = "llguidance-oracle"))]
        {
            let _ = doc;
            None
        }
    }
}

#[cfg(feature = "llguidance-oracle")]
mod oracle_impl {
    use gramproof_core::Oracle;
    use llguidance::toktrie::{ApproximateTokEnv, TokEnv};
    use serde_json::Value;

    /// Builds a llguidance parser for the schema; the error
    /// string is the backend's rejection reason.
    pub fn build_parser(doc: &Value) -> Result<(), String> {
        let tok_env: TokEnv = ApproximateTokEnv::single_byte_env();
        let factory = llguidance::ParserFactory::new_simple(&tok_env)
            .map_err(|error| format!("factory: {error}"))?;
        let grammar =
            llguidance::api::TopLevelGrammar::from_json_schema(doc.clone());
        factory
            .create_parser(grammar)
            .map(|_| ())
            .map_err(|error| format!("{error}"))
    }

    /// Membership oracle over a byte-level llguidance parser.
    pub struct LlguidanceOracle {
        doc: Value,
        tok_env: TokEnv,
        factory: llguidance::ParserFactory,
    }

    impl LlguidanceOracle {
        pub fn new(doc: &Value) -> Result<Self, String> {
            let tok_env: TokEnv = ApproximateTokEnv::single_byte_env();
            let factory = llguidance::ParserFactory::new_simple(&tok_env)
                .map_err(|error| format!("factory: {error}"))?;
            let grammar =
                llguidance::api::TopLevelGrammar::from_json_schema(doc.clone());
            factory
                .create_parser(grammar)
                .map_err(|error| format!("{error}"))?;
            Ok(Self {
                doc: doc.clone(),
                tok_env,
                factory,
            })
        }
    }

    impl Oracle for LlguidanceOracle {
        fn accepts(&mut self, text: &str) -> bool {
            let grammar = llguidance::api::TopLevelGrammar::from_json_schema(
                self.doc.clone(),
            );
            let Ok(mut parser) = self.factory.create_parser(grammar) else {
                return false;
            };
            parser.start_without_prompt();
            let mut matcher = llguidance::Matcher::new(Ok(parser));
            let tokens: Vec<u32> = text.bytes().map(u32::from).collect();
            match matcher.try_consume_tokens(&tokens) {
                Ok(consumed) if consumed == tokens.len() => {}
                _ => return false,
            }
            match matcher.compute_mask_or_eos() {
                Ok(mask) => mask.is_allowed(self.tok_env.eos_token()),
                Err(_) => false,
            }
        }
    }
}
