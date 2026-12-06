//! Versioned quirk corpus.
//!
//! Every profile rule in this crate traces to an entry here: a
//! backend behavior with its evidence (source file, issue, or
//! documentation). Verdicts cite these entries so a reader can
//! audit exactly which backend behavior a verdict rests on.

/// One documented backend behavior.
#[derive(Debug, Clone, Copy)]
pub struct Quirk {
    /// Stable identifier, e.g. `xgrammar-unknown-format`.
    pub id: &'static str,
    /// Backend name.
    pub backend: &'static str,
    /// Backend version the behavior was verified against.
    pub version: &'static str,
    /// What the backend does.
    pub summary: &'static str,
    /// Evidence: source location, issue, or document.
    pub citation: &'static str,
}

/// All quirks modeled by the profiles in this crate.
pub const QUIRKS: &[Quirk] = &[
    Quirk {
        id: "xgrammar-unknown-format",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "Unknown format values compile to an \
                  unconstrained string instead of an error.",
        citation: "mlc-ai/xgrammar#967; json_schema_converter.cc \
                   JSONFormatToRegexPattern returns nullopt and \
                   GenerateString falls through",
    },
    Quirk {
        id: "xgrammar-pattern-fallback",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "Patterns with bytes outside printable ASCII, \
                  patterns the FSM engine rejects, and patterns \
                  whose language the JSON-string exclusion would \
                  empty fall back to a CFG rule without string \
                  exclusion, admitting raw quotes and invalid \
                  JSON.",
        citation: "mlc-ai/xgrammar#1083; json_schema_converter.cc \
                   GenerateString can_use_fsm branch",
    },
    Quirk {
        id: "xgrammar-pattern-exclusion",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "On the FSM path, pattern matches exclude the \
                  quote, backslash, and control characters, so \
                  strings requiring escapes are unemittable.",
        citation: "mlc-ai/xgrammar#800; json_schema_converter.cc \
                   RegexExpression json_string exclusion",
    },
    Quirk {
        id: "xgrammar-length-drop",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "minLength/maxLength are ignored when a \
                  pattern or a built-in format is present.",
        citation: "mlc-ai/xgrammar#749; json_schema_converter.cc \
                   ParseString length warning",
    },
    Quirk {
        id: "xgrammar-length-escape-exclusion",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "When minLength/maxLength are enforced, the \
                  bounded-string rule cannot emit characters \
                  that need JSON escapes (quote, backslash, \
                  controls), so schema-valid strings containing \
                  them are unemittable.",
        citation: "json_schema_converter.cc GenerateString \
                   bounded-string rule; verified against the \
                   0.7.0 grammar oracle",
    },
    Quirk {
        id: "xgrammar-allof-any",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "allOf with two or more branches compiles to \
                  the any-value grammar (a warning is logged); \
                  a single branch is used as-is.",
        citation: "json_schema_converter.cc GenerateAllOf",
    },
    Quirk {
        id: "xgrammar-format-priority",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "When both format and pattern are present, the \
                  built-in format wins and the pattern is \
                  dropped.",
        citation: "json_schema_converter.cc GenerateString: \
                   format branch precedes pattern branch",
    },
    Quirk {
        id: "xgrammar-sibling-drop",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "Schema dispatch returns on the first of \
                  $ref, const, enum, anyOf, oneOf, allOf; \
                  sibling keywords beside them are dropped.",
        citation: "json_schema_converter.cc ParseSchema dispatch",
    },
    Quirk {
        id: "xgrammar-format-regexes",
        backend: "xgrammar",
        version: "0.7.0",
        summary: "Built-in formats compile to syntactic \
                  regexes: dates allow February 31, hostnames \
                  are lowercase-only without length caps, IPv4 \
                  octets allow leading zeros, uri allows \
                  fragments, email subsequent domain labels \
                  need two characters.",
        citation: "json_schema_converter.cc \
                   JSONFormatToRegexPattern table (transcribed \
                   in profile.rs)",
    },
    Quirk {
        id: "llguidance-unknown-format",
        backend: "llguidance",
        version: "1.9.1",
        summary: "Unknown format values are a compile error.",
        citation: "llguidance src/json/formats.rs lookup_format \
                   returns None; compiler errors",
    },
    Quirk {
        id: "llguidance-oneof",
        backend: "llguidance",
        version: "1.9.1",
        summary: "oneOf compiles as anyOf only when branches \
                  are verifiably disjoint; otherwise it is a \
                  compile error.",
        citation: "llguidance src/json/schema.rs normalize \
                   OneOf branch; src/json/compiler.rs \
                   process_one_of",
    },
    Quirk {
        id: "llguidance-prop-count",
        backend: "llguidance",
        version: "1.9.1",
        summary: "minProperties/maxProperties are supported \
                  only when all declared properties are \
                  required, plus an at-most/at-least-one \
                  special case with additionalProperties \
                  forbidden; otherwise a compile error.",
        citation: "llguidance src/json/compiler.rs object \
                   compilation, min/maxProperties branch",
    },
    Quirk {
        id: "llguidance-format-regexes",
        backend: "llguidance",
        version: "1.9.1",
        summary: "Format regexes are syntactic: February 29 \
                  is allowed in any year, durations have no \
                  fractional seconds, email has no \
                  quoted-string local part, hostname total \
                  length is uncapped, IPv6 has no embedded \
                  IPv4, uri allows fragments.",
        citation: "llguidance src/json/formats.rs (transcribed \
                   in profile.rs)",
    },
    Quirk {
        id: "gbnf-additional-default",
        backend: "gbnf",
        version: "llama.cpp",
        summary: "additionalProperties defaults to false: \
                  undeclared properties are rejected unless \
                  explicitly allowed.",
        citation: "llama.cpp grammars README; \
                   common/json-schema-to-grammar.cpp object \
                   conversion",
    },
    Quirk {
        id: "gbnf-format-drop",
        backend: "gbnf",
        version: "llama.cpp",
        summary: "Only date, time, date-time, and uuid \
                  formats are enforced; all other formats are \
                  silently skipped.",
        citation: "llama.cpp grammars README; \
                   common/json-schema-to-grammar.cpp \
                   STRING_FORMAT_RULES",
    },
    Quirk {
        id: "gbnf-pattern-anchoring",
        backend: "gbnf",
        version: "llama.cpp",
        summary: "Patterns must start with ^ and end with $; \
                  unanchored or unsupported patterns compile \
                  to any string with a warning.",
        citation: "llama.cpp grammars README; \
                   common/json-schema-to-grammar.cpp \
                   _visit_pattern",
    },
    Quirk {
        id: "gbnf-numeric-bounds",
        backend: "gbnf",
        version: "llama.cpp",
        summary: "Numeric bounds apply only to integers. \
                  Integer grammar caps at 16 digits; number \
                  grammar caps integral and decimal parts at \
                  16 digits each (32 significant digits).",
        citation: "llama.cpp grammars README; \
                   common/json-schema-to-grammar.cpp \
                   PRIMITIVE_RULES integral-part/decimal-part",
    },
    Quirk {
        id: "gbnf-unsupported-shapes",
        backend: "gbnf",
        version: "llama.cpp",
        summary: "prefixItems is broken, nested $refs do not \
                  work, and properties cannot mix with \
                  anyOf/oneOf; gramproof reports INCONCLUSIVE \
                  for these shapes.",
        citation: "llama.cpp grammars README, JSON Schema \
                   support notes",
    },
    Quirk {
        id: "gbnf-allof-merge",
        backend: "gbnf",
        version: "llama.cpp",
        summary: "allOf merges object branches by collecting \
                  their properties and requiring all of them; \
                  branch additionalProperties and non-object \
                  leaves beside object branches are dropped. \
                  Enum branches intersect; numeric leaves merge \
                  by range.",
        citation: "common/json-schema-to-grammar.cpp \
                   _visit_all_of",
    },
    Quirk {
        id: "gbnf-prop-count-drop",
        backend: "gbnf",
        version: "llama.cpp",
        summary: "minProperties/maxProperties are ignored.",
        citation: "common/json-schema-to-grammar.cpp object \
                   conversion has no property-count handling",
    },
];

/// Looks up a quirk by identifier.
#[must_use]
pub fn quirk(id: &str) -> Option<&'static Quirk> {
    QUIRKS.iter().find(|quirk| quirk.id == id)
}
