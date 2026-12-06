# gramproof theory

## Problem statement

A structured-output backend $B$ compiles a JSON Schema $S$
into a constraint on model output: a grammar, a token mask,
or both. Let $L(B(S))$ denote the set of output texts the
backend can emit under $S$, and let $L(S)$ denote the set of
JSON values satisfying $S$. Enforcement is the claim

$$L(B(S)) \subseteq L(S)$$

together with the completeness claim $L(S) \subseteq
L(B(S))$: no schema-valid output is excluded. gramproof
decides both inclusions for a declared subset of JSON
Schema, or produces a witness refuting one of them.

## Why three values

Language inclusion for full JSON Schema is
EXPTIME-complete, and several keywords (arbitrary `pattern`
with backreferences, `format` assertions over open-ended
vocabularies, remote `$ref`) have no finite automaton model
at all. A two-valued checker would have to guess. gramproof
therefore returns three-valued verdicts per direction:

- **Holds** — the inclusion is proven within the modeled
  subset.
- **Witness** — a concrete counterexample is produced and
  confirmed (see below).
- **Inconclusive** — the schema, the backend behavior, or
  the search budget leaves the modeled subset. No claim is
  made.

`SOUND` requires both directions to hold (or soundness
alone, when completeness checking is disabled). Any
inconclusive direction makes the verdict `INCONCLUSIVE`
unless a witness refutes soundness or completeness. The
checker is fail-closed: state caps, budget exhaustion, and
oracle/model disagreement all resolve to `INCONCLUSIVE`,
never to `SOUND`.

## Language model

Schema and backend languages are compiled to a common
representation, `ValueSet`: a union/intersection algebra
over kind-specific sets.

- **Strings** are DFA × length-interval atoms. Patterns
  compile from the ECMA-262 subset by Thompson construction
  and subset construction over a character partition; JSON
  Schema search semantics wrap each top-level branch in
  $\Sigma^*$ according to its anchors. Formats compile to
  exact DFAs (calendar-valid dates, RFC 3986 URIs, RFC 5321
  mailboxes, and so on).
- **Numbers** are unions of rational intervals crossed with
  integrality modes and significant-digit caps, over exact
  `BigRational` arithmetic. JSON number literals are parsed
  exactly (arbitrary-precision serde_json), so bounds such
  as `0.1` are the rational $1/10$, not a float.
- **Arrays and objects** are atoms carrying length/count
  bounds, per-index or per-property constraints, a tail or
  additional-property constraint, and existential
  requirements (some element or additional property in a
  given set), which is what complements of `items` and
  `additionalProperties` produce.
- **`$ref`** nodes stay symbolic (`Ref`/`NegRef`) against a
  definition context, so recursive schemas need no unfolding
  at compile time. A least-fixpoint productivity analysis
  marks definitions that cannot produce a finite value;
  unproductive references denote $\emptyset$.

Inclusion $A \subseteq B$ is decided as emptiness of
$A \cap \overline{B}$. Complements are structural (kind
complements, atom complements with existential
requirements), intersections distribute over unions with
kind-based pruning, and witness search constructs members
directly: shortest strings by BFS over DFA state × length,
smallest numbers by serialized length, fewest properties
and elements by construction.

## Witness minimality and confirmation

A reported witness is minimal in the following sense: it is
constructed shortest-first (BFS order for strings, fewest
structural elements for composites) and then shrunk by a
local search that removes properties and elements, shortens
strings, and simplifies numbers while the witness property
is preserved. Minimality is therefore local (no single
shrink step applies), not a global optimum proof.

Every witness is confirmed before reporting:

- **Soundness witnesses** must be schema-invalid under the
  reference validator (`jsonschema` crate, Draft 2020-12
  with format assertions) and, when a backend oracle exists,
  accepted by the backend's real grammar. The violated
  constraint is the validator's first error path.
- **Completeness witnesses** must be schema-valid under the
  validator and rejected by the oracle when one exists.
- **Text witnesses** cover backends whose grammar can emit
  text that is not valid JSON at all (for example a raw
  quote inside a string). The witness text is accepted by
  the oracle and either fails to parse or parses to a
  schema-invalid value.

If confirmation fails — the model and the oracle or
validator disagree — the direction is `INCONCLUSIVE`. The
model is never trusted over the ground truth.

Soundness `Holds` is additionally spot-checked: samples
from the backend language are validated and oracle-checked.
A sample that is schema-invalid becomes a witness; a sample
the oracle rejects is a profile/oracle disagreement and
yields `INCONCLUSIVE`.

## Backend modeling

A backend is modeled by a **quirk profile**: a compilation
policy that reproduces the backend's schema-to-grammar
translation, including its documented deviations. Format
languages in profiles are the backend's own format regexes,
transcribed from source and compiled through the same regex
compiler as schema patterns, so the modeled format language
is exactly the backend's regex language. Each deviation is
recorded in a versioned quirk corpus with a source citation
(issue or source location).

Where the backend exposes its grammar (XGrammar's compiled
grammar, llguidance's parser), gramproof builds a
byte-level membership oracle: acceptance is a property of
the output text alone, independent of any tokenizer. The
oracle confirms witnesses and validates the profile through
differential tests. GBNF (llama.cpp) exposes no library
oracle; its verdicts rest on the profile and the report
states this.

Text hazards model the gap between value languages and
text languages. When a profile's pattern encoding can place
a raw quote, backslash, or control character inside a JSON
string, the hazard records the affected string set; the
checker then searches for a concrete text witness by raw
insertion into a carrier value and oracle confirmation.
Hazards that cannot be confirmed or refuted yield
`INCONCLUSIVE`.

## Soundness argument (sketch)

Within the declared subset, schema compilation is exact:
each keyword maps to the value set of its specification
semantics (applicability unions intersected with type sets;
exact rationals for numeric bounds; code-point lengths;
ECMA-262 search semantics for the pattern subset). Backend
compilation is exact relative to the profile, and profiles
are validated against oracles by differential testing over
samples and mutations. Given exact compilations,
$A \cap \overline{B}$ emptiness decides inclusion, and
witness construction is complete modulo the stated budgets:
`Ok(None)` from witness search is returned only when every
branch is decided empty. Budget exhaustion returns
`Unknown`, which propagates to `INCONCLUSIVE`. Hence
`SOUND` implies both inclusions hold for the modeled
languages, and every reported witness is a true
counterexample confirmed against the validator and, when
available, the backend grammar.

The residual risks are profile fidelity (a backend behavior
not captured by its profile) and reference-validator
fidelity. The first is mitigated by oracle confirmation and
differential tests; the second is inherent to using a
reference validator as ground truth, and disagreements
resolve to `INCONCLUSIVE`.
