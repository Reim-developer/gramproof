//! ECMA-262 regular expression subset compiler.
//!
//! JSON Schema `pattern` values are ECMA-262 regular expressions
//! with unanchored search semantics. This module compiles a
//! declared subset of ECMA-262 to DFAs:
//!
//! * literals and `.` (any character except line terminators);
//! * character classes with ranges and negation;
//! * escapes `\d \D \s \S \w \W`, `\n \r \t \v \f \0`, `\xHH`,
//!   `\uHHHH`, `\u{...}`, `\cX`, and escaped punctuation;
//! * groups `(...)`, `(?:...)`, and named groups;
//! * quantifiers `* + ? {n} {n,} {n,m}` including lazy forms
//!   (laziness does not change the language);
//! * alternation `|`;
//! * anchors `^` and `$` at the start or end of a top-level
//!   alternation branch.
//!
//! Anything else (backreferences, lookaround, word boundaries,
//! Unicode property escapes, nested anchors, class set operations)
//! yields [`PatternError::Unsupported`], which the checker turns
//! into an INCONCLUSIVE verdict rather than a guess.

use crate::charclass::CharClass;
use crate::dfa::{Dfa, Nfa, TooBig, DEFAULT_STATE_CAP};

/// Maximum repetition bound accepted in `{n,m}` quantifiers.
const MAX_REPEAT: u32 = 1_000;

/// Why a pattern cannot be compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternError {
    /// The pattern uses a construct outside the declared subset.
    Unsupported(String),
    /// The pattern is not a well-formed regular expression.
    Invalid(String),
    /// The compiled automaton exceeds the state cap.
    TooBig,
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(what) => {
                write!(f, "unsupported pattern construct: {what}")
            }
            Self::Invalid(what) => write!(f, "invalid pattern: {what}"),
            Self::TooBig => write!(f, "pattern automaton too large"),
        }
    }
}

impl std::error::Error for PatternError {}

impl From<TooBig> for PatternError {
    fn from(_: TooBig) -> Self {
        Self::TooBig
    }
}

/// A compiled pattern: the set of strings it matches under JSON
/// Schema search semantics.
#[derive(Clone, Debug)]
pub struct CompiledPattern {
    /// DFA accepting exactly the strings matched by the pattern
    /// (search semantics applied).
    pub dfa: Dfa,
    /// True when every top-level branch is start-anchored.
    pub anchored_start: bool,
    /// True when every top-level branch is end-anchored.
    pub anchored_end: bool,
    /// True when the pattern text contains a byte outside the
    /// printable ASCII range `0x20..=0x7E`.
    pub has_non_ascii: bool,
}

/// Which characters `.` excludes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DotMode {
    /// ECMA-262: excludes LF, CR, U+2028, and U+2029.
    Ecma,
    /// Excludes only LF and CR (GBNF converter semantics).
    LineTerminatorsOnly,
}

/// Compiles a JSON Schema pattern to a DFA with search semantics.
///
/// # Errors
/// Returns [`PatternError`] for constructs outside the subset,
/// malformed patterns, or automata exceeding the state cap.
pub fn compile_pattern(pattern: &str) -> Result<CompiledPattern, PatternError> {
    compile_pattern_mode(pattern, DotMode::Ecma)
}

/// Compiles a pattern with an explicit dot semantics.
///
/// # Errors
/// Returns [`PatternError`] for constructs outside the subset,
/// malformed patterns, or automata exceeding the state cap.
pub fn compile_pattern_mode(
    pattern: &str,
    dot_mode: DotMode,
) -> Result<CompiledPattern, PatternError> {
    let mut parser = Parser {
        chars: pattern.chars().collect(),
        pos: 0,
        dot_mode,
    };
    let branches = parser.parse_top_level()?;
    if parser.pos != parser.chars.len() {
        return Err(PatternError::Invalid(
            "unexpected trailing input".to_owned(),
        ));
    }
    let anchored_start = branches.iter().all(|branch| branch.anchored_start);
    let anchored_end = branches.iter().all(|branch| branch.anchored_end);
    let mut combined = Nfa::empty();
    for branch in branches {
        let mut nfa = branch.nfa;
        if !branch.anchored_start {
            nfa = Nfa::class(CharClass::any()).star().concat(nfa);
        }
        if !branch.anchored_end {
            nfa = nfa.concat(Nfa::class(CharClass::any()).star());
        }
        combined = combined.alternate(nfa);
    }
    Ok(CompiledPattern {
        dfa: combined.to_dfa(DEFAULT_STATE_CAP)?,
        anchored_start,
        anchored_end,
        has_non_ascii: pattern.bytes().any(|b| !(0x20..=0x7E).contains(&b)),
    })
}

struct Branch {
    nfa: Nfa,
    anchored_start: bool,
    anchored_end: bool,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    dot_mode: DotMode,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: char) -> Result<(), PatternError> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(PatternError::Invalid(format!(
                "expected {expected:?} at position {}",
                self.pos
            )))
        }
    }

    fn parse_top_level(&mut self) -> Result<Vec<Branch>, PatternError> {
        let mut branches = Vec::new();
        loop {
            let anchored_start = self.eat('^');
            let nfa = self.parse_alternation_body(true)?;
            let anchored_end = self.eat('$');
            branches.push(Branch {
                nfa,
                anchored_start,
                anchored_end,
            });
            if !self.eat('|') {
                break;
            }
        }
        Ok(branches)
    }

    /// Parses `concat ('|' concat)*` until `)` or end of input.
    /// At top level, `|` separates branches handled by the caller,
    /// so the body stops before `|` and `$`.
    fn parse_alternation_body(
        &mut self,
        top_level: bool,
    ) -> Result<Nfa, PatternError> {
        let mut result = self.parse_concat(top_level)?;
        if top_level {
            return Ok(result);
        }
        while self.eat('|') {
            let branch = self.parse_concat(false)?;
            result = result.alternate(branch);
        }
        Ok(result)
    }

    fn parse_concat(&mut self, top_level: bool) -> Result<Nfa, PatternError> {
        let mut result = Nfa::epsilon();
        loop {
            match self.peek() {
                None | Some(')' | '|') => break,
                Some('$') if top_level => break,
                Some('^' | '$') => {
                    return Err(PatternError::Unsupported(
                        "anchor not at branch boundary".to_owned(),
                    ));
                }
                _ => {}
            }
            let atom = self.parse_atom()?;
            let atom = self.parse_quantifiers(atom)?;
            result = result.concat(atom);
        }
        Ok(result)
    }

    fn parse_quantifiers(
        &mut self,
        mut atom: Nfa,
    ) -> Result<Nfa, PatternError> {
        loop {
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    atom = atom.star();
                }
                Some('+') => {
                    self.pos += 1;
                    atom = atom.plus();
                }
                Some('?') => {
                    self.pos += 1;
                    atom = atom.optional();
                }
                Some('{') => {
                    let saved = self.pos;
                    if let Some((min, max)) = self.parse_brace_quantifier()? {
                        atom = atom.repeat(min, max);
                    } else {
                        // Not a quantifier: `{` is a literal.
                        self.pos = saved;
                        break;
                    }
                }
                _ => break,
            }
            // Lazy marker: no language effect.
            self.eat('?');
        }
        Ok(atom)
    }

    fn parse_brace_quantifier(
        &mut self,
    ) -> Result<Option<(u32, Option<u32>)>, PatternError> {
        debug_assert_eq!(self.peek(), Some('{'));
        let mut i = self.pos + 1;
        let read_number = |chars: &[char], i: &mut usize| -> Option<u32> {
            let start = *i;
            let mut value: u64 = 0;
            while *i < chars.len() && chars[*i].is_ascii_digit() {
                value = value * 10 + u64::from(chars[*i] as u32 - '0' as u32);
                if value > u64::from(MAX_REPEAT) {
                    return Some(MAX_REPEAT + 1);
                }
                *i += 1;
            }
            if *i == start {
                None
            } else {
                u32::try_from(value).ok()
            }
        };
        let Some(min) = read_number(&self.chars, &mut i) else {
            return Ok(None);
        };
        let max = if self.chars.get(i) == Some(&',') {
            i += 1;
            read_number(&self.chars, &mut i)
        } else {
            Some(min)
        };
        if self.chars.get(i) != Some(&'}') {
            return Ok(None);
        }
        self.pos = i + 1;
        if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT) {
            return Err(PatternError::Unsupported(format!(
                "repetition bound above {MAX_REPEAT}"
            )));
        }
        if let Some(max) = max {
            if max < min {
                return Err(PatternError::Invalid(
                    "repetition range out of order".to_owned(),
                ));
            }
        }
        Ok(Some((min, max)))
    }

    fn parse_atom(&mut self) -> Result<Nfa, PatternError> {
        match self.bump() {
            Some('.') => Ok(Nfa::class(dot_class(self.dot_mode))),
            Some('[') => {
                let class = self.parse_class()?;
                Ok(Nfa::class(class))
            }
            Some('(') => self.parse_group(),
            Some('\\') => {
                let class = self.parse_escape(false)?;
                Ok(Nfa::class(class))
            }
            Some(c @ ('*' | '+' | '?')) => Err(PatternError::Invalid(format!(
                "quantifier {c:?} has nothing to repeat"
            ))),
            Some(c) => Ok(Nfa::class(CharClass::single(c))),
            None => Err(PatternError::Invalid(
                "unexpected end of pattern".to_owned(),
            )),
        }
    }

    fn parse_group(&mut self) -> Result<Nfa, PatternError> {
        if self.eat('?') {
            match self.bump() {
                Some(':') => {}
                Some('<') => {
                    // Named group (?<name>...) or lookbehind.
                    if matches!(self.peek(), Some('=' | '!')) {
                        return Err(PatternError::Unsupported(
                            "lookbehind".to_owned(),
                        ));
                    }
                    self.parse_group_name('>')?;
                }
                Some('\'') => {
                    self.parse_group_name('\'')?;
                }
                Some('=' | '!') => {
                    return Err(PatternError::Unsupported(
                        "lookahead".to_owned(),
                    ));
                }
                _ => {
                    return Err(PatternError::Unsupported(
                        "group construct".to_owned(),
                    ));
                }
            }
        }
        let inner = self.parse_alternation_body(false)?;
        self.expect(')')?;
        Ok(inner)
    }

    fn parse_group_name(
        &mut self,
        terminator: char,
    ) -> Result<(), PatternError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == terminator {
                if self.pos == start {
                    return Err(PatternError::Invalid(
                        "empty group name".to_owned(),
                    ));
                }
                self.pos += 1;
                return Ok(());
            }
            self.pos += 1;
        }
        Err(PatternError::Invalid("unterminated group name".to_owned()))
    }

    fn parse_class(&mut self) -> Result<CharClass, PatternError> {
        let negated = self.eat('^');
        let mut class = CharClass::empty();
        let mut first = true;
        loop {
            match self.peek() {
                None => {
                    return Err(PatternError::Invalid(
                        "unterminated character class".to_owned(),
                    ));
                }
                Some(']') if !first => {
                    self.pos += 1;
                    break;
                }
                Some('[') => {
                    return Err(PatternError::Unsupported(
                        "nested character class".to_owned(),
                    ));
                }
                _ => {}
            }
            first = false;
            let lo = self.parse_class_item()?;
            // Range form: item '-' item, where '-' is not last.
            if self.peek() == Some('-')
                && self.peek_at(1).is_some_and(|c| c != ']')
            {
                self.pos += 1;
                let hi = self.parse_class_item()?;
                match (lo, hi) {
                    (ClassItem::Char(lo), ClassItem::Char(hi)) => {
                        if lo > hi {
                            return Err(PatternError::Invalid(
                                "class range out of order".to_owned(),
                            ));
                        }
                        class = class.union(&CharClass::range(lo, hi));
                    }
                    _ => {
                        return Err(PatternError::Invalid(
                            "class escape as range endpoint".to_owned(),
                        ));
                    }
                }
            } else {
                match lo {
                    ClassItem::Char(c) => {
                        class = class.union(&CharClass::single(c));
                    }
                    ClassItem::Class(item) => {
                        class = class.union(&item);
                    }
                }
            }
        }
        Ok(if negated { class.complement() } else { class })
    }

    fn parse_class_item(&mut self) -> Result<ClassItem, PatternError> {
        match self.bump() {
            Some('\\') => match self.peek() {
                Some('d' | 'D' | 's' | 'S' | 'w' | 'W') => {
                    Ok(ClassItem::Class(self.parse_escape(true)?))
                }
                Some('b') => {
                    self.pos += 1;
                    Ok(ClassItem::Char('\u{0008}'))
                }
                _ => {
                    let class = self.parse_escape(true)?;
                    Ok(single_char(&class)
                        .map_or(ClassItem::Class(class), ClassItem::Char))
                }
            },
            Some(c) => Ok(ClassItem::Char(c)),
            None => Err(PatternError::Invalid(
                "unterminated character class".to_owned(),
            )),
        }
    }

    fn parse_escape(
        &mut self,
        in_class: bool,
    ) -> Result<CharClass, PatternError> {
        let c = self.bump().ok_or_else(|| {
            PatternError::Invalid("trailing backslash".to_owned())
        })?;
        let class = match c {
            'd' => digit_class(),
            'D' => digit_class().complement(),
            's' => space_class(),
            'S' => space_class().complement(),
            'w' => word_class(),
            'W' => word_class().complement(),
            'n' => CharClass::single('\n'),
            'r' => CharClass::single('\r'),
            't' => CharClass::single('\t'),
            'v' => CharClass::single('\u{000B}'),
            'f' => CharClass::single('\u{000C}'),
            '0' => {
                if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    return Err(PatternError::Unsupported(
                        "octal escape".to_owned(),
                    ));
                }
                CharClass::single('\0')
            }
            'x' => CharClass::single(self.parse_hex(2)?),
            'u' => CharClass::single(self.parse_unicode_escape()?),
            'c' => {
                let letter = self.bump().ok_or_else(|| {
                    PatternError::Invalid(
                        "incomplete control escape".to_owned(),
                    )
                })?;
                if !letter.is_ascii_alphabetic() {
                    return Err(PatternError::Invalid(
                        "control escape needs a letter".to_owned(),
                    ));
                }
                let value = (letter as u32) % 32;
                CharClass::single(
                    char::from_u32(value).expect("control scalar"),
                )
            }
            'b' | 'B' if !in_class => {
                return Err(PatternError::Unsupported(
                    "word boundary assertion".to_owned(),
                ));
            }
            '1'..='9' => {
                return Err(PatternError::Unsupported(
                    "backreference".to_owned(),
                ));
            }
            'k' => {
                return Err(PatternError::Unsupported(
                    "named backreference".to_owned(),
                ));
            }
            'p' | 'P' => {
                return Err(PatternError::Unsupported(
                    "unicode property escape".to_owned(),
                ));
            }
            c if c.is_ascii_punctuation() || c == ' ' => CharClass::single(c),
            c => {
                return Err(PatternError::Unsupported(format!("escape \\{c}")));
            }
        };
        Ok(class)
    }

    fn parse_hex(&mut self, digits: usize) -> Result<char, PatternError> {
        let mut value: u32 = 0;
        for _ in 0..digits {
            let c = self.bump().ok_or_else(|| {
                PatternError::Invalid("short hex escape".to_owned())
            })?;
            let digit = c.to_digit(16).ok_or_else(|| {
                PatternError::Invalid("bad hex digit".to_owned())
            })?;
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or_else(|| {
            PatternError::Unsupported("surrogate in unicode escape".to_owned())
        })
    }

    fn parse_unicode_escape(&mut self) -> Result<char, PatternError> {
        if self.eat('{') {
            let mut value: u32 = 0;
            let mut count = 0usize;
            loop {
                let c = self.bump().ok_or_else(|| {
                    PatternError::Invalid(
                        "unterminated unicode escape".to_owned(),
                    )
                })?;
                if c == '}' {
                    break;
                }
                let digit = c.to_digit(16).ok_or_else(|| {
                    PatternError::Invalid("bad hex digit".to_owned())
                })?;
                value = value
                    .checked_mul(16)
                    .and_then(|v| v.checked_add(digit))
                    .ok_or_else(|| {
                        PatternError::Invalid(
                            "unicode escape out of range".to_owned(),
                        )
                    })?;
                count += 1;
            }
            if count == 0 {
                return Err(PatternError::Invalid(
                    "empty unicode escape".to_owned(),
                ));
            }
            return char::from_u32(value).ok_or_else(|| {
                PatternError::Unsupported(
                    "surrogate in unicode escape".to_owned(),
                )
            });
        }
        self.parse_hex(4)
    }
}

enum ClassItem {
    Char(char),
    Class(CharClass),
}

fn single_char(class: &CharClass) -> Option<char> {
    match class.intervals() {
        [(lo, hi)] if lo == hi => char::from_u32(*lo),
        _ => None,
    }
}

/// The `.` class for a dot mode.
fn dot_class(mode: DotMode) -> CharClass {
    let terminators = match mode {
        DotMode::Ecma => CharClass::from_intervals(vec![
            (0x0A, 0x0A),
            (0x0D, 0x0D),
            (0x2028, 0x2029),
        ]),
        DotMode::LineTerminatorsOnly => {
            CharClass::from_intervals(vec![(0x0A, 0x0A), (0x0D, 0x0D)])
        }
    };
    terminators.complement()
}

fn digit_class() -> CharClass {
    CharClass::range('0', '9')
}

fn word_class() -> CharClass {
    CharClass::range('a', 'z')
        .union(&CharClass::range('A', 'Z'))
        .union(&digit_class())
        .union(&CharClass::single('_'))
}

/// ECMA-262 `\s`: `WhiteSpace` plus `LineTerminator`.
fn space_class() -> CharClass {
    CharClass::from_intervals(vec![
        (0x09, 0x0D),
        (0x20, 0x20),
        (0xA0, 0xA0),
        (0x1680, 0x1680),
        (0x2000, 0x200A),
        (0x2028, 0x2029),
        (0x202F, 0x202F),
        (0x205F, 0x205F),
        (0x3000, 0x3000),
        (0xFEFF, 0xFEFF),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(pattern: &str, text: &str) -> bool {
        compile_pattern(pattern).expect("compile").dfa.accepts(text)
    }

    #[test]
    fn search_semantics() {
        assert!(accepts("b", "abc"));
        assert!(accepts("^b", "bcd"));
        assert!(!accepts("^b", "abc"));
        assert!(accepts("b$", "ab"));
        assert!(!accepts("b$", "abc"));
        assert!(accepts("", "anything"));
    }

    #[test]
    fn classes_and_quantifiers() {
        assert!(accepts("^[A-Z][0-9]{2,4}$", "A123"));
        assert!(!accepts("^[A-Z][0-9]{2,4}$", "A1"));
        assert!(!accepts("^[A-Z][0-9]{2,4}$", "A12345"));
        assert!(accepts("^[^0-9]+$", "abc"));
        assert!(!accepts("^[^0-9]+$", "ab1"));
        assert!(accepts("^(ab|cd)+$", "abcdab"));
    }

    #[test]
    fn dot_excludes_line_terminators() {
        assert!(accepts("^.$", "x"));
        assert!(!accepts("^.$", "\n"));
        assert!(!accepts("^.$", "\u{2028}"));
    }

    #[test]
    fn escapes() {
        assert!(accepts("^\\d{3}$", "123"));
        assert!(accepts("^\\s$", "\u{00A0}"));
        assert!(accepts("^\\u{1F600}$", "\u{1F600}"));
        assert!(accepts("^a\\.b$", "a.b"));
        assert!(!accepts("^a\\.b$", "axb"));
    }

    #[test]
    fn unsupported_constructs() {
        for pattern in ["(a)\\1", "(?=a)b", "\\bfoo", "\\p{L}+", "a^b"] {
            assert!(
                matches!(
                    compile_pattern(pattern),
                    Err(PatternError::Unsupported(_))
                ),
                "pattern {pattern}"
            );
        }
    }

    #[test]
    fn brace_literal_fallback() {
        assert!(accepts("^a{b}$", "a{b}"));
        assert!(accepts("^a{2}$", "aa"));
    }
}
