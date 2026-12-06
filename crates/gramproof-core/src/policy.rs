//! Compilation policies: how a schema becomes a value set.
//!
//! The schema compiler is parameterized by a [`CompilePolicy`].
//! [`SchemaPolicy`] implements JSON Schema semantics directly.
//! Backend policies (in `gramproof-backends`) model how a decoder
//! compiles the same schema, including its documented deviations.
//! Compiling one schema under both policies yields the two value
//! sets whose inclusion the checker decides.

use crate::dfa::Dfa;
use crate::formats;
use crate::regex::CompiledPattern;
use crate::valueset::StrSet;

/// How a policy treats a `format` assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatEffect {
    /// Enforce the format with the policy's format language.
    Assert,
    /// Ignore the format (any string passes).
    Drop,
    /// Reject the schema at compile time.
    Reject(String),
    /// The format has no exact model; fail closed.
    Unknown,
}

/// How a policy treats a `pattern` assertion.
#[derive(Debug, Clone)]
pub struct PatternEffect {
    /// The set of string values the backend can emit for this
    /// pattern, at the value level.
    pub strings: StrSet,
    /// True when the presence of this pattern makes the backend
    /// drop `minLength`/`maxLength`.
    pub drop_lengths: bool,
    /// Text-level hazard created by this pattern, if any.
    pub hazard: Option<HazardKind>,
}

/// A text-level hazard: the backend's text language may contain
/// outputs that are not the JSON serialization of any value in
/// its value language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HazardKind {
    /// Pattern matches can contain a raw `"` (or backslash or
    /// control character) that breaks JSON string framing. The
    /// checker searches for a confirming text witness.
    RawStringBreakout,
    /// A breakout may exist but cannot be confirmed without an
    /// oracle. The checker reports INCONCLUSIVE.
    Unverifiable,
}

/// How a policy treats `minProperties`/`maxProperties`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropCountEffect {
    /// Enforce the bounds.
    Enforce,
    /// Ignore the bounds.
    Drop,
    /// Reject the schema at compile time.
    Reject,
}

/// How a policy treats `oneOf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OneOfEffect {
    /// Exactly-one semantics.
    Exact,
    /// Compiled as `anyOf` (union). Exact when branches are
    /// disjoint; a widening otherwise.
    Union,
    /// Compiled as `anyOf` when branches are provably disjoint;
    /// the schema is rejected otherwise.
    DisjointUnionOrReject,
}

/// How a policy treats `allOf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllOfEffect {
    /// Intersection of all branches.
    Intersect,
    /// A single branch is used as-is; multiple branches widen
    /// to any value.
    AnyWhenMultiple,
    /// GBNF merge semantics (see
    /// `valueset::gbnf_all_of_merge`).
    GbnfMerge,
}

/// A schema compilation policy.
pub trait CompilePolicy {
    /// How `format: name` is treated.
    fn format_effect(&self, name: &str) -> FormatEffect;

    /// The DFA of strings satisfying `format: name` under this
    /// policy. Called only when [`Self::format_effect`] returns
    /// [`FormatEffect::Assert`].
    fn format_dfa(&self, name: &str) -> Option<Dfa>;

    /// True when asserting a format makes the backend drop
    /// `minLength`/`maxLength`.
    fn lengths_dropped_with_format(&self) -> bool {
        false
    }

    /// True when enforced length bounds make the backend
    /// unable to emit strings containing characters that need
    /// JSON escapes (quote, backslash, controls).
    fn lengths_exclude_escapes(&self) -> bool {
        false
    }

    /// How a compiled pattern is treated.
    ///
    /// # Errors
    /// Returns a rejection reason when the backend refuses the
    /// pattern at compile time.
    fn pattern_effect(
        &self,
        pattern: &str,
        compiled: &CompiledPattern,
    ) -> Result<PatternEffect, String>;

    /// True when absent `additionalProperties` allows extra
    /// properties (JSON Schema default).
    fn additional_properties_default(&self) -> bool {
        true
    }

    /// True when keywords beside `$ref`, `const`, `enum`, or a
    /// combinator are dropped instead of intersected.
    fn sibling_keywords_dropped(&self) -> bool {
        false
    }

    /// True when asserting a format makes the backend drop
    /// `pattern`.
    fn pattern_dropped_with_format(&self) -> bool {
        false
    }

    /// True when a `pattern` makes the backend drop `format`.
    fn format_dropped_with_pattern(&self) -> bool {
        false
    }

    /// How `oneOf` is treated.
    fn one_of_effect(&self) -> OneOfEffect {
        OneOfEffect::Exact
    }

    /// How `allOf` is treated.
    fn all_of_effect(&self) -> AllOfEffect {
        AllOfEffect::Intersect
    }

    /// How `minProperties`/`maxProperties` are treated.
    /// `num_required` counts required properties (declared or
    /// not); `num_optional` counts declared properties that are
    /// not required; `additional_unsat` is true when additional
    /// properties are forbidden.
    fn prop_count_effect(
        &self,
        min_props: u64,
        max_props: Option<u64>,
        num_required: usize,
        num_optional: usize,
        additional_unsat: bool,
    ) -> PropCountEffect {
        let _ = (
            min_props,
            max_props,
            num_required,
            num_optional,
            additional_unsat,
        );
        PropCountEffect::Enforce
    }

    /// True when numeric bounds are enforced for the given kind
    /// (`integer` true for `type: integer` schemas).
    fn numeric_bounds_enforced(&self, integer: bool) -> bool {
        let _ = integer;
        true
    }

    /// A cap on significant decimal digits the backend's number
    /// grammar can emit, if any.
    fn number_sig_cap(&self) -> Option<u32> {
        None
    }

    /// A cap on the digit count of integers the backend's
    /// integer grammar can emit, if any. Applies to schemas
    /// declaring `type: integer`.
    fn integer_digit_cap(&self) -> Option<u32> {
        None
    }

    /// True when `prefixItems` is supported.
    fn prefix_items_supported(&self) -> bool {
        true
    }

    /// True when a `$ref` at the given nesting depth (0 = top
    /// level) is supported.
    fn ref_supported(&self, depth: u32) -> bool {
        let _ = depth;
        true
    }

    /// True when `properties` may coexist with `anyOf`/`oneOf`
    /// in one schema node.
    fn combinator_mix_supported(&self) -> bool {
        true
    }
}

/// The JSON Schema semantics policy.
#[derive(Debug, Default)]
pub struct SchemaPolicy;

impl CompilePolicy for SchemaPolicy {
    fn format_effect(&self, name: &str) -> FormatEffect {
        if formats::KNOWN_FORMATS.contains(&name) {
            FormatEffect::Assert
        } else {
            FormatEffect::Unknown
        }
    }

    fn format_dfa(&self, name: &str) -> Option<Dfa> {
        formats::format_dfa(name).ok().flatten()
    }

    fn pattern_effect(
        &self,
        _pattern: &str,
        compiled: &CompiledPattern,
    ) -> Result<PatternEffect, String> {
        Ok(PatternEffect {
            strings: StrSet::from_dfa(compiled.dfa.clone()),
            drop_lengths: false,
            hazard: None,
        })
    }
}
