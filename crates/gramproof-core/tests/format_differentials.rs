//! Format differentials: every format DFA is compared against
//! the reference validator (jsonschema crate with format
//! assertions) on curated edge cases and on mutated samples.

use gramproof_core::formats::format_dfa;
use gramproof_core::oracle::SchemaOracle;
use serde_json::{json, Value};

fn oracle_accepts(format: &str, text: &str) -> bool {
    let schema = json!({"type": "string", "format": format});
    let oracle = SchemaOracle::build(&schema).expect("oracle builds");
    oracle.is_valid(&Value::String(text.to_owned()))
}

fn dfa_accepts(format: &str, text: &str) -> bool {
    let dfa = format_dfa(format)
        .expect("construction")
        .expect("known format");
    dfa.accepts(text)
}

fn check(format: &str, cases: &[&str]) {
    for case in cases {
        assert_eq!(
            dfa_accepts(format, case),
            oracle_accepts(format, case),
            "format {format} disagrees on {case:?}"
        );
    }
}

#[test]
fn date_edges() {
    check(
        "date",
        &[
            "2024-02-29",
            "2019-02-29",
            "2024-02-31",
            "2024-13-01",
            "2024-00-10",
            "2024-01-00",
            "2000-02-29",
            "1900-02-29",
            "0000-01-01",
            "9999-12-31",
            "2024-1-01",
            "2024-01-01T00:00:00Z",
        ],
    );
}

#[test]
fn time_edges() {
    check(
        "time",
        &[
            "00:00:00Z",
            "23:59:60Z",
            "23:59:61Z",
            "24:00:00Z",
            "12:00:00z",
            "12:00:00.5Z",
            "12:00:00,5Z",
            "12:00:00+05:30",
            "12:00:00+24:00",
            "12:00:00",
            "12:00Z",
            "1:00:00Z",
        ],
    );
}

#[test]
fn date_time_edges() {
    check(
        "date-time",
        &[
            "2024-01-01T12:00:00Z",
            "2024-01-01t12:00:00z",
            "2024-01-01 12:00:00Z",
            "2019-02-29T12:00:00Z",
            "2024-01-01T12:00:00",
            "2024-01-01T23:59:60Z",
        ],
    );
}

#[test]
fn duration_edges() {
    check(
        "duration",
        &[
            "P1Y",
            "P1Y2M3DT4H5M6S",
            "P1W",
            "PT0.5S",
            "PT0,5S",
            "P",
            "PT",
            "P1DT2H",
            "P1M",
            "PT1M",
            "P1Y2M3D4H",
            "p1y",
        ],
    );
}

#[test]
fn uuid_edges() {
    check(
        "uuid",
        &[
            "550e8400-e29b-41d4-a716-446655440000",
            "550E8400-E29B-41D4-A716-446655440000",
            "550e8400e29b41d4a716446655440000",
            "{550e8400-e29b-41d4-a716-446655440000}",
            "urn:uuid:550e8400-e29b-41d4-a716-446655440000",
            "550e8400-e29b-41d4-a716-44665544000",
            "550e8400-e29b-41d4-a716-4466554400000",
            "550e8400-e29b-41d4-a716-44665544000g",
        ],
    );
}

#[test]
fn ipv4_edges() {
    check(
        "ipv4",
        &[
            "192.168.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "256.0.0.1",
            "01.2.3.4",
            "1.2.3",
            "1.2.3.4.5",
            "1.2.3.-4",
            "1.2.3.4 ",
        ],
    );
}

#[test]
fn ipv6_edges() {
    check(
        "ipv6",
        &[
            "::",
            "::1",
            "1::",
            "1::1",
            "2001:db8::1",
            "2001:0db8:0000:0000:0000:ff00:0042:8329",
            "::ffff:192.168.0.1",
            "1:2:3:4:5:6:7:8",
            "1:2:3:4:5:6:7:8:9",
            "1::2::3",
            "gggg::1",
            "fe80::1%eth0",
            "12345::1",
        ],
    );
}

#[test]
fn hostname_edges() {
    let label64 = "a".repeat(64);
    let label63 = "a".repeat(63);
    let long_total =
        format!("{}.{}.{}", "a".repeat(63), "b".repeat(63), "c".repeat(63));
    let over_total = format!("{long_total}.{}", "d".repeat(63));
    check(
        "hostname",
        &[
            "example.com",
            "example.com.",
            "a",
            "-bad.com",
            "bad-.com",
            "bad..com",
            "EXAMPLE.COM",
            "ex_ample.com",
            &label63,
            &label64,
            &long_total,
            &over_total,
            "",
            ".",
        ],
    );
}

#[test]
fn email_edges() {
    let local65 = format!("{}@example.com", "a".repeat(65));
    let local64 = format!("{}@example.com", "a".repeat(64));
    check(
        "email",
        &[
            "user@example.com",
            "first.last+tag@sub.example.co",
            "\"quoted string\"@example.com",
            "user@[192.168.0.1]",
            "user@[IPv6:2001:db8::1]",
            "user..name@example.com",
            ".user@example.com",
            "user.@example.com",
            "user@example",
            "user@-example.com",
            "user@example-.com",
            "user@example.com.",
            "user@exam_ple.com",
            "user@",
            "@example.com",
            "user@@example.com",
            &local64,
            &local65,
        ],
    );
}

#[test]
fn uri_edges() {
    check(
        "uri",
        &[
            "https://example.com/path?q=1",
            "https://example.com/path#frag",
            "mailto:user@example.com",
            "urn:isbn:0451450523",
            "/relative/path",
            "https://example.com/pa th",
            "https://[2001:db8::1]/x",
            "ftp://user:pass@host:21/file",
            "a:b",
            "1http://example.com",
            "http://example.com/%zz",
            "http://example.com/%20",
        ],
    );
    check(
        "uri-reference",
        &[
            "/relative/path",
            "#frag",
            "?q=1",
            "",
            "https://example.com/x",
            "//example.com/x",
            "pa th",
        ],
    );
}

#[test]
fn pointer_edges() {
    check(
        "json-pointer",
        &["", "/a", "/a/b", "/a~0b", "/a~1b", "/a~2b", "a", "/a/b~"],
    );
    check(
        "relative-json-pointer",
        &["0", "0#", "1/a", "2#", "01/a", "#", "a", "1"],
    );
}

#[test]
fn uri_template_edges() {
    check(
        "uri-template",
        &[
            "https://example.com/{id}",
            "https://example.com/{+path}",
            "{#frag}",
            "{?q,lang}",
            "{var:3}",
            "{var*}",
            "{}",
            "{var",
            "plain",
            "{var:0}",
            "{var:10000}",
        ],
    );
}

/// Mutations of DFA samples must not flip membership relative
/// to the oracle.
#[test]
fn mutated_samples_agree() {
    for format in gramproof_core::formats::KNOWN_FORMATS {
        let dfa = format_dfa(format).unwrap().unwrap();
        let Some(sample) = dfa.shortest_accepted() else {
            continue;
        };
        let mut candidates = vec![sample.clone()];
        // Single-character deletions and substitutions.
        for index in 0..sample.len() {
            let mut deleted = sample.clone();
            deleted.remove(index);
            candidates.push(deleted);
            for replacement in ['0', 'a', '-', '.', ':', '@', '/'] {
                let mut mutated = sample.clone();
                mutated.replace_range(index..=index, &replacement.to_string());
                candidates.push(mutated);
            }
        }
        for candidate in candidates {
            assert_eq!(
                dfa.accepts(&candidate),
                oracle_accepts(format, &candidate),
                "format {format} disagrees on mutated {candidate:?} (sample {sample:?})"
            );
        }
    }
}
