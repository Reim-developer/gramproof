//! Sets of JSON numbers as exact rational interval unions.
//!
//! A number set is a union of terms. Each term is a union of atoms
//! (interval × mode, where mode distinguishes all numbers,
//! integers, and non-integers) plus optional significant-digit
//! constraints used to model backend digit caps. All arithmetic is
//! exact; witnesses are finite decimals by construction.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed};

use crate::rational;

/// An interval endpoint with its inclusivity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    /// The endpoint value.
    pub value: BigRational,
    /// True when the endpoint itself belongs to the interval.
    pub inclusive: bool,
}

impl Bound {
    /// An inclusive bound.
    #[must_use]
    pub const fn inclusive(value: BigRational) -> Self {
        Self {
            value,
            inclusive: true,
        }
    }

    /// An exclusive bound.
    #[must_use]
    pub const fn exclusive(value: BigRational) -> Self {
        Self {
            value,
            inclusive: false,
        }
    }
}

/// Which numbers of an interval an atom admits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// All numbers.
    Any,
    /// Integers only.
    Int,
    /// Non-integers only.
    NonInt,
}

impl Mode {
    fn admits(self, value: &BigRational) -> bool {
        match self {
            Self::Any => true,
            Self::Int => rational::is_integer(value),
            Self::NonInt => !rational::is_integer(value),
        }
    }

    fn union(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Any, _) | (_, Self::Any) => Some(Self::Any),
            (Self::Int, Self::NonInt) | (Self::NonInt, Self::Int) => {
                Some(Self::Any)
            }
            (a, b) if a == b => Some(a),
            _ => None,
        }
    }

    fn intersect(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Any, b) => Some(b),
            (a, Self::Any) => Some(a),
            (a, b) if a == b => Some(a),
            _ => None,
        }
    }

    const fn complement(self) -> Option<Self> {
        match self {
            Self::Any => None,
            Self::Int => Some(Self::NonInt),
            Self::NonInt => Some(Self::Int),
        }
    }
}

/// One interval × mode atom.
#[derive(Clone, Debug, PartialEq, Eq)]
struct NumAtom {
    lo: Option<Bound>,
    hi: Option<Bound>,
    mode: Mode,
}

impl NumAtom {
    const fn any() -> Self {
        Self {
            lo: None,
            hi: None,
            mode: Mode::Any,
        }
    }

    fn contains(&self, value: &BigRational) -> bool {
        if let Some(lo) = &self.lo {
            if value < &lo.value || (value == &lo.value && !lo.inclusive) {
                return false;
            }
        }
        if let Some(hi) = &self.hi {
            if value > &hi.value || (value == &hi.value && !hi.inclusive) {
                return false;
            }
        }
        self.mode.admits(value)
    }

    fn is_empty(&self) -> bool {
        match (&self.lo, &self.hi) {
            (Some(lo), Some(hi)) => {
                if lo.value > hi.value {
                    return true;
                }
                if lo.value == hi.value {
                    return !(lo.inclusive
                        && hi.inclusive
                        && self.mode.admits(&lo.value));
                }
                match self.mode {
                    Mode::Any | Mode::NonInt => false,
                    Mode::Int => {
                        let candidate = smallest_int_at_least(lo);
                        !self.contains(&BigRational::from_integer(candidate))
                    }
                }
            }
            (Some(_lo), None) => false,
            (None, Some(_) | None) => false,
        }
    }
}

fn smallest_int_at_least(bound: &Bound) -> BigInt {
    if bound.inclusive {
        rational::ceil(&bound.value)
    } else {
        rational::floor(&bound.value) + BigInt::one()
    }
}

fn largest_int_at_most(bound: &Bound) -> BigInt {
    if bound.inclusive {
        rational::floor(&bound.value)
    } else {
        rational::ceil(&bound.value) - BigInt::one()
    }
}

/// One union term: atoms plus significant-digit constraints.
#[derive(Clone, Debug)]
struct NumTerm {
    atoms: Vec<NumAtom>,
    sig_cap: Option<u32>,
    sig_min: Option<u32>,
}

impl NumTerm {
    fn contains(&self, value: &BigRational) -> bool {
        if !self.atoms.iter().any(|atom| atom.contains(value)) {
            return false;
        }
        sig_ok(value, self.sig_cap, self.sig_min)
    }

    fn witness(&self) -> Option<BigRational> {
        let mut best: Option<(usize, String, BigRational)> = None;
        for atom in &self.atoms {
            for candidate in atom_candidates(atom, self.sig_cap, self.sig_min) {
                if !self.contains(&candidate) {
                    continue;
                }
                let Some(text) = rational::to_decimal_string(&candidate) else {
                    continue;
                };
                let key = (text.len(), text);
                if best
                    .as_ref()
                    .is_none_or(|(len, text, _)| (key.0, &key.1) < (*len, text))
                {
                    best = Some((key.0, key.1, candidate));
                }
            }
        }
        best.map(|(_, _, value)| value)
    }

    /// Emptiness by early-exit candidate scan: the candidate
    /// generation is complete for emptiness, so the first
    /// valid candidate decides non-emptiness without scoring
    /// every candidate's serialization.
    fn is_empty(&self) -> bool {
        !self.atoms.iter().any(|atom| {
            atom_candidates(atom, self.sig_cap, self.sig_min)
                .iter()
                .any(|candidate| self.contains(candidate))
        })
    }
}

fn sig_ok(
    value: &BigRational,
    sig_cap: Option<u32>,
    sig_min: Option<u32>,
) -> bool {
    if sig_cap.is_none() && sig_min.is_none() {
        return true;
    }
    let Some(digits) = rational::significant_digits(value) else {
        return false;
    };
    sig_cap.is_none_or(|cap| digits <= cap)
        && sig_min.is_none_or(|min| digits >= min)
}

/// A set of JSON numbers.
#[derive(Clone, Debug)]
pub struct NumSet {
    terms: Vec<NumTerm>,
}

impl NumSet {
    /// All numbers.
    #[must_use]
    pub fn any() -> Self {
        Self {
            terms: vec![NumTerm {
                atoms: vec![NumAtom::any()],
                sig_cap: None,
                sig_min: None,
            }],
        }
    }

    /// No numbers.
    #[must_use]
    pub const fn empty() -> Self {
        Self { terms: Vec::new() }
    }

    /// All integers.
    #[must_use]
    pub fn integers() -> Self {
        Self::interval(None, None, Mode::Int)
    }

    /// All non-integers.
    #[must_use]
    pub fn non_integers() -> Self {
        Self::interval(None, None, Mode::NonInt)
    }

    /// A single interval × mode set.
    #[must_use]
    pub fn interval(lo: Option<Bound>, hi: Option<Bound>, mode: Mode) -> Self {
        let atom = NumAtom { lo, hi, mode };
        if atom.is_empty() {
            Self::empty()
        } else {
            Self {
                terms: vec![NumTerm {
                    atoms: vec![atom],
                    sig_cap: None,
                    sig_min: None,
                }],
            }
        }
    }

    /// The singleton set of one value.
    #[must_use]
    pub fn single(value: &BigRational) -> Self {
        Self::interval(
            Some(Bound::inclusive(value.clone())),
            Some(Bound::inclusive(value.clone())),
            Mode::Any,
        )
    }

    /// Restricts the set to values with at most `cap` significant
    /// decimal digits.
    #[must_use]
    pub fn with_sig_cap(mut self, cap: u32) -> Self {
        for term in &mut self.terms {
            term.sig_cap =
                Some(term.sig_cap.map_or(cap, |existing| existing.min(cap)));
        }
        self
    }

    /// True when the set contains the value.
    #[must_use]
    pub fn contains(&self, value: &BigRational) -> bool {
        self.terms.iter().any(|term| term.contains(value))
    }

    /// True when the set is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.terms.iter().all(NumTerm::is_empty)
    }

    /// A member of the set with the shortest decimal
    /// serialization, if any.
    ///
    /// # Panics
    /// Panics if a term witness is not a finite decimal,
    /// which the term construction rules out.
    #[must_use]
    pub fn witness(&self) -> Option<BigRational> {
        let mut best: Option<(usize, String, BigRational)> = None;
        for term in &self.terms {
            if let Some(candidate) = term.witness() {
                let text = rational::to_decimal_string(&candidate)
                    .expect("witness is a finite decimal");
                let key = (text.len(), text);
                if best
                    .as_ref()
                    .is_none_or(|(len, text, _)| (key.0, &key.1) < (*len, text))
                {
                    best = Some((key.0, key.1, candidate));
                }
            }
        }
        best.map(|(_, _, value)| value)
    }

    /// Union of two sets.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        let mut terms = self.terms.clone();
        terms.extend(other.terms.iter().cloned());
        Self { terms }
    }

    /// Intersection of two sets.
    #[must_use]
    pub fn intersect(&self, other: &Self) -> Self {
        let mut terms = Vec::new();
        for a in &self.terms {
            for b in &other.terms {
                let atoms =
                    combine_atoms(&a.atoms, &b.atoms, Combine::Intersect);
                if atoms.is_empty() {
                    continue;
                }
                terms.push(NumTerm {
                    atoms,
                    sig_cap: min_opt(a.sig_cap, b.sig_cap),
                    sig_min: max_opt(a.sig_min, b.sig_min),
                });
            }
        }
        Self { terms }
    }

    /// Complement within all JSON numbers.
    #[must_use]
    pub fn complement(&self) -> Self {
        // ¬(T1 ∪ T2) = ¬T1 ∩ ¬T2.
        let mut result = Self::any();
        for term in &self.terms {
            result = result.intersect(&complement_term(term));
        }
        result
    }

    /// The shortest-serialization member of `self` that is not in
    /// `other`, if any.
    #[must_use]
    pub fn difference_witness(&self, other: &Self) -> Option<BigRational> {
        self.intersect(&other.complement()).witness()
    }
}

fn min_opt(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, None) => a,
        (None, b) => b,
    }
}

fn max_opt(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, None) => a,
        (None, b) => b,
    }
}

fn complement_term(term: &NumTerm) -> NumSet {
    let mut terms = vec![NumTerm {
        atoms: combine_atoms(&term.atoms, &[], Combine::Complement),
        sig_cap: None,
        sig_min: None,
    }];
    if let Some(cap) = term.sig_cap {
        terms.push(NumTerm {
            atoms: vec![NumAtom::any()],
            sig_cap: None,
            sig_min: Some(cap + 1),
        });
    }
    if let Some(min) = term.sig_min {
        if min > 0 {
            terms.push(NumTerm {
                atoms: vec![NumAtom::any()],
                sig_cap: Some(min - 1),
                sig_min: None,
            });
        }
    }
    NumSet { terms }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combine {
    Intersect,
    Complement,
}

/// Segment-engine combination of two atom lists.
///
/// The real line is cut at every bound value of both lists into
/// point segments and open segments. Open segments carry a mode
/// (union/intersection/complement of covering modes); point
/// segments carry membership. Adjacent segments merge back into
/// atoms.
fn combine_atoms(a: &[NumAtom], b: &[NumAtom], op: Combine) -> Vec<NumAtom> {
    let mut points: Vec<BigRational> = Vec::new();
    for atom in a.iter().chain(b.iter()) {
        if let Some(lo) = &atom.lo {
            points.push(lo.value.clone());
        }
        if let Some(hi) = &atom.hi {
            points.push(hi.value.clone());
        }
    }
    points.sort();
    points.dedup();
    let segments = build_segments(a, b, op, &points);
    merge_segments(segments)
}

/// One segment of the cut real line: an open interval or a
/// single point, with its combined mode.
#[derive(Clone)]
struct Segment {
    lo: Option<Bound>,
    hi: Option<Bound>,
    mode: Option<Mode>,
    point: Option<BigRational>,
}

fn build_segments(
    a: &[NumAtom],
    b: &[NumAtom],
    op: Combine,
    points: &[BigRational],
) -> Vec<Segment> {
    let open_mode = |atoms: &[NumAtom],
                     lo: Option<&BigRational>,
                     hi: Option<&BigRational>|
     -> Option<Mode> {
        let mut mode: Option<Mode> = None;
        for atom in atoms {
            let covers_lo = match (&atom.lo, lo) {
                (None, _) => true,
                (Some(bound), Some(seg_lo)) => bound.value <= *seg_lo,
                (Some(_), None) => false,
            };
            let covers_hi = match (&atom.hi, hi) {
                (None, _) => true,
                (Some(bound), Some(seg_hi)) => bound.value >= *seg_hi,
                (Some(_), None) => false,
            };
            if covers_lo && covers_hi {
                mode = Some(mode.map_or(atom.mode, |existing| {
                    existing.union(atom.mode).unwrap_or(Mode::Any)
                }));
            }
        }
        mode
    };

    let combine_modes = |ma: Option<Mode>, mb: Option<Mode>| -> Option<Mode> {
        match op {
            Combine::Intersect => match (ma, mb) {
                (Some(x), Some(y)) => x.intersect(y),
                _ => None,
            },
            Combine::Complement => ma.map_or(Some(Mode::Any), Mode::complement),
        }
    };

    let mut segments: Vec<Segment> = Vec::new();
    let push_open = |segments: &mut Vec<Segment>,
                     lo: Option<&BigRational>,
                     hi: Option<&BigRational>| {
        let mode = combine_modes(open_mode(a, lo, hi), open_mode(b, lo, hi));
        segments.push(Segment {
            lo: lo.map(|v| Bound::exclusive(v.clone())),
            hi: hi.map(|v| Bound::exclusive(v.clone())),
            mode,
            point: None,
        });
    };
    let push_point = |segments: &mut Vec<Segment>, p: &BigRational| {
        let in_a = a.iter().any(|atom| atom.contains(p));
        let member = match op {
            Combine::Intersect => in_a && b.iter().any(|atom| atom.contains(p)),
            Combine::Complement => !in_a,
        };
        segments.push(Segment {
            lo: Some(Bound::inclusive(p.clone())),
            hi: Some(Bound::inclusive(p.clone())),
            mode: member.then_some(Mode::Any),
            point: Some(p.clone()),
        });
    };

    if points.is_empty() {
        push_open(&mut segments, None, None);
    } else {
        push_open(&mut segments, None, Some(&points[0]));
        for (i, p) in points.iter().enumerate() {
            push_point(&mut segments, p);
            let next = points.get(i + 1);
            push_open(&mut segments, Some(p), next);
        }
    }
    segments
}

/// Merges adjacent segments into atoms.
fn merge_segments(segments: Vec<Segment>) -> Vec<NumAtom> {
    let mut atoms: Vec<NumAtom> = Vec::new();
    let mut current: Option<NumAtom> = None;
    let flush = |current: &mut Option<NumAtom>, atoms: &mut Vec<NumAtom>| {
        if let Some(atom) = current.take() {
            if !atom.is_empty() {
                atoms.push(atom);
            }
        }
    };
    for segment in segments {
        let Some(mode) = segment.mode else {
            flush(&mut current, &mut atoms);
            continue;
        };
        match &mut current {
            None => {
                current = Some(NumAtom {
                    lo: segment.lo,
                    hi: segment.hi,
                    mode,
                });
            }
            Some(atom) => {
                let mergeable = atom.mode == mode
                    || segment.point.as_ref().is_some_and(|p| {
                        mode == Mode::Any && atom.mode.admits(p)
                    })
                    || (atom.lo.as_ref().is_some_and(|lo| {
                        lo.inclusive
                            && atom.hi.as_ref().is_some_and(|hi| {
                                hi.inclusive && hi.value == lo.value
                            })
                    }) && atom.mode == Mode::Any
                        && mode.admits(
                            &atom.lo.as_ref().expect("point atom").value,
                        ));
                if mergeable {
                    if atom.mode == Mode::Any && mode != Mode::Any {
                        // Current is a point atom absorbed into the
                        // segment mode.
                        atom.mode = mode;
                    }
                    atom.hi = segment.hi;
                } else {
                    flush(&mut current, &mut atoms);
                    current = Some(NumAtom {
                        lo: segment.lo,
                        hi: segment.hi,
                        mode,
                    });
                }
            }
        }
    }
    flush(&mut current, &mut atoms);
    atoms
}

/// Generates candidate members of an atom, filtered later by the
/// full term predicate.
fn atom_candidates(
    atom: &NumAtom,
    sig_cap: Option<u32>,
    sig_min: Option<u32>,
) -> Vec<BigRational> {
    let mut out: Vec<BigRational> = Vec::new();
    let push = |value: BigRational, out: &mut Vec<BigRational>| {
        if atom.contains(&value) && sig_ok(&value, sig_cap, sig_min) {
            out.push(value);
        }
    };
    for value in [0i64, 1, -1, 2, -2] {
        push(rational::from_i64(value), &mut out);
    }
    let half = BigRational::new(BigInt::one(), BigInt::from(2));
    push(half.clone(), &mut out);
    push(-half, &mut out);
    if let Some(lo) = &atom.lo {
        let n = smallest_int_at_least(lo);
        push(BigRational::from_integer(n.clone()), &mut out);
        push(BigRational::from_integer(n + BigInt::one()), &mut out);
        if lo.inclusive {
            push(lo.value.clone(), &mut out);
        }
        for k in 1..=40i64 {
            push(lo.value.clone() + pow10(-k), &mut out);
        }
    }
    if let Some(hi) = &atom.hi {
        let n = largest_int_at_most(hi);
        push(BigRational::from_integer(n.clone()), &mut out);
        push(BigRational::from_integer(n - BigInt::one()), &mut out);
        if hi.inclusive {
            push(hi.value.clone(), &mut out);
        }
        for k in 1..=40i64 {
            push(hi.value.clone() - pow10(-k), &mut out);
        }
    }
    if let (Some(lo), Some(hi)) = (&atom.lo, &atom.hi) {
        let width = hi.value.clone() - lo.value.clone();
        if width.is_positive() {
            let two = BigRational::from_integer(BigInt::from(2));
            push(lo.value.clone() + &width / &two, &mut out);
            for k in 1..=40i64 {
                push(lo.value.clone() + &width * pow10(-k), &mut out);
                push(hi.value.clone() - &width * pow10(-k), &mut out);
            }
        }
    }
    for k in 0..=20i64 {
        push(pow10(k), &mut out);
        push(-pow10(k), &mut out);
        push(pow10(-k), &mut out);
        push(-pow10(-k), &mut out);
    }
    if let Some(min) = sig_min {
        // M = 10^(min-1) + 1 has exactly `min` significant digits.
        let m = pow10(i64::from(min) - 1) + BigRational::one();
        for e in -45..=45i64 {
            push(m.clone() * pow10(e), &mut out);
            push(-m.clone() * pow10(e), &mut out);
        }
        if let Some(lo) = &atom.lo {
            for e in -45..=10i64 {
                push(lo.value.clone() + m.clone() * pow10(e), &mut out);
            }
            // Integer with enough significant digits at or above lo.
            let mut n = smallest_int_at_least(lo)
                .max(BigInt::from(10).pow(min - 1) + BigInt::one());
            for _ in 0..32 {
                let value = BigRational::from_integer(n.clone());
                if sig_ok(&value, sig_cap, sig_min) {
                    push(value, &mut out);
                    break;
                }
                n += BigInt::one();
            }
        }
        if let Some(hi) = &atom.hi {
            for e in -45..=10i64 {
                push(hi.value.clone() - m.clone() * pow10(e), &mut out);
            }
        }
    }
    if let Some(cap) = sig_cap {
        if let Some(lo) = &atom.lo {
            if let Some(rounded) = round_up_sig(&lo.value, cap) {
                push(rounded, &mut out);
            }
        }
        if let Some(hi) = &atom.hi {
            if let Some(rounded) = round_down_sig(&hi.value, cap) {
                push(rounded, &mut out);
            }
        }
    }
    out
}

fn pow10(exp: i64) -> BigRational {
    let ten = BigInt::from(10);
    if exp >= 0 {
        BigRational::from_integer(
            ten.pow(u32::try_from(exp).expect("small exponent")),
        )
    } else {
        BigRational::new(
            BigInt::one(),
            ten.pow(u32::try_from(-exp).expect("small exponent")),
        )
    }
}

/// Smallest multiple of `10^(floor_log10(|v|) - cap + 1)` that is
/// at least `v`, for positive `v`; used to find cap-respecting
/// candidates near a lower bound.
fn round_up_sig(value: &BigRational, cap: u32) -> Option<BigRational> {
    if !value.is_positive() {
        return None;
    }
    let text = rational::to_decimal_string(value)?;
    let int_digits = text
        .split('.')
        .next()
        .map_or(0, |part| part.trim_start_matches('0').len());
    let magnitude: i64 = if int_digits > 0 {
        i64::try_from(int_digits).ok()? - 1
    } else {
        // 0.000ddd form: magnitude is -(leading zeros + 1).
        let frac = text.split('.').nth(1)?;
        let zeros = frac.chars().take_while(|c| *c == '0').count();
        -i64::try_from(zeros).ok()? - 1
    };
    let step_exp = magnitude - i64::from(cap) + 1;
    let step = pow10(step_exp);
    let quotient = value.clone() / &step;
    let units = rational::ceil(&quotient);
    Some(BigRational::from_integer(units) * step)
}

fn round_down_sig(value: &BigRational, cap: u32) -> Option<BigRational> {
    if value.is_negative() {
        return round_up_sig(&-value.clone(), cap).map(|rounded| -rounded);
    }
    if !value.is_positive() {
        return None;
    }
    let text = rational::to_decimal_string(value)?;
    let int_digits = text
        .split('.')
        .next()
        .map_or(0, |part| part.trim_start_matches('0').len());
    let magnitude: i64 = if int_digits > 0 {
        i64::try_from(int_digits).ok()? - 1
    } else {
        let frac = text.split('.').nth(1)?;
        let zeros = frac.chars().take_while(|c| *c == '0').count();
        -i64::try_from(zeros).ok()? - 1
    };
    let step = pow10(magnitude - i64::from(cap) + 1);
    let quotient = value.clone() / &step;
    let units = rational::floor(&quotient);
    Some(BigRational::from_integer(units) * step)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(text: &str) -> BigRational {
        rational::parse_json_number(text).expect("parse")
    }

    #[test]
    fn interval_membership() {
        let set = NumSet::interval(
            Some(Bound::exclusive(r("0"))),
            Some(Bound::inclusive(r("10"))),
            Mode::Int,
        );
        assert!(set.contains(&r("1")));
        assert!(set.contains(&r("10")));
        assert!(!set.contains(&r("0")));
        assert!(!set.contains(&r("1.5")));
        assert!(!set.contains(&r("11")));
    }

    #[test]
    fn complement_roundtrip() {
        let set = NumSet::interval(
            Some(Bound::inclusive(r("-2"))),
            Some(Bound::exclusive(r("3.5"))),
            Mode::NonInt,
        );
        let complement = set.complement();
        for text in ["-3", "-2", "-1.5", "0", "0.5", "3", "3.5", "4.5"] {
            let value = r(text);
            assert_ne!(
                set.contains(&value),
                complement.contains(&value),
                "value {text}"
            );
        }
    }

    #[test]
    fn difference_witnesses() {
        let any = NumSet::any();
        let ints = NumSet::integers();
        let w = any.difference_witness(&ints).expect("witness");
        assert!(!rational::is_integer(&w));
        let bounded =
            NumSet::interval(Some(Bound::inclusive(r("5"))), None, Mode::Any);
        let w = bounded.difference_witness(&ints).expect("witness");
        assert!(w >= r("5") && !rational::is_integer(&w));
        assert!(ints.difference_witness(&any).is_none());
    }

    #[test]
    fn sig_cap_and_min() {
        let capped = NumSet::any().with_sig_cap(16);
        assert!(!capped.contains(&r("10000000000000001")));
        assert!(capped.contains(&r("10000000000000000")));
        let w = NumSet::any().difference_witness(&capped).expect("witness");
        assert!(rational::significant_digits(&w).expect("digits") > 16);
    }

    #[test]
    fn empty_intervals() {
        let set = NumSet::interval(
            Some(Bound::exclusive(r("0.2"))),
            Some(Bound::exclusive(r("0.8"))),
            Mode::Int,
        );
        assert!(set.is_empty());
        let set = NumSet::interval(
            Some(Bound::inclusive(r("0.5"))),
            Some(Bound::inclusive(r("0.5"))),
            Mode::NonInt,
        );
        assert!(!set.is_empty());
        assert_eq!(set.witness(), Some(r("0.5")));
    }

    #[test]
    fn union_intersect_modes() {
        let ints = NumSet::integers();
        let non_ints = NumSet::non_integers();
        let all = ints.union(&non_ints);
        assert!(all.difference_witness(&NumSet::any()).is_none());
        assert!(ints.intersect(&non_ints).is_empty());
    }
}
