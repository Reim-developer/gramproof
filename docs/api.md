# gramproof API reference

## Crates

| Crate | Contents |
|---|---|
| `gramproof-core` | Schema model, automata, checker, verdicts. No backend knowledge. |
| `gramproof-backends` | Backend adapters: quirk profiles and grammar oracles for XGrammar, llguidance, and GBNF. |
| `gramproof-cli` | The `gramproof` binary. |

## Checking a schema

`gramproof_core::check(doc, backend, options) -> Report`
runs both directions (soundness and completeness) plus
satisfiability and backend-emptiness probes.

```rust
pub struct CheckOptions {
    pub check_completeness: bool, // default true
    pub sample_count: usize,      // default 64
}
```

`Report` fields:

| Field | Type | Meaning |
|---|---|---|
| `backend` | `String` | Backend name. |
| `backend_version` | `String` | Modeled backend version. |
| `verdict` | `Verdict` | `Sound`, `Unsound`, `Incomplete`, or `Inconclusive`. |
| `soundness` | `DirectionOutcome` | `Holds`, `Witness`, or `Inconclusive { reason }`. |
| `completeness` | `DirectionOutcome` | Same, for the completeness direction. |
| `schema_satisfiable` | `TriState` | Whether the schema admits any value. |
| `backend_empty` | `TriState` | Whether the backend language is empty. |
| `oracle_used` | `bool` | Whether a backend oracle confirmed results. |
| `notes` | `Vec<String>` | Caveats applying to the verdict. |

`Verdict::exit_code()` maps `Sound` to 0, `Unsound` and
`Incomplete` to 1, and `Inconclusive` to 2.

`Witness` fields:

| Field | Type | Meaning |
|---|---|---|
| `direction` | `Direction` | `Soundness` or `Completeness`. |
| `text` | `String` | The witness output text. For text hazards this is raw text that is not valid JSON. |
| `value` | `Option<Value>` | The witness value, when the text parses. |
| `violated` | `String` | The violated constraint (validator error path and message), or the completeness explanation. |
| `oracle_confirmed` | `bool` | The backend oracle accepts the text (soundness) or rejects it (completeness). |
| `validator_confirmed` | `bool` | The reference validator agrees the value is schema-invalid (soundness) or schema-valid (completeness). |

`Report::to_text()` renders the human-readable report;
`Report` implements `serde::Serialize` for JSON output.

## Backends

```rust
pub trait Backend {
    fn name(&self) -> &str;
    fn version(&self) -> &str;
    fn compile(&self, doc: &Value, id_base: u32)
        -> Result<BackendLanguage, String>;
    fn oracle(&self, doc: &Value) -> Option<Box<dyn Oracle>>;
}

pub trait Oracle {
    fn accepts(&mut self, text: &str) -> bool;
}
```

`compile` returns the backend's output language as a
`ValueSet` plus any text hazards, or a rejection reason when
the backend refuses the schema. `Err` means the language
cannot be modeled (the check reports `INCONCLUSIVE`).

`gramproof_backends::backend_names()` lists `"xgrammar"`,
`"llguidance"`, and `"gbnf"`;
`backend_by_name(name) -> Option<Box<dyn Backend>>`
constructs one. `gramproof_backends::quirks::QUIRKS` is the
versioned quirk corpus; each entry carries an identifier,
backend, version, summary, and source citation.

Backend oracle features: `xgrammar-oracle` and
`llguidance-oracle` (both default). Without them, verdicts
rest on the quirk profiles and the report states this.

## Schema compilation

`compile_schema(doc, policy, id_base) -> Result<CompiledSchema, CompileError>`
compiles a schema document to a `ValueSet` under a
`CompilePolicy`. `SchemaPolicy` implements exact schema
semantics for the declared subset. `CompileError` is
`Inconclusive(reason)` for out-of-subset input or
`Reject(reason)` when the policy's backend refuses the
schema.

`CompilePolicy` hooks (all defaulting to exact semantics):

| Hook | Meaning |
|---|---|
| `format_effect(name)` | `Assert`, `Drop`, `Reject`, or `Unknown`. |
| `format_dfa(name)` | The format language as a DFA. |
| `lengths_dropped_with_format()` | Lengths ignored beside an asserted format. |
| `lengths_exclude_escapes()` | Enforced lengths exclude escape-needing characters. |
| `pattern_effect(pattern, compiled)` | Pattern language, length dropping, text hazard. |
| `pattern_dropped_with_format()` | Pattern ignored beside an asserted format. |
| `format_dropped_with_pattern()` | Format ignored beside a pattern. |
| `additional_properties_default()` | Absent `additionalProperties` allows extra properties. |
| `sibling_keywords_dropped()` | Siblings of dispatch keywords are dropped. |
| `one_of_effect()` | `Exact`, `Union`, or `DisjointUnionOrReject`. |
| `all_of_effect()` | `Intersect`, `AnyWhenMultiple`, or `GbnfMerge`. |
| `prop_count_effect(...)` | `Enforce`, `Drop`, or `Reject` for property-count bounds. |
| `numeric_bounds_enforced(integer)` | Whether numeric bounds apply. |
| `number_sig_cap()` / `integer_digit_cap()` | Digit caps on emitted numbers. |
| `prefix_items_supported()` | `prefixItems` support. |
| `ref_supported(depth)` | `$ref` support by nesting depth. |
| `combinator_mix_supported()` | `properties` beside combinators. |

## Value sets and automata

`ValueSet` is the common language representation: unions and
intersections of kind-specific sets (`NumSet` exact-rational
intervals with significant-digit caps, `StrSet` DFA × length
atoms, array and object atoms with existential requirements),
finite enumerations, and symbolic `$ref` nodes resolved
against a `Ctx`.

Operations: `witness`, `contains`, `intersect`,
`complement`, `difference_witness`, `samples`, `is_empty`.
Each takes a `Budget`; exhaustion returns `Unknown` rather
than an unsound answer.

`gramproof_core::regex::compile_pattern` compiles the
ECMA-262 pattern subset to a DFA with JSON Schema search
semantics. `gramproof_core::formats::format_dfa` returns
exact DFAs for the 14 modeled formats.
`gramproof_core::oracle::SchemaOracle` wraps the reference
validator used for witness confirmation.

## Command line

```console
gramproof check <schema.json> [--backend xgrammar|llguidance|gbnf]
                              [--format text|json]
                              [--soundness-only]
                              [--allow-inconclusive]
                              [--samples N]
gramproof backends
```

Exit codes: 0 SOUND, 1 UNSOUND or INCOMPLETE, 2
INCONCLUSIVE, 3 tool error (unreadable or non-JSON schema).
