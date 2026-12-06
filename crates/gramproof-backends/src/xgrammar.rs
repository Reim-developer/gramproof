//! `XGrammar` backend: quirk profile plus grammar oracle.

use gramproof_core::backend::{Backend, BackendLanguage, Oracle};
use gramproof_core::policy::{AllOfEffect, OneOfEffect};
use gramproof_core::schema::{compile_schema, CompileError};
use serde_json::Value;

use crate::profile::{
    NumericBounds, PatternMode, Profile, PropCountMode, UnknownFormat,
    XGRAMMAR_FORMATS,
};

/// The `XGrammar` 0.7.0 profile.
pub const PROFILE: Profile = Profile {
    format_regexes: XGRAMMAR_FORMATS,
    unknown_format: UnknownFormat::Drop,
    pattern_mode: PatternMode::XgrammarFsm,
    lengths_exclude_escapes: true,
    lengths_dropped_with_format: true,
    pattern_dropped_with_format: true,
    format_dropped_with_pattern: false,
    additional_default: true,
    sibling_dropped: true,
    all_of: AllOfEffect::AnyWhenMultiple,
    one_of: OneOfEffect::Union,
    prop_count: PropCountMode::Enforce,
    numeric_bounds: NumericBounds::All,
    sig_cap: None,
    integer_digit_cap: None,
    prefix_items: true,
    nested_refs: true,
    combinator_mix: true,
};

/// The `XGrammar` backend.
#[derive(Debug, Default)]
pub struct XgrammarBackend;

impl Backend for XgrammarBackend {
    fn name(&self) -> &'static str {
        "xgrammar"
    }

    fn version(&self) -> &'static str {
        "0.7.0"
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

    fn oracle(&self, doc: &Value) -> Option<Box<dyn Oracle>> {
        #[cfg(feature = "xgrammar-oracle")]
        {
            let doc = doc.clone();
            crate::build_with_timeout(move || {
                oracle_impl::XgrammarOracle::new(&doc)
            })
            .and_then(Result::ok)
            .map(|oracle| Box::new(oracle) as Box<dyn Oracle>)
        }
        #[cfg(not(feature = "xgrammar-oracle"))]
        {
            let _ = doc;
            None
        }
    }
}

#[cfg(feature = "xgrammar-oracle")]
mod oracle_impl {
    use gramproof_core::Oracle;
    use serde_json::Value;

    /// Membership oracle over `XGrammar`'s compiled grammar with a
    /// byte-level tokenizer, so acceptance is a property of the
    /// output text alone.
    pub struct XgrammarOracle {
        compiled: xgrammar::CompiledGrammar,
    }

    impl XgrammarOracle {
        pub fn new(doc: &Value) -> Result<Self, String> {
            let info = xgrammar::TokenizerInfo::from_backend_str(
                &byte_tokenizer_json(),
                Some(257),
                vec![256],
            )
            .map_err(|error| format!("tokenizer: {error:?}"))?;
            let grammar = xgrammar::Grammar::from_json_schema(
                &doc.to_string(),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .map_err(|error| format!("grammar: {error:?}"))?;
            let grammar_compiler = xgrammar::GrammarCompiler::new(&info);
            let compiled = grammar_compiler
                .compile_grammar(&grammar)
                .map_err(|error| format!("compile: {error:?}"))?;
            Ok(Self { compiled })
        }
    }

    impl Oracle for XgrammarOracle {
        fn accepts(&mut self, text: &str) -> bool {
            let mut matcher = xgrammar::GrammarMatcher::new(&self.compiled);
            matcher.accept_string(text, None) && matcher.is_completed()
        }
    }

    /// A minimal GPT-2 byte-level tokenizer description: every
    /// byte is its own token, plus one special EOS token.
    fn byte_tokenizer_json() -> String {
        let mut byte_to_char: Vec<char> = vec!['\0'; 256];
        let mut mapped = 0u32;
        for byte in 0u32..256 {
            let printable = (33..=126).contains(&byte)
                || (161..=172).contains(&byte)
                || (174..=255).contains(&byte);
            if printable {
                byte_to_char[byte as usize] =
                    char::from_u32(byte).expect("printable byte");
            } else {
                byte_to_char[byte as usize] =
                    char::from_u32(256 + mapped).expect("mapped byte");
                mapped += 1;
            }
        }
        let mut vocab = serde_json::Map::new();
        for (index, c) in byte_to_char.iter().enumerate() {
            vocab.insert(c.to_string(), serde_json::json!(index));
        }
        serde_json::json!({
            "version": "1.0",
            "truncation": null,
            "padding": null,
            "added_tokens": [{
                "id": 256, "content": "<|endoftext|>",
                "single_word": false, "lstrip": false,
                "rstrip": false, "normalized": false,
                "special": true
            }],
            "normalizer": null,
            "pre_tokenizer": {"type": "ByteLevel",
                              "add_prefix_space": false,
                              "trim_offsets": true,
                              "use_regex": false},
            "post_processor": null,
            "decoder": {"type": "ByteLevel",
                        "add_prefix_space": false,
                        "trim_offsets": true,
                        "use_regex": false},
            "model": {"type": "BPE", "dropout": null,
                      "unk_token": null,
                      "continuing_subword_prefix": null,
                      "end_of_word_suffix": null,
                      "fuse_unk": false, "byte_fallback": false,
                      "vocab": vocab, "merges": []}
        })
        .to_string()
    }
}
