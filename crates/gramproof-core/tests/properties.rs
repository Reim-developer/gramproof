//! Property tests for automaton and set operations.

use gramproof_core::charclass::CharClass;
use gramproof_core::dfa::Dfa;
use gramproof_core::numset::NumSet;
use gramproof_core::policy::SchemaPolicy;
use gramproof_core::rational;
use gramproof_core::regex::compile_pattern;
use gramproof_core::valueset::{compute_productivity, Budget, Ctx};
use gramproof_core::{compile_schema, ValueSet};
use proptest::prelude::*;
use serde_json::json;

fn pattern_strategy() -> impl Strategy<Value = String> {
    let atom = prop_oneof![
        Just("a".to_owned()),
        Just("b".to_owned()),
        Just("[ab]".to_owned()),
        Just("[^a]".to_owned()),
        Just(".".to_owned()),
        Just(r"\d".to_owned()),
        Just("[0-9]".to_owned()),
    ];
    let quantified = atom.prop_flat_map(|a| {
        prop_oneof![
            Just(a.clone()),
            Just(format!("{a}*")),
            Just(format!("{a}+")),
            Just(format!("{a}?")),
            Just(format!("{a}{{1,2}}")),
        ]
    });
    prop::collection::vec(quantified, 1..4).prop_map(|parts| {
        let body = parts.join("");
        format!("^{body}$")
    })
}

fn text_strategy() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just('a'),
            Just('b'),
            Just('0'),
            Just('5'),
            Just('\n'),
            Just('é'),
        ],
        0..6,
    )
    .prop_map(|chars| chars.into_iter().collect())
}

proptest! {
    #[test]
    fn dfa_boolean_ops_are_pointwise(
        p1 in pattern_strategy(),
        p2 in pattern_strategy(),
        text in text_strategy(),
    ) {
        let d1 = compile_pattern(&p1).unwrap().dfa;
        let d2 = compile_pattern(&p2).unwrap().dfa;
        let a = d1.accepts(&text);
        let b = d2.accepts(&text);
        prop_assert_eq!(d1.complement().accepts(&text), !a);
        prop_assert_eq!(d1.intersect(&d2).unwrap().accepts(&text), a && b);
        prop_assert_eq!(d1.union(&d2).unwrap().accepts(&text), a || b);
        prop_assert_eq!(
            d1.difference_witness(&d2).unwrap().is_some(),
            d1.intersect(&d2.complement()).unwrap().shortest_accepted().is_some()
        );
    }

    #[test]
    fn shortest_witness_is_accepted_and_minimal(
        p in pattern_strategy(),
    ) {
        let dfa = compile_pattern(&p).unwrap().dfa;
        if let Some(witness) = dfa.shortest_accepted() {
            prop_assert!(dfa.accepts(&witness));
            // No strictly shorter string over the test alphabet
            // is accepted.
            let alphabet = ['a', 'b', '0', '5'];
            let limit = witness.chars().count();
            if limit > 0 {
                prop_assert!(!dfa.accepts(""));
            }
            let mut level = vec![String::new()];
            for _ in 1..limit {
                let mut next = Vec::new();
                for prefix in &level {
                    for c in alphabet {
                        let candidate = format!("{prefix}{c}");
                        prop_assert!(!dfa.accepts(&candidate));
                        next.push(candidate);
                    }
                }
                level = next;
            }
        }
    }

    #[test]
    fn charclass_ops_are_pointwise(
        lo1 in 0u32..0x300,
        hi1 in 0u32..0x300,
        lo2 in 0u32..0x300,
        hi2 in 0u32..0x300,
        c in 0u32..0x300,
    ) {
        let Some(ch) = char::from_u32(c) else { return Ok(()); };
        let a = CharClass::from_intervals(vec![(lo1.min(hi1), lo1.max(hi1))]);
        let b = CharClass::from_intervals(vec![(lo2.min(hi2), lo2.max(hi2))]);
        prop_assert_eq!(a.union(&b).contains(ch), a.contains(ch) || b.contains(ch));
        prop_assert_eq!(a.intersect(&b).contains(ch), a.contains(ch) && b.contains(ch));
        prop_assert_eq!(a.complement().contains(ch), !a.contains(ch));
    }

    #[test]
    fn numset_witnesses_are_members(
        lo in -50i64..50,
        hi in -50i64..50,
    ) {
        let set = NumSet::interval(
            Some(gramproof_core::numset::Bound::inclusive(
                rational::from_i64(lo),
            )),
            Some(gramproof_core::numset::Bound::inclusive(
                rational::from_i64(hi),
            )),
            gramproof_core::numset::Mode::Any,
        );
        match set.witness() {
            Some(w) => prop_assert!(set.contains(&w)),
            None => prop_assert!(lo > hi),
        }
        let ints = set.intersect(&NumSet::integers());
        if let Some(w) = ints.witness() {
            prop_assert!(ints.contains(&w));
            prop_assert!(rational::is_integer(&w));
        }
    }

    #[test]
    fn schema_witnesses_are_members(
        min_len in 0u64..4,
        max_len in 0u64..6,
        min_items in 0u64..3,
    ) {
        let doc = json!({
            "type": "object",
            "properties": {
                "s": {"type": "string", "minLength": min_len, "maxLength": max_len},
                "a": {"type": "array", "items": {"type": "integer"}, "minItems": min_items}
            },
            "required": ["s"],
            "additionalProperties": false
        });
        let compiled = compile_schema(&doc, &SchemaPolicy, 0).unwrap();
        let ctx = Ctx {
            productive: compute_productivity(&compiled.defs),
            defs: compiled.defs.clone(),
        };
        let mut budget = Budget::standard();
        match compiled.set.witness(&ctx, &mut budget).unwrap() {
            Some(value) => {
                let mut budget = Budget::standard();
                prop_assert!(compiled.set.contains(&value, &ctx, &mut budget).unwrap());
            }
            None => prop_assert!(min_len > max_len),
        }
    }

    #[test]
    fn difference_witnesses_separate(
        min_a in 0u64..4,
        min_b in 0u64..4,
    ) {
        let schema = |min: u64| json!({
            "type": "string", "minLength": min, "pattern": "^[ab]*$"
        });
        let a = compile_schema(&schema(min_a), &SchemaPolicy, 0).unwrap();
        let b = compile_schema(&schema(min_b), &SchemaPolicy, 0).unwrap();
        let ctx = Ctx::empty();
        let mut budget = Budget::standard();
        let diff = a.set.difference_witness(&b.set, &ctx, &mut budget).unwrap();
        prop_assert_eq!(diff.is_some(), min_a < min_b);
        if let Some(value) = diff {
            let mut budget = Budget::standard();
            prop_assert!(a.set.contains(&value, &ctx, &mut budget).unwrap());
            let mut budget = Budget::standard();
            prop_assert!(!b.set.contains(&value, &ctx, &mut budget).unwrap());
        }
        let _ = ValueSet::Any;
        let _ = Dfa::any();
    }
}
