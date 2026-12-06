//! Pattern differentials: the ECMA-262 subset compiler is
//! compared against the reference validator's `pattern`
//! implementation on curated pattern/string pairs.

use gramproof_core::oracle::SchemaOracle;
use gramproof_core::regex::compile_pattern;
use serde_json::{json, Value};

fn check(pattern: &str, cases: &[&str]) {
    let compiled = compile_pattern(pattern)
        .unwrap_or_else(|error| panic!("pattern {pattern:?}: {error}"));
    let schema = json!({"type": "string", "pattern": pattern});
    let oracle = SchemaOracle::build(&schema)
        .unwrap_or_else(|error| panic!("oracle for {pattern:?}: {error}"));
    for case in cases {
        assert_eq!(
            compiled.dfa.accepts(case),
            oracle.is_valid(&Value::String((*case).to_owned())),
            "pattern {pattern:?} disagrees on {case:?}"
        );
    }
}

#[test]
fn anchors_and_search() {
    check("^abc$", &["abc", "xabc", "abcx", "ab", ""]);
    check("abc", &["abc", "xabcx", "abx", ""]);
    check("^a|b$", &["a", "b", "ab", "ba", "x", ""]);
    check("a$", &["a", "ba", "ab", "a\n"]);
    check("^$", &["", "a"]);
}

#[test]
fn classes_and_escapes() {
    check("^[a-c]+$", &["abc", "abcd", "", "cba"]);
    check("^[^a-c]+$", &["xyz", "xya", ""]);
    check(r"^\d+$", &["123", "12a", ""]);
    check(r"^\D+$", &["abc", "ab1"]);
    check(r"^\w+$", &["a_1", "a-1", "é"]);
    check(r"^\s+$", &[" ", "\t\n", " a"]);
    check(r"^a\.b$", &["a.b", "axb"]);
    check(r"^\x41+$", &["AAA", "AAB"]);
    check(r"^é+$", &["éé", "e", "éx"]);
    check(r"^\u00e9+$", &["é", "e"]);
    check(r"^[\d-]+$", &["12-3", "12a", "-"]);
    check(r"^[a\-z]+$", &["a-z", "azm"]);
    check(r"^\cA$", &["\u{1}", "A"]);
}

#[test]
fn quantifiers_and_groups() {
    check("^a{2,3}$", &["a", "aa", "aaa", "aaaa"]);
    check("^a{2,}$", &["a", "aa", "aaaaa"]);
    check("^a{2}$", &["aa", "aaa"]);
    check("^(ab)+$", &["ab", "abab", "aba", ""]);
    check("^(?:ab|cd)*$", &["abcd", "abx", ""]);
    check("^a+?$", &["a", "aaa", ""]);
    check("^(?<name>a)b$", &["ab", "aab"]);
    check("^a{0}$", &["", "a"]);
    // `a{,3}` is literal text under ECMA-262 Annex B, but the
    // reference validator rejects the pattern outright; such
    // schemas yield INCONCLUSIVE at check time, so the case is
    // excluded here.
}

#[test]
fn dot_semantics() {
    check("^.$", &["a", "\n", "\r", "\u{2028}", "\u{2029}", "é", ""]);
    check("^..$", &["ab", "a\n"]);
}

#[test]
fn alternation_precedence() {
    check("^ab|cd$", &["ab", "cd", "xcd", "abx", "abcd"]);
    check("^(a|b)*abb$", &["abb", "aabb", "ab", "babb"]);
}
