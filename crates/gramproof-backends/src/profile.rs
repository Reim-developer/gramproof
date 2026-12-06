//! Backend quirk profiles as compilation policies.
//!
//! A [`Profile`] is data: format regex tables transcribed from
//! backend sources plus policy switches for each documented
//! deviation (see [`crate::quirks`]). Format regexes compile
//! through the gramproof regex compiler, so the modeled format
//! language is exactly the backend's regex language.

use gramproof_core::dfa::Dfa;
use gramproof_core::policy::{
    AllOfEffect, CompilePolicy, FormatEffect, HazardKind, OneOfEffect,
    PatternEffect, PropCountEffect,
};
use gramproof_core::regex::{
    compile_pattern, compile_pattern_mode, CompiledPattern, DotMode,
};
use gramproof_core::valueset::StrSet;

/// How unknown formats are treated.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnknownFormat {
    /// Silently unconstrained.
    Drop,
    /// Compile error.
    Reject,
}

/// How patterns are compiled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PatternMode {
    /// The pattern language is enforced exactly.
    Exact,
    /// `XGrammar` FSM/CFG behavior (quirks
    /// `xgrammar-pattern-fallback`,
    /// `xgrammar-pattern-exclusion`).
    XgrammarFsm,
    /// GBNF anchored-pattern behavior (quirk
    /// `gbnf-pattern-anchoring`).
    GbnfAnchored,
}

/// How numeric bounds are enforced.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NumericBounds {
    /// Enforced for numbers and integers.
    All,
    /// Enforced only for `type: integer`.
    IntegerOnly,
}

/// How property-count bounds are treated.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PropCountMode {
    /// Always enforced.
    Enforce,
    /// Always ignored.
    Drop,
    /// llguidance rule (quirk `llguidance-prop-count`).
    LlguidanceRule,
}

/// A backend quirk profile.
///
/// The boolean fields are independent policy switches
/// transcribed from backend behavior; they do not form a
/// state machine.
#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub struct Profile {
    /// Format regex table (name, regex), transcribed from the
    /// backend source.
    pub format_regexes: &'static [(&'static str, &'static str)],
    /// Unknown-format behavior.
    pub unknown_format: UnknownFormat,
    /// Pattern compilation mode.
    pub pattern_mode: PatternMode,
    /// Lengths dropped beside an asserted format.
    pub lengths_dropped_with_format: bool,
    /// Enforced lengths exclude escape-needing characters.
    pub lengths_exclude_escapes: bool,
    /// Pattern dropped beside an asserted format.
    pub pattern_dropped_with_format: bool,
    /// Format dropped beside a pattern.
    pub format_dropped_with_pattern: bool,
    /// Absent `additionalProperties` allows extra properties.
    pub additional_default: bool,
    /// Sibling keywords dropped beside dispatch keywords.
    pub sibling_dropped: bool,
    /// `oneOf` treatment.
    pub one_of: OneOfEffect,
    /// `allOf` treatment.
    pub all_of: AllOfEffect,
    /// Property-count treatment.
    pub prop_count: PropCountMode,
    /// Numeric-bound treatment.
    pub numeric_bounds: NumericBounds,
    /// Significant-digit cap for numbers.
    pub sig_cap: Option<u32>,
    /// Digit cap for integers.
    pub integer_digit_cap: Option<u32>,
    /// `prefixItems` support.
    pub prefix_items: bool,
    /// Nested `$ref` support (depth at least 1).
    pub nested_refs: bool,
    /// `properties` beside combinators support.
    pub combinator_mix: bool,
}

impl CompilePolicy for Profile {
    fn format_effect(&self, name: &str) -> FormatEffect {
        if self
            .format_regexes
            .iter()
            .any(|(format, _)| *format == name)
        {
            FormatEffect::Assert
        } else {
            match self.unknown_format {
                UnknownFormat::Drop => FormatEffect::Drop,
                UnknownFormat::Reject => {
                    FormatEffect::Reject(format!("unknown format {name:?}"))
                }
            }
        }
    }

    fn format_dfa(&self, name: &str) -> Option<Dfa> {
        let regex = self
            .format_regexes
            .iter()
            .find(|(format, _)| *format == name)
            .map(|(_, regex)| *regex)?;
        compile_pattern(regex).ok().map(|compiled| compiled.dfa)
    }

    fn lengths_dropped_with_format(&self) -> bool {
        self.lengths_dropped_with_format
    }

    fn lengths_exclude_escapes(&self) -> bool {
        self.lengths_exclude_escapes
    }

    fn pattern_dropped_with_format(&self) -> bool {
        self.pattern_dropped_with_format
    }

    fn format_dropped_with_pattern(&self) -> bool {
        self.format_dropped_with_pattern
    }

    fn pattern_effect(
        &self,
        pattern: &str,
        compiled: &CompiledPattern,
    ) -> Result<PatternEffect, String> {
        match self.pattern_mode {
            PatternMode::Exact => Ok(PatternEffect {
                strings: StrSet::from_dfa(compiled.dfa.clone()),
                drop_lengths: false,
                hazard: None,
            }),
            PatternMode::XgrammarFsm => xgrammar_pattern(compiled),
            PatternMode::GbnfAnchored => gbnf_pattern(pattern),
        }
    }

    fn additional_properties_default(&self) -> bool {
        self.additional_default
    }

    fn sibling_keywords_dropped(&self) -> bool {
        self.sibling_dropped
    }

    fn one_of_effect(&self) -> OneOfEffect {
        self.one_of
    }

    fn all_of_effect(&self) -> AllOfEffect {
        self.all_of
    }

    fn prop_count_effect(
        &self,
        min_props: u64,
        max_props: Option<u64>,
        num_required: usize,
        num_optional: usize,
        additional_unsat: bool,
    ) -> PropCountEffect {
        match self.prop_count {
            PropCountMode::Enforce => PropCountEffect::Enforce,
            PropCountMode::Drop => PropCountEffect::Drop,
            PropCountMode::LlguidanceRule => {
                let required = u64::try_from(num_required).unwrap_or(u64::MAX);
                let min_extra = min_props.saturating_sub(required);
                let max_extra =
                    max_props.map(|max| max.saturating_sub(required));
                if num_optional == 0 || (min_extra == 0 && max_extra.is_none())
                {
                    return PropCountEffect::Enforce;
                }
                let special_case = min_extra <= 1
                    && max_extra.unwrap_or(1) == 1
                    && additional_unsat;
                if special_case {
                    PropCountEffect::Enforce
                } else {
                    PropCountEffect::Reject
                }
            }
        }
    }

    fn numeric_bounds_enforced(&self, integer: bool) -> bool {
        match self.numeric_bounds {
            NumericBounds::All => true,
            NumericBounds::IntegerOnly => integer,
        }
    }

    fn number_sig_cap(&self) -> Option<u32> {
        self.sig_cap
    }

    fn integer_digit_cap(&self) -> Option<u32> {
        self.integer_digit_cap
    }

    fn prefix_items_supported(&self) -> bool {
        self.prefix_items
    }

    fn ref_supported(&self, depth: u32) -> bool {
        depth == 0 || self.nested_refs
    }

    fn combinator_mix_supported(&self) -> bool {
        self.combinator_mix
    }
}

fn xgrammar_pattern(
    compiled: &CompiledPattern,
) -> Result<PatternEffect, String> {
    let pattern_strings = StrSet::from_dfa(compiled.dfa.clone());
    if compiled.has_non_ascii {
        return Ok(PatternEffect {
            strings: pattern_strings,
            drop_lengths: true,
            hazard: Some(HazardKind::RawStringBreakout),
        });
    }
    let fsm_strings = pattern_strings
        .intersect(&StrSet::clean())
        .map_err(|error| error.to_string())?;
    if fsm_strings.is_empty() && !pattern_strings.is_empty() {
        // The exclusion empties the language: CFG fallback.
        return Ok(PatternEffect {
            strings: pattern_strings,
            drop_lengths: true,
            hazard: Some(HazardKind::RawStringBreakout),
        });
    }
    Ok(PatternEffect {
        strings: fsm_strings,
        drop_lengths: true,
        hazard: None,
    })
}

fn gbnf_pattern(pattern: &str) -> Result<PatternEffect, String> {
    let dropped = PatternEffect {
        strings: StrSet::any(),
        drop_lengths: true,
        hazard: None,
    };
    let chars: Vec<char> = pattern.chars().collect();
    if chars.len() < 2 || chars[0] != '^' || chars[chars.len() - 1] != '$' {
        return Ok(dropped);
    }
    let inner: String = chars[1..chars.len() - 1].iter().collect();
    match scan_gbnf_pattern(&inner) {
        GbnfScan::Supported => {}
        GbnfScan::Unsupported => return Ok(dropped),
        GbnfScan::Invalid(reason) => return Err(reason),
    }
    let compiled = compile_pattern_mode(pattern, DotMode::LineTerminatorsOnly)
        .map_err(|error| error.to_string())?;
    let strings = StrSet::from_dfa(compiled.dfa);
    let hazard = if strings
        .witness_containing('"')
        .map_err(|error| error.to_string())?
        .is_some()
        || strings
            .witness_containing('\\')
            .map_err(|error| error.to_string())?
            .is_some()
    {
        Some(HazardKind::Unverifiable)
    } else {
        None
    };
    Ok(PatternEffect {
        strings,
        drop_lengths: true,
        hazard,
    })
}

enum GbnfScan {
    Supported,
    Unsupported,
    Invalid(String),
}

/// Mirrors the GBNF converter's pattern acceptance: escapes
/// `\xHH`, `\uHHHH`, `\UHHHHHHHH`, `\t \r \n \\ \" \[ \] \-`;
/// groups `(...)` and `(?:...)`; no inner anchors; curly
/// quantifiers must be numeric.
fn scan_gbnf_pattern(inner: &str) -> GbnfScan {
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0usize;
    let mut in_class = false;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let Some(next) = chars.get(i + 1) else {
                    return GbnfScan::Invalid(
                        "gbnf: trailing backslash in pattern".into(),
                    );
                };
                let hex = match next {
                    'x' => 2,
                    'u' => 4,
                    'U' => 8,
                    't' | 'r' | 'n' | '\\' | '"' | '[' | ']' | '-' => 0,
                    _ => return GbnfScan::Unsupported,
                };
                if hex > 0 {
                    let valid = (0..hex).all(|offset| {
                        chars
                            .get(i + 2 + offset)
                            .is_some_and(char::is_ascii_hexdigit)
                    });
                    if !valid {
                        return GbnfScan::Unsupported;
                    }
                    i += 2 + hex;
                } else {
                    i += 2;
                }
            }
            '[' if !in_class => {
                in_class = true;
                i += 1;
            }
            ']' if in_class => {
                in_class = false;
                i += 1;
            }
            '(' if !in_class => {
                if chars.get(i + 1) == Some(&'?')
                    && chars.get(i + 2) != Some(&':')
                {
                    return GbnfScan::Unsupported;
                }
                i += 1;
            }
            '^' | '$' if !in_class => return GbnfScan::Unsupported,
            '{' if !in_class => {
                // Must be {n}, {n,}, or {n,m} with digits.
                let mut j = i + 1;
                let mut digits = 0usize;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                    digits += 1;
                }
                if digits == 0 {
                    return GbnfScan::Invalid(
                        "gbnf: invalid curly quantifier".into(),
                    );
                }
                if j < chars.len() && chars[j] == ',' {
                    j += 1;
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                if j >= chars.len() || chars[j] != '}' {
                    return GbnfScan::Invalid(
                        "gbnf: invalid curly quantifier".into(),
                    );
                }
                i = j + 1;
            }
            _ => i += 1,
        }
    }
    GbnfScan::Supported
}

// ------------------------------------------------------------------
// Format regex tables (transcribed; see quirks.rs citations)
// ------------------------------------------------------------------

/// `XGrammar` built-in format regexes.
///
/// Raw-string variants from `JSONFormatToRegexPattern` in
/// `json_schema_converter.cc` (xgrammar 0.7.0).
/// `\U0010FFFF` is transcribed as `\u{10FFFF}` for the
/// gramproof regex compiler.
pub const XGRAMMAR_FORMATS: &[(&str, &str)] = &[
    (
        "email",
        r#"^(([\w!#$%&'*+/=?^`{|}~-]+(\.[\w!#$%&'*+/=?^`{|}~-]+)*)|"(\\[\x20-\x7E]|[\x20\x21\x23-\x5B\x5D-\x7E])*")@([A-Za-z0-9]([\-A-Za-z0-9]*[A-Za-z0-9])?)((\.[A-Za-z0-9][\-A-Za-z0-9]*[A-Za-z0-9])*)$"#,
    ),
    ("date", r"^(\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[1-2]\d|3[01]))$"),
    (
        "time",
        r"^([01]\d|2[0-3]):[0-5]\d:([0-5]\d|60)(\.\d+)?(Z|[+-]([01]\d|2[0-3]):[0-5]\d)$",
    ),
    (
        "date-time",
        r"^(\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[1-2]\d|3[01]))T([01]\d|2[0-3]):[0-5]\d:([0-5]\d|60)(\.\d+)?(Z|[+-]([01]\d|2[0-3]):[0-5]\d)$",
    ),
    (
        "duration",
        r"^P((\d+D|\d+M(\d+D)?|\d+Y(\d+M(\d+D)?)?)(T(\d+S|\d+M(\d+S)?|\d+H(\d+M(\d+S)?)?))?|T(\d+S|\d+M(\d+S)?|\d+H(\d+M(\d+S)?)?)|\d+W)$",
    ),
    (
        "ipv4",
        r"^((25[0-5]|2[0-4]\d|[0-1]?\d?\d)\.){3}(25[0-5]|2[0-4]\d|[0-1]?\d?\d)$",
    ),
    (
        "ipv6",
        r"^(([0-9a-fA-F]{1,4}:){7,7}[0-9a-fA-F]{1,4}|([0-9a-fA-F]{1,4}:){1,7}:|([0-9a-fA-F]{1,4}:){1,6}:[0-9a-fA-F]{1,4}|([0-9a-fA-F]{1,4}:){1,5}(:[0-9a-fA-F]{1,4}){1,2}|([0-9a-fA-F]{1,4}:){1,4}(:[0-9a-fA-F]{1,4}){1,3}|([0-9a-fA-F]{1,4}:){1,3}(:[0-9a-fA-F]{1,4}){1,4}|([0-9a-fA-F]{1,4}:){1,2}(:[0-9a-fA-F]{1,4}){1,5}|[0-9a-fA-F]{1,4}:((:[0-9a-fA-F]{1,4}){1,6})|:((:[0-9a-fA-F]{1,4}){1,7}|:)|::(ffff(:0{1,4}){0,1}:){0,1}((25[0-5]|(2[0-4]|1{0,1}[0-9]){0,1}[0-9])\.){3,3}(25[0-5]|(2[0-4]|1{0,1}[0-9]){0,1}[0-9])|([0-9a-fA-F]{1,4}:){1,4}:((25[0-5]|(2[0-4]|1{0,1}[0-9]){0,1}[0-9])\.){3,3}(25[0-5]|(2[0-4]|1{0,1}[0-9]){0,1}[0-9]))$",
    ),
    (
        "hostname",
        r"^([a-z0-9]([a-z0-9-]*[a-z0-9])?)(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$",
    ),
    (
        "uuid",
        r"^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$",
    ),
    (
        "uri",
        r"^[a-zA-Z][a-zA-Z+\.-]*:(//(([\w\.\~!$&'()*+,;=:-]|%[0-9A-Fa-f][0-9A-Fa-f])*@)?([\w\.\~!$&'()*+,;=-]|%[0-9A-Fa-f][0-9A-Fa-f])*(:\d*)?(/([\w\.\~!$&'()*+,;=:@-]|%[0-9A-Fa-f][0-9A-Fa-f])*)*|/?(([\w\.\~!$&'()*+,;=:@-]|%[0-9A-Fa-f][0-9A-Fa-f])+(/([\w\.\~!$&'()*+,;=:@-]|%[0-9A-Fa-f][0-9A-Fa-f])*)*)?)(\?([\w\.\~!$&'()*+,;=:@/\?-]|%[0-9A-Fa-f][0-9A-Fa-f])*)?(#([\w\.\~!$&'()*+,;=:@/\?-]|%[0-9A-Fa-f][0-9A-Fa-f])*)?$",
    ),
    (
        "uri-reference",
        r"^(//(([\w\.\~!$&'()*+,;=:-]|%[0-9A-Fa-f][0-9A-Fa-f])*@)?([\w\.\~!$&'()*+,;=-]|%[0-9A-Fa-f][0-9A-Fa-f])*(:\d*)?(/([\w\.\~!$&'()*+,;=:@-]|%[0-9A-Fa-f][0-9A-Fa-f])*)*|/(([\w\.\~!$&'()*+,;=:@-]|%[0-9A-Fa-f][0-9A-Fa-f])+(/([\w\.\~!$&'()*+,;=:@-]|%[0-9A-Fa-f][0-9A-Fa-f])*)*)?|([\w\.\~!$&'()*+,;=@-]|%[0-9A-Fa-f][0-9A-Fa-f])+(/([\w\.\~!$&'()*+,;=:@-]|%[0-9A-Fa-f][0-9A-Fa-f])*)*)?(\?([\w\.\~!$&'()*+,;=:@/\?-]|%[0-9A-Fa-f][0-9A-Fa-f])*)?(#([\w\.\~!$&'()*+,;=:@/\?-]|%[0-9A-Fa-f][0-9A-Fa-f])*)?$",
    ),
    (
        "uri-template",
        r"^(([\x21\x23-\x24\x26\x28-\x3B\x3D\x3F-\x5B\x5D\x5F\x61-\x7A\x7E]|%[0-9A-Fa-f][0-9A-Fa-f])|\{([+#\./;\?&=,!@|])?(\w|%[0-9A-Fa-f][0-9A-Fa-f])(\.?(\w|%[0-9A-Fa-f][0-9A-Fa-f]))*(:[1-9]\d?\d?\d?|\*)?(,(\w|%[0-9A-Fa-f][0-9A-Fa-f])(\.?(\w|%[0-9A-Fa-f][0-9A-Fa-f]))*(:[1-9]\d?\d?\d?|\*)?)*\})*$",
    ),
    (
        "json-pointer",
        r"^(/([\x00-\x2E]|[\x30-\x7D]|[\x7F-\u{10FFFF}]|~[01])*)*$",
    ),
    (
        "relative-json-pointer",
        r"^(0|[1-9][0-9]*)(#|(/([\x00-\x2E]|[\x30-\x7D]|[\x7F-\u{10FFFF}]|~[01])*)*)$",
    ),
];

/// llguidance format regexes from `src/json/formats.rs`
/// (llguidance 1.9.1), named groups rewritten to non-capturing
/// and anchored for full match.
pub const LLGUIDANCE_FORMATS: &[(&str, &str)] = &[
    (
        "date-time",
        r"^[0-9]{4}-(?:(?:0[13578]|1[02])-(?:0[1-9]|[12][0-9]|3[01])|(?:0[469]|11)-(?:0[1-9]|[12][0-9]|30)|(?:02)-(?:0[1-9]|1[0-9]|2[0-9]))[tT](?:[01][0-9]|2[0-3]):[0-5][0-9]:(?:[0-5][0-9]|60)(\.[0-9]+)?([zZ]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])$",
    ),
    (
        "time",
        r"^(?:[01][0-9]|2[0-3]):[0-5][0-9]:(?:[0-5][0-9]|60)(\.[0-9]+)?([zZ]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])$",
    ),
    (
        "date",
        r"^(?:(?:[0-9]{4}-(?:0[13578]|1[02])-(?:0[1-9]|[12][0-9]|3[01]))|(?:[0-9]{4}-(?:0[469]|11)-(?:0[1-9]|[12][0-9]|30))|(?:[0-9]{4}-02-(?:0[1-9]|1[0-9]|2[0-9])))$",
    ),
    (
        "duration",
        r"^P(?:(?:(?:[0-9]+Y(?:[0-9]+M(?:[0-9]+D)?)?)|(?:[0-9]+M(?:[0-9]+D)?)|(?:[0-9]+D))(?:T(?:(?:[0-9]+H(?:[0-9]+M(?:[0-9]+S)?)?)|(?:[0-9]+M(?:[0-9]+S)?)|(?:[0-9]+S)))?|(?:T(?:(?:[0-9]+H(?:[0-9]+M(?:[0-9]+S)?)?)|(?:[0-9]+M(?:[0-9]+S)?)|(?:[0-9]+S)))|(?:[0-9]+W))$",
    ),
    (
        "email",
        r"^([a-zA-Z0-9!#$%&'*+\-/=?\^_`{|}~]+(\.[a-zA-Z0-9!#$%&'*+\-/=?\^_`{|}~]+)*)@(([a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)(\.([a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?))*|\[((([0-9])|(([1-9])[0-9]|(25[0-5]|(2[0-4]|(1)[0-9])[0-9])))\.){3}(([0-9])|(([1-9])[0-9]|(25[0-5]|(2[0-4]|(1)[0-9])[0-9])))\])$",
    ),
    (
        "hostname",
        r"^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*$",
    ),
    (
        "ipv4",
        r"^((([0-9])|(([1-9])[0-9]|(25[0-5]|(2[0-4]|(1)[0-9])[0-9])))\.){3}(([0-9])|(([1-9])[0-9]|(25[0-5]|(2[0-4]|(1)[0-9])[0-9])))$",
    ),
    (
        "ipv6",
        r"^(?:(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}|(?:::(?:[0-9a-fA-F]{1,4}:){0,5}[0-9a-fA-F]{1,4}:[0-9a-fA-F]{1,4})|(?:(?:[0-9a-fA-F]{1,4})?::(?:[0-9a-fA-F]{1,4}:){0,4}[0-9a-fA-F]{1,4}:[0-9a-fA-F]{1,4})|(?:((?:[0-9a-fA-F]{1,4}:){0,1}[0-9a-fA-F]{1,4})?::(?:[0-9a-fA-F]{1,4}:){0,3}[0-9a-fA-F]{1,4}:[0-9a-fA-F]{1,4})|(?:((?:[0-9a-fA-F]{1,4}:){0,2}[0-9a-fA-F]{1,4})?::(?:[0-9a-fA-F]{1,4}:){0,2}[0-9a-fA-F]{1,4}:[0-9a-fA-F]{1,4})|(?:((?:[0-9a-fA-F]{1,4}:){0,3}[0-9a-fA-F]{1,4})?::[0-9a-fA-F]{1,4}:[0-9a-fA-F]{1,4}:[0-9a-fA-F]{1,4})|(?:((?:[0-9a-fA-F]{1,4}:){0,4}[0-9a-fA-F]{1,4})?::[0-9a-fA-F]{1,4}:[0-9a-fA-F]{1,4})|(?:((?:[0-9a-fA-F]{1,4}:){0,5}[0-9a-fA-F]{1,4})?::[0-9a-fA-F]{1,4})|(?:((?:[0-9a-fA-F]{1,4}:){0,6}[0-9a-fA-F]{1,4})?::))$",
    ),
    (
        "uuid",
        r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{2}[0-9a-fA-F]{2}-[0-9a-fA-F]{12}$",
    ),
    (
        "uri",
        r"^[a-zA-Z][a-zA-Z0-9+\-.]*:(?://(?:(?:[a-zA-Z0-9\-._~!$&'()*+,;=:]|%[0-9a-fA-F]{2})*@)?(?:\[(?:(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}|(?:[0-9a-fA-F]{1,4}:){1,7}:|(?:[0-9a-fA-F]{1,4}:){1,6}:[0-9a-fA-F]{1,4}|(?:[0-9a-fA-F]{1,4}:){1,5}(?::[0-9a-fA-F]{1,4}){1,2}|(?:[0-9a-fA-F]{1,4}:){1,4}(?::[0-9a-fA-F]{1,4}){1,3}|(?:[0-9a-fA-F]{1,4}:){1,3}(?::[0-9a-fA-F]{1,4}){1,4}|(?:[0-9a-fA-F]{1,4}:){1,2}(?::[0-9a-fA-F]{1,4}){1,5}|[0-9a-fA-F]{1,4}:(?::[0-9a-fA-F]{1,4}){1,6}|:(?::[0-9a-fA-F]{1,4}){1,7}|::|v[0-9a-fA-F]+\.[a-zA-Z0-9\-._~!$&'()*+,;=:]+)\]|(?:(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])\.){3}(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])|(?:[a-zA-Z0-9\-._~!$&'()*+,;=]|%[0-9a-fA-F]{2})*)(?::[0-9]*)?(?:/(?:[a-zA-Z0-9\-._~!$&'()*+,;=:@]|%[0-9a-fA-F]{2})*)*|/(?:(?:[a-zA-Z0-9\-._~!$&'()*+,;=:@]|%[0-9a-fA-F]{2})+(?:/(?:[a-zA-Z0-9\-._~!$&'()*+,;=:@]|%[0-9a-fA-F]{2})*)*)?|(?:[a-zA-Z0-9\-._~!$&'()*+,;=:@]|%[0-9a-fA-F]{2})+(?:/(?:[a-zA-Z0-9\-._~!$&'()*+,;=:@]|%[0-9a-fA-F]{2})*)*|)(?:\?(?:[a-zA-Z0-9\-._~!$&'()*+,;=:@/?]|%[0-9a-fA-F]{2})*)?(?:\#(?:[a-zA-Z0-9\-._~!$&'()*+,;=:@/?]|%[0-9a-fA-F]{2})*)?$",
    ),
];

/// GBNF format rules as regexes, from `STRING_FORMAT_RULES`
/// and the uuid primitive in common/json-schema-to-grammar.cpp.
pub const GBNF_FORMATS: &[(&str, &str)] = &[
    (
        "date",
        r"^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])$",
    ),
    (
        "time",
        r"^([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\.[0-9]{3})?(Z|[+-]([01][0-9]|2[0-3]):[0-5][0-9])$",
    ),
    (
        "date-time",
        r"^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])T([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\.[0-9]{3})?(Z|[+-]([01][0-9]|2[0-3]):[0-5][0-9])$",
    ),
    (
        "uuid",
        r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
    ),
];
