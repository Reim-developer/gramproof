//! Exact DFAs for JSON Schema string formats.
//!
//! Each builder returns a DFA accepting exactly the strings that
//! satisfy the format under its governing specification
//! (RFC 3339, RFC 3986, RFC 5321, RFC 6570, RFC 6901, RFC 9562).
//! Format DFAs are differentially tested against the reference
//! validator; see the test suite.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::charclass::CharClass;
use crate::dfa::{Dfa, Nfa, TooBig};

/// Format names with exact models in this module.
pub const KNOWN_FORMATS: &[&str] = &[
    "date",
    "time",
    "date-time",
    "duration",
    "email",
    "hostname",
    "ipv4",
    "ipv6",
    "uuid",
    "uri",
    "uri-reference",
    "uri-template",
    "json-pointer",
    "relative-json-pointer",
];

/// Returns the DFA for a format name, or `None` when the format
/// has no exact model here.
///
/// Constructions are cached per process; format DFAs with
/// length counting are expensive to build.
///
/// # Errors
/// Returns [`TooBig`] when construction exceeds the state cap.
pub fn format_dfa(name: &str) -> Result<Option<Dfa>, TooBig> {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, Dfa>>> = OnceLock::new();
    let Some(canonical) =
        KNOWN_FORMATS.iter().find(|known| **known == name).copied()
    else {
        return Ok(None);
    };
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(dfa) = guard.get(canonical) {
            return Ok(Some(dfa.clone()));
        }
    }
    let dfa = build_format_dfa(canonical)?;
    if let Ok(mut guard) = cache.lock() {
        guard.insert(canonical, dfa.clone());
    }
    Ok(Some(dfa))
}

fn build_format_dfa(name: &str) -> Result<Dfa, TooBig> {
    let dfa = match name {
        "uuid" => uuid_dfa()?,
        "ipv4" => ipv4_dfa()?,
        "ipv6" => ipv6_dfa()?,
        "hostname" => hostname_dfa(),
        "email" => email_dfa()?,
        "uri" => uri_dfa(false)?,
        "uri-reference" => uri_dfa(true)?,
        "uri-template" => uri_template_dfa()?,
        "json-pointer" => json_pointer_dfa()?,
        "relative-json-pointer" => relative_json_pointer_dfa()?,
        "duration" => duration_dfa()?,
        "date" => date_dfa(),
        "time" => time_dfa()?,
        "date-time" => date_time_dfa()?,
        _ => unreachable!("canonical names come from KNOWN_FORMATS"),
    };
    Ok(dfa)
}

fn dfa_of(nfa: &Nfa) -> Result<Dfa, TooBig> {
    // Format languages with length counting (email, hostname)
    // need more states than pattern automata typically do.
    nfa.to_dfa(400_000)
}

fn cls(class: CharClass) -> Nfa {
    Nfa::class(class)
}

fn lit(text: &str) -> Nfa {
    Nfa::literal(text)
}

fn digit_class() -> CharClass {
    CharClass::range('0', '9')
}

fn hex_class() -> CharClass {
    digit_class()
        .union(&CharClass::range('a', 'f'))
        .union(&CharClass::range('A', 'F'))
}

fn alpha_class() -> CharClass {
    CharClass::range('a', 'z').union(&CharClass::range('A', 'Z'))
}

fn alnum_class() -> CharClass {
    alpha_class().union(&digit_class())
}

/// Partition cells with one cell per digit plus a `-` cell.
fn digit_cells() -> Vec<(u32, u32)> {
    let mut cells = vec![(0x00, 0x2C), (0x2D, 0x2D), (0x2E, 0x2F)];
    for d in 0..10u32 {
        cells.push((0x30 + d, 0x30 + d));
    }
    cells.push((0x3A, 0xD7FF));
    cells.push((0xE000, 0x0010_FFFF));
    cells
}

/// Incremental DFA construction over keyed states. State 0 is
/// the sink.
struct DfaBuilder<K: Copy + Eq + std::hash::Hash> {
    index: HashMap<K, usize>,
    keys: Vec<Option<K>>,
    transitions: Vec<Vec<usize>>,
    accepting: Vec<bool>,
    cell_count: usize,
}

impl<K: Copy + Eq + std::hash::Hash> DfaBuilder<K> {
    fn new(cell_count: usize) -> Self {
        Self {
            index: HashMap::new(),
            keys: vec![None],
            transitions: vec![vec![0; cell_count]],
            accepting: vec![false],
            cell_count,
        }
    }

    fn state(&mut self, key: K, accepting: bool) -> usize {
        if let Some(idx) = self.index.get(&key) {
            return *idx;
        }
        let idx = self.transitions.len();
        self.index.insert(key, idx);
        self.keys.push(Some(key));
        self.transitions.push(vec![0; self.cell_count]);
        self.accepting.push(accepting);
        idx
    }

    fn key_of(&self, idx: usize) -> K {
        self.keys[idx].expect("state registered")
    }

    fn set(&mut self, from: usize, cell: usize, to: usize) {
        self.transitions[from][cell] = to;
    }

    fn build(self, cells: Vec<(u32, u32)>, start: usize) -> Dfa {
        Dfa::from_parts(cells, self.transitions, self.accepting, start)
    }
}

/// DFA for a fixed-width decimal number in `min..=max`.
fn number_range_dfa(min: u32, max: u32, width: usize) -> Dfa {
    let cells = digit_cells();
    let cell_count = cells.len();
    let digit_cell = |d: u32| 3 + usize::try_from(d).expect("digit");
    let lo_digits: Vec<u32> = (0..width)
        .map(|i| {
            let shift = u32::try_from(width - 1 - i).expect("width");
            (min / 10u32.pow(shift)) % 10
        })
        .collect();
    let hi_digits: Vec<u32> = (0..width)
        .map(|i| {
            let shift = u32::try_from(width - 1 - i).expect("width");
            (max / 10u32.pow(shift)) % 10
        })
        .collect();
    let mut builder = DfaBuilder::new(cell_count);
    let start = builder.state((0usize, true, true), width == 0);
    let mut cursor = 1usize;
    while cursor < builder.transitions.len() {
        let (pos, tight_lo, tight_hi) = builder.key_of(cursor);
        if pos < width {
            for d in 0..10u32 {
                if tight_lo && d < lo_digits[pos] {
                    continue;
                }
                if tight_hi && d > hi_digits[pos] {
                    continue;
                }
                let next = builder.state(
                    (
                        pos + 1,
                        tight_lo && d == lo_digits[pos],
                        tight_hi && d == hi_digits[pos],
                    ),
                    pos + 1 == width,
                );
                builder.set(cursor, digit_cell(d), next);
            }
        }
        cursor += 1;
    }
    builder.build(cells, start)
}

/// DFA for an IPv4 octet: 0-255 without leading zeros.
fn octet_dfa() -> Result<Dfa, TooBig> {
    let one = cls(digit_class());
    let two = cls(CharClass::range('1', '9')).concat(cls(digit_class()));
    let three = Nfa::from_dfa(&number_range_dfa(100, 255, 3));
    dfa_of(&one.alternate(two).alternate(three))
}

fn ipv4_dfa() -> Result<Dfa, TooBig> {
    let octet = Nfa::from_dfa(&octet_dfa()?);
    let mut nfa = octet.clone();
    for _ in 0..3 {
        nfa = nfa.concat(lit(".")).concat(octet.clone());
    }
    dfa_of(&nfa)
}

fn hex_group() -> Nfa {
    cls(hex_class()).repeat(1, Some(4))
}

fn ipv6_dfa() -> Result<Dfa, TooBig> {
    let ipv4 = Nfa::from_dfa(&ipv4_dfa()?);
    // `count` groups joined by single colons.
    let groups = |count: usize| -> Nfa {
        let mut nfa = hex_group();
        for _ in 1..count {
            nfa = nfa.concat(lit(":")).concat(hex_group());
        }
        nfa
    };
    let mut alternatives: Vec<Nfa> = Vec::new();
    // No compression: 8 groups, or 6 groups + IPv4.
    alternatives.push(groups(8));
    alternatives.push(groups(6).concat(lit(":")).concat(ipv4.clone()));
    // Compression: a groups, "::", b groups with a + b <= 7.
    for a in 0..=7usize {
        for b in 0..=(7 - a) {
            let mut nfa = Nfa::epsilon();
            if a > 0 {
                nfa = nfa.concat(groups(a));
            }
            nfa = nfa.concat(lit("::"));
            if b > 0 {
                nfa = nfa.concat(groups(b));
            }
            alternatives.push(nfa);
            // With an IPv4 tail counting as two groups: a + b <= 5.
            if a + b <= 5 {
                let mut with_v4 = Nfa::epsilon();
                if a > 0 {
                    with_v4 = with_v4.concat(groups(a));
                }
                with_v4 = with_v4.concat(lit("::"));
                if b > 0 {
                    with_v4 = with_v4.concat(groups(b)).concat(lit(":"));
                }
                with_v4 = with_v4.concat(ipv4.clone());
                alternatives.push(with_v4);
            }
        }
    }
    let mut nfa = Nfa::empty();
    for alternative in alternatives {
        nfa = nfa.alternate(alternative);
    }
    dfa_of(&nfa)
}

fn uuid_dfa() -> Result<Dfa, TooBig> {
    let hex = |count: usize| {
        cls(hex_class()).repeat(
            u32::try_from(count).expect("count"),
            Some(u32::try_from(count).expect("count")),
        )
    };
    let hyphenated = hex(8)
        .concat(lit("-"))
        .concat(hex(4))
        .concat(lit("-"))
        .concat(hex(4))
        .concat(lit("-"))
        .concat(hex(4))
        .concat(lit("-"))
        .concat(hex(12));
    dfa_of(&hyphenated)
}

/// Hostname DFA built directly: labels of 1-63 characters,
/// total length at most 253, no trailing dot.
fn hostname_dfa() -> Dfa {
    // Cells: alnum, hyphen, dot, other (two ranges for the gap).
    let cells: Vec<(u32, u32)> = vec![
        (0x00, 0x2C),
        (0x2D, 0x2D),
        (0x2E, 0x2E),
        (0x2F, 0x2F),
        (0x30, 0x39),
        (0x3A, 0x40),
        (0x41, 0x5A),
        (0x5B, 0x60),
        (0x61, 0x7A),
        (0x7B, 0xD7FF),
        (0xE000, 0x0010_FFFF),
    ];
    let cell_count = cells.len();
    let is_alnum = |cell: usize| matches!(cell, 4 | 6 | 8);
    // State: (total, label_len, last_was_hyphen, dot_pending).
    // `total` counts characters excluding a pending trailing dot.
    let mut builder = DfaBuilder::new(cell_count);
    let accepting = |key: (u16, u8, bool, bool)| {
        let (total, label_len, hyphen, dot_pending) = key;
        total >= 1 && label_len >= 1 && !hyphen && !dot_pending
    };
    let start = builder.state((0, 0, false, false), false);
    let mut cursor = 1usize;
    while cursor < builder.transitions.len() {
        let (total, label_len, hyphen, dot_pending) = builder.key_of(cursor);
        for cell in 0..cell_count {
            let next = if is_alnum(cell) {
                let new_total = total + u16::from(dot_pending) + 1;
                if label_len < 63 && new_total <= 253 {
                    Some((new_total, label_len + 1, false, false))
                } else {
                    None
                }
            } else if cell == 1 {
                // Hyphen: only inside a label.
                if (1..63).contains(&label_len) && total < 253 {
                    Some((total + 1, label_len + 1, true, false))
                } else {
                    None
                }
            } else if cell == 2 {
                // Dot: ends a label; may be separator or trailing.
                if label_len >= 1 && !hyphen {
                    Some((total, 0, false, true))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(next_key) = next {
                let target = builder.state(next_key, accepting(next_key));
                builder.set(cursor, cell, target);
            }
        }
        cursor += 1;
    }
    builder.build(cells, start)
}

/// Local-part DFA: dot-atom or quoted-string, at most 64 chars.
fn local_part_dfa() -> Dfa {
    let cells = local_part_cells();
    let cell_count = cells.len();
    // Phases: 0 start, 1 dot-atom body, 2 dot-atom after dot,
    // 3 quoted body, 4 quoted after backslash, 5 quoted done.
    let mut builder = DfaBuilder::new(cell_count);
    let start = builder.state((0u8, 0u8), false);
    let mut cursor = 1usize;
    while cursor < builder.transitions.len() {
        let (phase, len) = builder.key_of(cursor);
        if len < 64 {
            for cell in 0..cell_count {
                if let Some(next_key) = local_part_step(phase, len, cell) {
                    let target = builder.state(
                        next_key,
                        matches!(next_key.0, 1 | 5) && next_key.1 >= 1,
                    );
                    builder.set(cursor, cell, target);
                }
            }
        }
        cursor += 1;
    }
    builder.build(cells, start)
}

/// Cells by index: 0 control, 1 space, 2 bang, 3 quote,
/// 4 hash/dollar/percent/ampersand/apostrophe, 5 parentheses,
/// 6 star/plus, 7 comma, 8 hyphen, 9 dot, 10 slash,
/// 11 digits, 12 colon/semicolon/less-than, 13 equals,
/// 14 greater-than, 15 question, 16 at-sign, 17 A-Z,
/// 18 left bracket, 19 backslash, 20 right bracket,
/// 21 caret/underscore/backtick, 22 a-z, 23 braces/pipe/tilde,
/// 24 DEL+non-ASCII low, 25 non-ASCII high.
fn local_part_cells() -> Vec<(u32, u32)> {
    vec![
        (0x00, 0x1F),
        (0x20, 0x20),
        (0x21, 0x21),
        (0x22, 0x22),
        (0x23, 0x27),
        (0x28, 0x29),
        (0x2A, 0x2B),
        (0x2C, 0x2C),
        (0x2D, 0x2D),
        (0x2E, 0x2E),
        (0x2F, 0x2F),
        (0x30, 0x39),
        (0x3A, 0x3C),
        (0x3D, 0x3D),
        (0x3E, 0x3E),
        (0x3F, 0x3F),
        (0x40, 0x40),
        (0x41, 0x5A),
        (0x5B, 0x5B),
        (0x5C, 0x5C),
        (0x5D, 0x5D),
        (0x5E, 0x60),
        (0x61, 0x7A),
        (0x7B, 0x7E),
        (0x7F, 0xD7FF),
        (0xE000, 0x0010_FFFF),
    ]
}

fn local_part_step(phase: u8, len: u8, cell: usize) -> Option<(u8, u8)> {
    const DOT: usize = 9;
    const QUOTE: usize = 3;
    const BACKSLASH: usize = 19;
    let is_atext =
        matches!(cell, 2 | 4 | 6 | 8 | 10 | 11 | 13 | 15 | 17 | 21 | 22 | 23);
    // Quoted text: printable ASCII except '"' and '\\'.
    let is_quoted_char =
        (1..=23).contains(&cell) && cell != QUOTE && cell != BACKSLASH;
    // Quoted-pair second char: space or printable ASCII.
    let is_pair_char = (1..=23).contains(&cell);
    match phase {
        0..=2 if is_atext => Some((1, len + 1)),
        0 if cell == QUOTE => Some((3, len + 1)),
        1 if cell == DOT => Some((2, len + 1)),
        3 if cell == QUOTE => Some((5, len + 1)),
        3 if cell == BACKSLASH => Some((4, len + 1)),
        3 if is_quoted_char => Some((3, len + 1)),
        4 if is_pair_char => Some((3, len + 1)),
        _ => None,
    }
}

fn email_dfa() -> Result<Dfa, TooBig> {
    let local = Nfa::from_dfa(&local_part_dfa());
    let domain = Nfa::from_dfa(&hostname_dfa())
        .alternate(
            lit("[")
                .concat(Nfa::from_dfa(&ipv4_dfa()?))
                .concat(lit("]")),
        )
        .alternate(
            lit("[IPv6:")
                .concat(Nfa::from_dfa(&ipv6_dfa()?))
                .concat(lit("]")),
        );
    dfa_of(&local.concat(lit("@")).concat(domain))
}

fn unreserved_class() -> CharClass {
    alnum_class().union(&CharClass::from_intervals(vec![
        (0x2D, 0x2D), // -
        (0x2E, 0x2E), // .
        (0x5F, 0x5F), // _
        (0x7E, 0x7E), // ~
    ]))
}

fn sub_delims_class() -> CharClass {
    CharClass::from_intervals(vec![
        (0x21, 0x21), // !
        (0x24, 0x24), // $
        (0x26, 0x27), // & '
        (0x28, 0x2A), // ( ) *
        (0x2B, 0x2B), // +
        (0x2C, 0x2C), // ,
        (0x3B, 0x3B), // ;
        (0x3D, 0x3D), // =
    ])
}

fn pct_encoded() -> Nfa {
    lit("%").concat(cls(hex_class())).concat(cls(hex_class()))
}

fn pchar() -> Nfa {
    cls(unreserved_class())
        .alternate(pct_encoded())
        .alternate(cls(sub_delims_class()))
        .alternate(lit(":"))
        .alternate(lit("@"))
}

fn segment() -> Nfa {
    pchar().star()
}

fn segment_nz() -> Nfa {
    pchar().plus()
}

fn segment_nz_nc() -> Nfa {
    cls(unreserved_class())
        .alternate(pct_encoded())
        .alternate(cls(sub_delims_class()))
        .alternate(lit("@"))
        .plus()
}

fn path_abempty() -> Nfa {
    lit("/").concat(segment()).star()
}

fn path_absolute() -> Nfa {
    lit("/").concat(
        segment_nz()
            .concat(lit("/").concat(segment()).star())
            .optional(),
    )
}

fn path_rootless() -> Nfa {
    segment_nz().concat(lit("/").concat(segment()).star())
}

fn path_noscheme() -> Nfa {
    segment_nz_nc().concat(lit("/").concat(segment()).star())
}

fn authority() -> Result<Nfa, TooBig> {
    let userinfo = cls(unreserved_class())
        .alternate(pct_encoded())
        .alternate(cls(sub_delims_class()))
        .alternate(lit(":"))
        .star()
        .concat(lit("@"));
    let ipv_future = lit("v")
        .concat(cls(hex_class()).plus())
        .concat(lit("."))
        .concat(
            cls(unreserved_class())
                .alternate(cls(sub_delims_class()))
                .alternate(lit(":"))
                .plus(),
        );
    let ip_literal = lit("[")
        .concat(Nfa::from_dfa(&ipv6_dfa()?).alternate(ipv_future))
        .concat(lit("]"));
    let reg_name = cls(unreserved_class())
        .alternate(pct_encoded())
        .alternate(cls(sub_delims_class()))
        .star();
    let host = ip_literal
        .alternate(Nfa::from_dfa(&ipv4_dfa()?))
        .alternate(reg_name);
    let port = lit(":").concat(cls(digit_class()).star());
    Ok(userinfo.optional().concat(host).concat(port.optional()))
}

fn query_or_fragment() -> Nfa {
    pchar().alternate(lit("/")).alternate(lit("?")).star()
}

fn uri_dfa(reference: bool) -> Result<Dfa, TooBig> {
    let scheme = cls(alpha_class()).concat(
        cls(alnum_class().union(&CharClass::from_intervals(vec![
            (0x2B, 0x2B),
            (0x2D, 0x2D),
            (0x2E, 0x2E),
        ])))
        .star(),
    );
    let hier = lit("//")
        .concat(authority()?)
        .concat(path_abempty())
        .alternate(path_absolute())
        .alternate(path_rootless())
        .alternate(Nfa::epsilon());
    let absolute = scheme
        .concat(lit(":"))
        .concat(hier)
        .concat(lit("?").concat(query_or_fragment()).optional());
    let nfa = if reference {
        let relative = lit("//")
            .concat(authority()?)
            .concat(path_abempty())
            .alternate(path_absolute())
            .alternate(path_noscheme())
            .alternate(Nfa::epsilon())
            .concat(lit("?").concat(query_or_fragment()).optional());
        absolute
            .alternate(relative)
            .concat(lit("#").concat(query_or_fragment()).optional())
    } else {
        absolute.concat(lit("#").concat(query_or_fragment()).optional())
    };
    dfa_of(&nfa)
}

fn uri_template_dfa() -> Result<Dfa, TooBig> {
    let varchar = cls(alnum_class())
        .alternate(lit("_"))
        .alternate(pct_encoded());
    let varname = varchar
        .clone()
        .plus()
        .concat(lit(".").concat(varchar.plus()).star());
    let modifier = lit(":")
        .concat(
            cls(CharClass::range('1', '9'))
                .concat(cls(digit_class()).repeat(0, Some(3))),
        )
        .alternate(lit("*"))
        .optional();
    let varspec = varname.concat(modifier);
    let op = cls(CharClass::from_intervals(vec![
        (0x21, 0x21), // !
        (0x23, 0x23), // #
        (0x24, 0x24), // $
        (0x26, 0x26), // &
        (0x2B, 0x2B), // +
        (0x2C, 0x2C), // ,
        (0x2E, 0x2E), // .
        (0x2F, 0x2F), // /
        (0x3B, 0x3B), // ;
        (0x3D, 0x3D), // =
        (0x3F, 0x3F), // ?
        (0x40, 0x40), // @
        (0x7C, 0x7C), // |
    ]))
    .optional();
    let expression = lit("{")
        .concat(op)
        .concat(varspec.clone())
        .concat(lit(",").concat(varspec).star())
        .concat(lit("}"));
    let literal_class = CharClass::from_intervals(vec![
        (0x21, 0x21),
        (0x23, 0x24),
        (0x26, 0x26),
        (0x28, 0x3B),
        (0x3D, 0x3D),
        (0x3F, 0x5B),
        (0x5D, 0x5D),
        (0x5F, 0x5F),
        (0x61, 0x7A),
        (0x7E, 0x7E),
        (0xA0, 0xD7FF),
        (0xE000, 0x0010_FFFF),
    ]);
    let literal = cls(literal_class).alternate(pct_encoded());
    dfa_of(&literal.alternate(expression).star())
}

fn json_pointer_dfa() -> Result<Dfa, TooBig> {
    let unescaped = CharClass::from_intervals(vec![
        (0x00, 0x2E),
        (0x30, 0x7D),
        (0x7F, 0xD7FF),
        (0xE000, 0x0010_FFFF),
    ]);
    let reference_token = cls(unescaped)
        .alternate(lit("~0"))
        .alternate(lit("~1"))
        .star();
    dfa_of(&lit("/").concat(reference_token).star())
}

fn relative_json_pointer_dfa() -> Result<Dfa, TooBig> {
    let index = lit("0").alternate(
        cls(CharClass::range('1', '9')).concat(cls(digit_class()).star()),
    );
    let pointer = Nfa::from_dfa(&json_pointer_dfa()?);
    dfa_of(&index.concat(lit("#").alternate(pointer)))
}

fn duration_dfa() -> Result<Dfa, TooBig> {
    let number = cls(digit_class()).plus();
    let second = number.clone().concat(lit("S"));
    let minute = number.clone().concat(lit("M"));
    let hour = number.clone().concat(lit("H"));
    let time = lit("T").concat(
        hour.concat(
            minute.clone().concat(second.clone().optional()).optional(),
        )
        .alternate(minute.concat(second.clone().optional()))
        .alternate(second),
    );
    let day = number.clone().concat(lit("D"));
    let month = number.clone().concat(lit("M"));
    let year = number.clone().concat(lit("Y"));
    let date = year
        .concat(month.clone().concat(day.clone().optional()).optional())
        .alternate(month.concat(day.clone().optional()))
        .alternate(day);
    let week = number.concat(lit("W"));
    dfa_of(
        &lit("P").concat(
            date.concat(time.clone().optional())
                .alternate(time)
                .alternate(week),
        ),
    )
}

/// Date-builder phases: year (position, value mod 400), month
/// (leap year, position, value), day (days in month, position,
/// value), done.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DatePhase {
    Year(u8, u16),
    Month(bool, u8, u8),
    Day(u8, u8, u8),
    Done,
}

/// Calendar-valid date DFA (RFC 3339 full-date).
fn date_dfa() -> Dfa {
    let cells = digit_cells();
    let cell_count = cells.len();
    let digit_cell = |d: u32| 3 + usize::try_from(d).expect("digit");
    let hyphen_cell = 1usize;
    let mut builder = DfaBuilder::new(cell_count);
    let start = builder.state(DatePhase::Year(0, 0), false);
    let mut cursor = 1usize;
    while cursor < builder.transitions.len() {
        let phase = builder.key_of(cursor);
        match phase {
            DatePhase::Year(pos, modulo) => {
                if pos < 4 {
                    for d in 0..10u32 {
                        let next_mod = (u32::from(modulo) * 10 + d) % 400;
                        let next = builder.state(
                            DatePhase::Year(
                                pos + 1,
                                u16::try_from(next_mod).expect("mod"),
                            ),
                            false,
                        );
                        builder.set(cursor, digit_cell(d), next);
                    }
                } else {
                    let leap =
                        modulo % 4 == 0 && (modulo % 100 != 0 || modulo == 0);
                    let next =
                        builder.state(DatePhase::Month(leap, 0, 0), false);
                    builder.set(cursor, hyphen_cell, next);
                }
            }
            DatePhase::Month(leap, pos, value) => {
                if pos < 2 {
                    for d in 0..10u32 {
                        let next_value =
                            value * 10 + u8::try_from(d).expect("digit");
                        if pos == 1 && !(1..=12).contains(&next_value) {
                            continue;
                        }
                        let next = builder.state(
                            DatePhase::Month(leap, pos + 1, next_value),
                            false,
                        );
                        builder.set(cursor, digit_cell(d), next);
                    }
                } else {
                    let days = match value {
                        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                        4 | 6 | 9 | 11 => 30,
                        _ => {
                            if leap {
                                29
                            } else {
                                28
                            }
                        }
                    };
                    let next = builder.state(DatePhase::Day(days, 0, 0), false);
                    builder.set(cursor, hyphen_cell, next);
                }
            }
            DatePhase::Day(days, pos, value) => {
                if pos < 2 {
                    for d in 0..10u32 {
                        let next_value =
                            value * 10 + u8::try_from(d).expect("digit");
                        if pos == 1 && !(1..=days).contains(&next_value) {
                            continue;
                        }
                        let (next, accepting) = if pos == 1 {
                            (DatePhase::Done, true)
                        } else {
                            (DatePhase::Day(days, pos + 1, next_value), false)
                        };
                        let target = builder.state(next, accepting);
                        builder.set(cursor, digit_cell(d), target);
                    }
                }
            }
            DatePhase::Done => {}
        }
        cursor += 1;
    }
    builder.build(cells, start)
}

fn time_dfa() -> Result<Dfa, TooBig> {
    let hour = Nfa::from_dfa(&number_range_dfa(0, 23, 2));
    let minute = Nfa::from_dfa(&number_range_dfa(0, 59, 2));
    let second = Nfa::from_dfa(&number_range_dfa(0, 60, 2));
    let fraction = lit(".").concat(cls(digit_class()).plus());
    let offset = cls(CharClass::single('Z').union(&CharClass::single('z')))
        .alternate(
            cls(CharClass::single('+').union(&CharClass::single('-')))
                .concat(hour.clone())
                .concat(lit(":"))
                .concat(minute.clone()),
        );
    dfa_of(
        &hour
            .concat(lit(":"))
            .concat(minute)
            .concat(lit(":"))
            .concat(second)
            .concat(fraction.optional())
            .concat(offset),
    )
}

fn date_time_dfa() -> Result<Dfa, TooBig> {
    dfa_of(
        &Nfa::from_dfa(&date_dfa())
            .concat(cls(CharClass::single('T').union(&CharClass::single('t'))))
            .concat(Nfa::from_dfa(&time_dfa()?)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(format: &str, text: &str) -> bool {
        format_dfa(format)
            .expect("build")
            .expect("known")
            .accepts(text)
    }

    #[test]
    fn uuid_forms() {
        assert!(accepts("uuid", "550e8400-e29b-41d4-a716-446655440000"));
        assert!(accepts("uuid", "550E8400-E29B-41D4-A716-446655440000"));
        assert!(!accepts("uuid", "550E8400E29B41D4A716446655440000"));
        assert!(!accepts("uuid", "550e8400-e29b-41d4-a716"));
        assert!(!accepts("uuid", "not-a-uuid"));
    }

    #[test]
    fn ipv4_and_ipv6() {
        assert!(accepts("ipv4", "192.168.0.1"));
        assert!(!accepts("ipv4", "256.1.1.1"));
        assert!(!accepts("ipv4", "01.2.3.4"));
        assert!(accepts("ipv6", "::1"));
        assert!(accepts("ipv6", "::"));
        assert!(accepts("ipv6", "2001:db8::1"));
        assert!(accepts("ipv6", "::ffff:192.168.0.1"));
        assert!(accepts("ipv6", "1:2:3:4:5:6:7:8"));
        assert!(!accepts("ipv6", "1:2:3:4:5:6:7:8:9"));
        assert!(!accepts("ipv6", "1::2::3"));
        assert!(!accepts("ipv6", ":1:2:3:4:5:6:7:8"));
    }

    #[test]
    fn hostname_rules() {
        assert!(accepts("hostname", "example.com"));
        assert!(accepts("hostname", "a-b.example"));
        assert!(!accepts("hostname", "example.com."));
        assert!(!accepts("hostname", "-bad.example"));
        assert!(!accepts("hostname", "bad-.example"));
        assert!(!accepts("hostname", "a..b"));
        assert!(!accepts("hostname", ""));
        let long_label = "a".repeat(64);
        assert!(!accepts("hostname", &long_label));
    }

    #[test]
    fn email_rules() {
        assert!(accepts("email", "user@example.com"));
        assert!(accepts("email", "first.last+tag@sub.example.co"));
        assert!(accepts("email", "\"quoted string\"@example.com"));
        assert!(accepts("email", "user@[192.168.0.1]"));
        assert!(!accepts("email", "user@"));
        assert!(!accepts("email", "@example.com"));
        assert!(!accepts("email", "user..name@example.com"));
        assert!(!accepts("email", "user name@example.com"));
    }

    #[test]
    fn dates_and_times() {
        assert!(accepts("date", "2024-02-29"));
        assert!(!accepts("date", "2023-02-29"));
        assert!(!accepts("date", "1900-02-29"));
        assert!(accepts("date", "2000-02-29"));
        assert!(!accepts("date", "2024-13-01"));
        assert!(!accepts("date", "2024-04-31"));
        assert!(accepts("time", "23:59:60Z"));
        assert!(accepts("time", "00:00:00.5+05:30"));
        assert!(!accepts("time", "24:00:00Z"));
        assert!(!accepts("time", "12:00:00"));
        assert!(accepts("date-time", "2024-01-15T08:30:00Z"));
        assert!(accepts("date-time", "2024-01-15t08:30:00z"));
        assert!(!accepts("date-time", "2024-01-15 08:30:00Z"));
    }

    #[test]
    fn uris_and_pointers() {
        assert!(accepts("uri", "https://example.com/path?q=1"));
        assert!(accepts("uri", "urn:isbn:0451450523"));
        assert!(!accepts("uri", "/relative/path"));
        assert!(accepts("uri", "https://example.com/#frag"));
        assert!(accepts("uri-reference", "/relative/path#frag"));
        assert!(accepts("uri-reference", ""));
        assert!(accepts("json-pointer", "/foo/0/bar"));
        assert!(accepts("json-pointer", ""));
        assert!(!accepts("json-pointer", "foo"));
        assert!(!accepts("json-pointer", "/foo~2"));
        assert!(accepts("relative-json-pointer", "0#"));
        assert!(accepts("relative-json-pointer", "2/foo"));
        assert!(!accepts("relative-json-pointer", "01/foo"));
    }

    #[test]
    fn durations() {
        assert!(accepts("duration", "P1Y2M3DT4H5M6S"));
        assert!(accepts("duration", "P2W"));
        assert!(!accepts("duration", "PT0.5S"));
        assert!(!accepts("duration", "P"));
        assert!(!accepts("duration", "P1D2Y"));
        assert!(!accepts("duration", "PT"));
    }
}
