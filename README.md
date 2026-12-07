# gramproof

gramproof proves that a structured-output decoder truly
enforces a JSON Schema, or produces a minimal witness: a
concrete output the decoder can emit that the schema forbids.

Structured-output backends (grammar-constrained decoders)
compile a JSON Schema into a grammar or mask. That compilation
is lossy in practice: documented backend behaviors silently
drop or weaken constraints — length bounds ignored beside a
pattern, unknown formats treated as unconstrained, `allOf`
widened to any value. gramproof checks the enforcement claim
offline, before deployment, and reports one of four verdicts:

| Verdict | Meaning |
|---|---|
| `SOUND` | Every output the backend can emit satisfies the schema, and every schema-valid output can be emitted. |
| `UNSOUND` | The backend can emit a schema-invalid output. A minimal witness is reported. |
| `INCOMPLETE` | The backend cannot emit some schema-valid output. A minimal witness is reported. |
| `INCONCLUSIVE` | The schema or backend behavior is outside the modeled subset. No claim is made. |

Verdicts are fail-closed: anything gramproof cannot model
exactly yields `INCONCLUSIVE`, never `SOUND`.

## Quickstart

```console
$ cat order.json
{
  "type": "object",
  "properties": {
    "order_code": {"type": "string", "pattern": "^[A-Z0-9-]+$", "minLength": 3}
  },
  "required": ["order_code"],
  "additionalProperties": false
}
$ gramproof check order.json --backend xgrammar
backend: xgrammar 0.7.0
verdict: UNSOUND
soundness: witness {"order_code":"-"}
  violated: /order_code: "-" is shorter than 3 characters
  oracle confirmed: yes
  validator confirmed: yes
completeness: holds
schema satisfiable: yes
backend language empty: no
oracle confirmation: yes
note: verdicts are relative to the declared schema subset
$ echo $?
1
```

Exit codes: `0` SOUND, `1` UNSOUND or INCOMPLETE, `2`
INCONCLUSIVE, `3` tool error. `--format json` emits the
report as JSON for CI consumption; `--allow-inconclusive`
maps INCONCLUSIVE to exit `0`; `--soundness-only` skips the
completeness direction.

## Backends

| Backend | Version modeled | Oracle |
|---|---|---|
| `xgrammar` | 0.7.0 | yes (compiled grammar, byte-level) |
| `llguidance` | 1.9.1 | yes (parser, byte-level) |
| `gbnf` | llama.cpp converter | no (profile only) |

Each backend is modeled by a quirk profile transcribed from
its source, with every deviation cited in the quirk corpus
(`gramproof_backends::quirks`). Where a backend exposes its
grammar, gramproof also builds a membership oracle and
confirms every witness against it; a profile/oracle
disagreement yields `INCONCLUSIVE`.

## Supported schema subset

Verdicts are relative to a declared subset of JSON Schema
Draft 2020-12:

| Area | Supported |
|---|---|
| Types | `type` (single and array), `enum`, `const` |
| Objects | `properties`, `required`, `additionalProperties`, `minProperties`, `maxProperties` |
| Arrays | `items`, `prefixItems`, `minItems`, `maxItems` |
| Strings | `pattern` (ECMA-262 subset, below), `format` (14 modeled formats), `minLength`, `maxLength` |
| Numbers | `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum` (exact rational arithmetic) |
| Combinators | `allOf`, `anyOf`, `oneOf` |
| References | local `$ref` / `$defs` (JSON Pointer fragments) |
| Schemas | boolean schemas; annotation keywords ignored |

Any other keyword yields `INCONCLUSIVE`. Formats are modeled
exactly for `date`, `time`, `date-time`, `duration`, `email`,
`hostname`, `ipv4`, `ipv6`, `uuid`, `uri`, `uri-reference`,
`uri-template`, `json-pointer`, and `relative-json-pointer`;
an unknown format yields `INCONCLUSIVE`.

The pattern subset is ECMA-262 without backreferences,
lookaround, word-boundary assertions outside character
classes, Unicode property escapes (`\p{...}`), or nested
character classes. Anchors `^` and `$` are supported at
top-level branch boundaries. Patterns outside the subset
yield `INCONCLUSIVE`.

## Library use

```rust
use gramproof_core::{check, CheckOptions};
use serde_json::json;

let doc = json!({"type": "string", "format": "email"});
let backend = gramproof_backends::backend_by_name("xgrammar").unwrap();
let report = check(&doc, backend.as_ref(), &CheckOptions::default());
println!("{}", report.to_text());
```

See `docs/api.md` for the full API reference and
`docs/theory.md` for the formal model.

## Building

```console
$ cargo build --release
$ cargo test
```

The XGrammar oracle compiles vendored C++ and requires
`clang++` on `PATH`. The vendored build emits clang LTO
bitcode, so the clang LLVM version must not exceed the
LLVM version bundled with rustc (clang 18 pairs with
Rust 1.90; a current stable Rust pairs with a current
clang). Build with
`--no-default-features` on `gramproof-backends` to omit the
oracles (verdicts then rest on the quirk profiles alone and
say so). Minimum supported Rust version: 1.90, the first
release whose default linker (rust-lld) links the
vendored oracle objects on x86_64 Linux.

## License

Apache-2.0. See `LICENSE` and `NOTICE`; redistributions must
reproduce the `NOTICE` attribution as required by Apache
License Section 4(d).
