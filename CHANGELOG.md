# Changelog

## 0.1.0 — 2026-12-07

Initial release.

- Three-valued verdicts (SOUND / UNSOUND / INCOMPLETE /
  INCONCLUSIVE) for backend enforcement of a JSON Schema,
  fail-closed outside the declared subset.
- Declared schema subset: types, enum/const, object and
  array constraints, ECMA-262 pattern subset, 14 exactly
  modeled formats, exact-rational numeric bounds,
  allOf/anyOf/oneOf, local $ref/$defs.
- Backends: XGrammar 0.7.0 and llguidance 1.9.1 with
  byte-level grammar oracles; GBNF (llama.cpp) profile-only.
  Versioned quirk corpus with source citations.
- Minimal witnesses, confirmed against the reference
  validator and the backend oracle; text witnesses for
  backends that can emit invalid JSON.
- CLI with text/JSON reports and CI exit codes
  (0 sound, 1 unsound/incomplete, 2 inconclusive, 3 tool
  error).
