//! Character classes over Unicode scalar values.
//!
//! A character class is a set of Unicode scalar values represented
//! as a sorted list of disjoint inclusive intervals. The surrogate
//! range `U+D800..=U+DFFF` is excluded from the universe because it
//! contains no scalar values.

/// The scalar-value universe as intervals, surrogates excluded.
const UNIVERSE: [(u32, u32); 2] = [(0x00, 0xD7FF), (0xE000, 0x0010_FFFF)];

/// A set of Unicode scalar values.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CharClass {
    intervals: Vec<(u32, u32)>,
}

impl CharClass {
    /// The empty class.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            intervals: Vec::new(),
        }
    }

    /// The class of all scalar values.
    #[must_use]
    pub fn any() -> Self {
        Self {
            intervals: UNIVERSE.to_vec(),
        }
    }

    /// A class containing one character.
    #[must_use]
    pub fn single(c: char) -> Self {
        let v = c as u32;
        Self {
            intervals: vec![(v, v)],
        }
    }

    /// A class containing the inclusive range `lo..=hi`.
    #[must_use]
    pub fn range(lo: char, hi: char) -> Self {
        let (lo, hi) = (lo as u32, hi as u32);
        if lo > hi {
            return Self::empty();
        }
        Self::from_intervals(vec![(lo, hi)])
    }

    /// Builds a class from intervals, normalizing order, overlap,
    /// and adjacency, and clipping to the scalar universe.
    #[must_use]
    pub fn from_intervals(mut intervals: Vec<(u32, u32)>) -> Self {
        intervals.retain(|(lo, hi)| lo <= hi);
        intervals.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (lo, hi) in intervals {
            // Clip away the surrogate gap.
            let pieces = clip_to_universe(lo, hi);
            for (lo, hi) in pieces {
                match out.last_mut() {
                    Some(last) if lo <= last.1.saturating_add(1) => {
                        last.1 = last.1.max(hi);
                    }
                    _ => out.push((lo, hi)),
                }
            }
        }
        Self { intervals: out }
    }

    /// True when the class contains no character.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.intervals.is_empty()
    }

    /// True when the class contains the character.
    #[must_use]
    pub fn contains(&self, c: char) -> bool {
        let v = c as u32;
        self.intervals
            .binary_search_by(|(lo, hi)| {
                if v < *lo {
                    std::cmp::Ordering::Greater
                } else if v > *hi {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }

    /// The intervals of the class, sorted and disjoint.
    #[must_use]
    pub fn intervals(&self) -> &[(u32, u32)] {
        &self.intervals
    }

    /// Union of two classes.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        let mut intervals = self.intervals.clone();
        intervals.extend_from_slice(&other.intervals);
        Self::from_intervals(intervals)
    }

    /// Intersection of two classes.
    #[must_use]
    pub fn intersect(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let (mut i, mut j) = (0usize, 0usize);
        while i < self.intervals.len() && j < other.intervals.len() {
            let (alo, ahi) = self.intervals[i];
            let (blo, bhi) = other.intervals[j];
            let lo = alo.max(blo);
            let hi = ahi.min(bhi);
            if lo <= hi {
                out.push((lo, hi));
            }
            if ahi < bhi {
                i += 1;
            } else {
                j += 1;
            }
        }
        Self { intervals: out }
    }

    /// Complement within the scalar universe.
    #[must_use]
    pub fn complement(&self) -> Self {
        let mut out = Vec::new();
        for (ulo, uhi) in UNIVERSE {
            let mut next = ulo;
            for (lo, hi) in &self.intervals {
                if *hi < ulo || *lo > uhi {
                    continue;
                }
                let lo = (*lo).max(ulo);
                let hi = (*hi).min(uhi);
                if next < lo {
                    out.push((next, lo - 1));
                }
                next = next.max(hi.saturating_add(1));
            }
            if next <= uhi {
                out.push((next, uhi));
            }
        }
        Self { intervals: out }
    }

    /// A representative character of the class.
    ///
    /// Prefers the smallest printable ASCII character in the class
    /// so that witness strings stay readable; falls back to the
    /// smallest scalar value in the class.
    #[must_use]
    pub fn representative(&self) -> Option<char> {
        for (lo, hi) in &self.intervals {
            let lo = (*lo).max(0x20);
            let hi = (*hi).min(0x7E);
            if lo <= hi {
                return char::from_u32(lo);
            }
        }
        self.intervals
            .first()
            .and_then(|(lo, _)| char::from_u32(*lo))
    }
}

fn clip_to_universe(lo: u32, hi: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for (ulo, uhi) in UNIVERSE {
        let lo = lo.max(ulo);
        let hi = hi.min(uhi);
        if lo <= hi {
            out.push((lo, hi));
        }
    }
    out
}

/// Computes a partition of the scalar universe induced by classes.
///
/// Returns elementary intervals such that every input class is a
/// union of partition cells. Adjacent cells with identical
/// membership signatures across all classes are merged.
#[must_use]
pub fn partition(classes: &[&CharClass]) -> Vec<(u32, u32)> {
    let mut bounds: Vec<u32> = Vec::new();
    for (lo, hi) in UNIVERSE {
        bounds.push(lo);
        bounds.push(hi.saturating_add(1));
    }
    for class in classes {
        for (lo, hi) in class.intervals() {
            bounds.push(*lo);
            bounds.push(hi.saturating_add(1));
        }
    }
    bounds.sort_unstable();
    bounds.dedup();
    let mut cells: Vec<(u32, u32)> = Vec::new();
    let mut signatures: Vec<Vec<bool>> = Vec::new();
    for pair in bounds.windows(2) {
        let (lo, next) = (pair[0], pair[1]);
        if lo >= next {
            continue;
        }
        let hi = next - 1;
        // Skip cells inside the surrogate gap.
        if (0xD800..=0xDFFF).contains(&lo) {
            continue;
        }
        let Some(c) = char::from_u32(lo) else {
            continue;
        };
        let signature: Vec<bool> =
            classes.iter().map(|class| class.contains(c)).collect();
        match (cells.last_mut(), signatures.last()) {
            (Some(last), Some(prev))
                if *prev == signature && last.1 + 1 == lo =>
            {
                last.1 = hi;
            }
            _ => {
                cells.push((lo, hi));
                signatures.push(signature);
            }
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_ops() {
        let digits = CharClass::range('0', '9');
        let lower = CharClass::range('a', 'z');
        assert!(digits.contains('5'));
        assert!(!digits.contains('a'));
        let both = digits.union(&lower);
        assert!(both.contains('5') && both.contains('q'));
        assert!(digits.intersect(&lower).is_empty());
        let not_digit = digits.complement();
        assert!(!not_digit.contains('5'));
        assert!(not_digit.contains('a'));
        assert!(not_digit.contains('\u{10FFFF}'));
    }

    #[test]
    fn surrogate_gap_excluded() {
        let all = CharClass::any();
        assert_eq!(all.intervals(), &[(0, 0xD7FF), (0xE000, 0x0010_FFFF)]);
        let spanning = CharClass::from_intervals(vec![(0xD000, 0xE100)]);
        assert_eq!(spanning.intervals(), &[(0xD000, 0xD7FF), (0xE000, 0xE100)]);
    }

    #[test]
    fn representative_prefers_printable() {
        let class = CharClass::from_intervals(vec![(0x00, 0x1F), (0x61, 0x7A)]);
        assert_eq!(class.representative(), Some('a'));
        let controls = CharClass::from_intervals(vec![(0x00, 0x1F)]);
        assert_eq!(controls.representative(), Some('\0'));
    }

    #[test]
    fn partition_refines_classes() {
        let a = CharClass::range('a', 'm');
        let b = CharClass::range('g', 'z');
        let cells = partition(&[&a, &b]);
        for (lo, hi) in &cells {
            let c = char::from_u32(*lo).expect("scalar");
            let d = char::from_u32(*hi).expect("scalar");
            assert_eq!(a.contains(c), a.contains(d));
            assert_eq!(b.contains(c), b.contains(d));
        }
        let total: u32 = cells.iter().map(|(lo, hi)| hi - lo + 1).sum();
        assert_eq!(total, 0x0011_0000 - 0x800);
    }
}
