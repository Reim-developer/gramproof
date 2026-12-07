//! Finite automata over a partitioned Unicode alphabet.
//!
//! Regular expressions compile to NFAs by Thompson construction.
//! NFAs convert to complete DFAs by subset construction over the
//! partition induced by their character classes. DFA operations
//! (intersection, union, complement, difference witness) refine the
//! partitions of both operands, so DFAs built independently compose
//! without a shared alphabet.

use std::collections::{BTreeSet, HashMap, VecDeque};

use crate::charclass::{partition, CharClass};

/// Error returned when automaton construction exceeds a state cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooBig {
    /// The state cap that was exceeded.
    pub cap: usize,
}

impl std::fmt::Display for TooBig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "automaton exceeds {} states", self.cap)
    }
}

impl std::error::Error for TooBig {}

/// Default cap on DFA states during subset construction.
pub const DEFAULT_STATE_CAP: usize = 150_000;

/// Expansion cap for pair searches.
const MAX_EXPANSIONS: usize = 4_000_000;

/// A nondeterministic finite automaton with epsilon transitions.
#[derive(Clone, Debug, Default)]
pub struct Nfa {
    eps: Vec<Vec<usize>>,
    trans: Vec<Vec<(CharClass, usize)>>,
    start: usize,
    accept: usize,
}

impl Nfa {
    /// An NFA accepting only the empty string.
    #[must_use]
    pub fn epsilon() -> Self {
        let mut nfa = Self::default();
        nfa.start = nfa.new_state();
        nfa.accept = nfa.new_state();
        nfa.add_eps(nfa.start, nfa.accept);
        nfa
    }

    /// An NFA accepting nothing.
    #[must_use]
    pub fn empty() -> Self {
        let mut nfa = Self::default();
        nfa.start = nfa.new_state();
        nfa.accept = nfa.new_state();
        nfa
    }

    /// An NFA accepting exactly the strings of one character from
    /// the class.
    #[must_use]
    pub fn class(class: CharClass) -> Self {
        let mut nfa = Self::default();
        nfa.start = nfa.new_state();
        nfa.accept = nfa.new_state();
        if !class.is_empty() {
            nfa.add_trans(nfa.start, class, nfa.accept);
        }
        nfa
    }

    /// An NFA accepting exactly the given string.
    #[must_use]
    pub fn literal(text: &str) -> Self {
        let mut nfa = Self::epsilon();
        for c in text.chars() {
            nfa = nfa.concat(Self::class(CharClass::single(c)));
        }
        nfa
    }

    /// Concatenation: `self` followed by `other`.
    #[must_use]
    pub fn concat(mut self, other: Self) -> Self {
        let offset = self.eps.len();
        let other_start = other.start + offset;
        let other_accept = other.accept + offset;
        self.absorb(other);
        self.add_eps(self.accept, other_start);
        self.accept = other_accept;
        self
    }

    /// Alternation: `self` or `other`.
    #[must_use]
    pub fn alternate(mut self, other: Self) -> Self {
        let offset = self.eps.len();
        let other_start = other.start + offset;
        let other_accept = other.accept + offset;
        let old_start = self.start;
        let old_accept = self.accept;
        self.absorb(other);
        let start = self.new_state();
        let accept = self.new_state();
        self.add_eps(start, old_start);
        self.add_eps(start, other_start);
        self.add_eps(old_accept, accept);
        self.add_eps(other_accept, accept);
        self.start = start;
        self.accept = accept;
        self
    }

    /// Kleene star of `self`.
    #[must_use]
    pub fn star(mut self) -> Self {
        let start = self.new_state();
        let accept = self.new_state();
        self.add_eps(start, self.start);
        self.add_eps(start, accept);
        self.add_eps(self.accept, self.start);
        self.add_eps(self.accept, accept);
        self.start = start;
        self.accept = accept;
        self
    }

    /// One or more repetitions.
    #[must_use]
    pub fn plus(self) -> Self {
        let copy = self.clone();
        self.concat(copy.star())
    }

    /// Zero or one occurrence.
    #[must_use]
    pub fn optional(self) -> Self {
        self.alternate(Self::epsilon())
    }

    /// Bounded repetition `min..=max`; `None` max means unbounded.
    #[must_use]
    pub fn repeat(self, min: u32, max: Option<u32>) -> Self {
        let mut result = Self::epsilon();
        for _ in 0..min {
            result = result.concat(self.clone());
        }
        match max {
            None => {
                result = result.concat(self.star());
            }
            Some(max) => {
                for _ in min..max {
                    result = result.concat(self.clone().optional());
                }
            }
        }
        result
    }

    fn new_state(&mut self) -> usize {
        self.eps.push(Vec::new());
        self.trans.push(Vec::new());
        self.eps.len() - 1
    }

    fn add_eps(&mut self, from: usize, to: usize) {
        self.eps[from].push(to);
    }

    fn add_trans(&mut self, from: usize, class: CharClass, to: usize) {
        self.trans[from].push((class, to));
    }

    fn absorb(&mut self, other: Self) {
        let offset = self.eps.len();
        for targets in other.eps {
            self.eps.push(targets.iter().map(|t| t + offset).collect());
        }
        for transitions in other.trans {
            self.trans.push(
                transitions
                    .into_iter()
                    .map(|(class, t)| (class, t + offset))
                    .collect(),
            );
        }
    }

    /// Builds an NFA equivalent to a DFA (for composition).
    #[must_use]
    pub fn from_dfa(dfa: &Dfa) -> Self {
        let mut nfa = Self::default();
        for _ in 0..dfa.state_count() {
            nfa.new_state();
        }
        nfa.start = dfa.start;
        nfa.accept = nfa.new_state();
        for (state, row) in dfa.transitions.iter().enumerate() {
            if dfa.accepting[state] {
                nfa.add_eps(state, nfa.accept);
            }
            for (cell, target) in row.iter().enumerate() {
                let (lo, hi) = dfa.cells[cell];
                nfa.add_trans(
                    state,
                    CharClass::from_intervals(vec![(lo, hi)]),
                    *target,
                );
            }
        }
        nfa
    }

    fn eps_closure(&self, states: &BTreeSet<usize>) -> BTreeSet<usize> {
        let mut closure = states.clone();
        let mut stack: Vec<usize> = states.iter().copied().collect();
        while let Some(state) = stack.pop() {
            for target in &self.eps[state] {
                if closure.insert(*target) {
                    stack.push(*target);
                }
            }
        }
        closure
    }

    /// Converts the NFA to a complete DFA.
    ///
    /// # Errors
    /// Returns [`TooBig`] when the DFA would exceed `cap` states.
    pub fn to_dfa(&self, cap: usize) -> Result<Dfa, TooBig> {
        let classes: Vec<&CharClass> = self
            .trans
            .iter()
            .flatten()
            .map(|(class, _)| class)
            .collect();
        let cells = partition(&classes);
        let cell_classes: Vec<CharClass> = cells
            .iter()
            .map(|(lo, hi)| CharClass::from_intervals(vec![(*lo, *hi)]))
            .collect();
        let mut states: Vec<BTreeSet<usize>> = Vec::new();
        let mut index: HashMap<BTreeSet<usize>, usize> = HashMap::new();
        let mut transitions: Vec<Vec<usize>> = Vec::new();
        let mut accepting: Vec<bool> = Vec::new();
        let start_set = self.eps_closure(&BTreeSet::from([self.start]));
        index.insert(start_set.clone(), 0);
        states.push(start_set);
        let mut cursor = 0usize;
        while cursor < states.len() {
            if states.len() > cap {
                return Err(TooBig { cap });
            }
            let current = states[cursor].clone();
            accepting.push(current.contains(&self.accept));
            let mut row = vec![0usize; cells.len()];
            for (cell_idx, cell) in cell_classes.iter().enumerate() {
                let mut moved: BTreeSet<usize> = BTreeSet::new();
                for state in &current {
                    for (class, target) in &self.trans[*state] {
                        if !class.intersect(cell).is_empty() {
                            moved.insert(*target);
                        }
                    }
                }
                let target_set = self.eps_closure(&moved);
                let target_idx =
                    *index.entry(target_set.clone()).or_insert_with(|| {
                        let idx = states.len();
                        states.push(target_set);
                        idx
                    });
                row[cell_idx] = target_idx;
            }
            transitions.push(row);
            cursor += 1;
        }
        Ok(Dfa {
            cells,
            transitions,
            accepting,
            start: 0,
        })
    }
}

/// A complete deterministic finite automaton.
///
/// Transitions are total: every state has a transition for every
/// partition cell. Completeness makes complement a flag flip.
#[derive(Clone, Debug)]
pub struct Dfa {
    cells: Vec<(u32, u32)>,
    transitions: Vec<Vec<usize>>,
    accepting: Vec<bool>,
    start: usize,
}

impl Dfa {
    /// A DFA accepting exactly the given strings.
    ///
    /// # Errors
    /// Returns [`TooBig`] when construction exceeds the cap.
    pub fn from_strings<'a>(
        strings: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, TooBig> {
        // Direct trie construction: alternating literal NFAs
        // would copy the accumulated automaton per string.
        let mut children: Vec<HashMap<char, usize>> = vec![HashMap::new()];
        let mut accepting: Vec<bool> = vec![false];
        let mut edge_chars: Vec<char> = Vec::new();
        for text in strings {
            let mut node = 0usize;
            for c in text.chars() {
                if !edge_chars.contains(&c) {
                    edge_chars.push(c);
                }
                let next =
                    children[node].get(&c).copied().unwrap_or_else(|| {
                        let next = children.len();
                        children[node].insert(c, next);
                        children.push(HashMap::new());
                        accepting.push(false);
                        next
                    });
                node = next;
            }
            accepting[node] = true;
            if children.len() > DEFAULT_STATE_CAP {
                return Err(TooBig {
                    cap: DEFAULT_STATE_CAP,
                });
            }
        }
        let classes: Vec<CharClass> =
            edge_chars.iter().map(|c| CharClass::single(*c)).collect();
        let class_refs: Vec<&CharClass> = classes.iter().collect();
        let cells = partition(&class_refs);
        let sink = children.len();
        let mut transitions: Vec<Vec<usize>> = Vec::new();
        for node_children in &children {
            let mut row = vec![sink; cells.len()];
            for (cell_idx, (lo, _)) in cells.iter().enumerate() {
                if let Some(c) = char::from_u32(*lo) {
                    if let Some(next) = node_children.get(&c) {
                        row[cell_idx] = *next;
                    }
                }
            }
            transitions.push(row);
        }
        transitions.push(vec![sink; cells.len()]);
        accepting.push(false);
        Ok(Self {
            cells,
            transitions,
            accepting,
            start: 0,
        }
        .minimized())
    }

    /// A DFA accepting every string.
    #[must_use]
    pub fn any() -> Self {
        Self {
            cells: vec![(0, 0xD7FF), (0xE000, 0x0010_FFFF)],
            transitions: vec![vec![0, 0]],
            accepting: vec![true],
            start: 0,
        }
    }

    /// A DFA accepting no string.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            cells: vec![(0, 0xD7FF), (0xE000, 0x0010_FFFF)],
            transitions: vec![vec![0, 0]],
            accepting: vec![false],
            start: 0,
        }
    }

    /// Number of states.
    #[must_use]
    pub const fn state_count(&self) -> usize {
        self.transitions.len()
    }

    /// Builds a DFA from explicit parts.
    ///
    /// `cells` must partition the scalar universe; `transitions`
    /// must hold one row per state with one entry per cell.
    /// Callers in this crate maintain these invariants.
    #[must_use]
    pub fn from_parts(
        cells: Vec<(u32, u32)>,
        transitions: Vec<Vec<usize>>,
        accepting: Vec<bool>,
        start: usize,
    ) -> Self {
        debug_assert_eq!(transitions.len(), accepting.len());
        debug_assert!(transitions.iter().all(|row| row.len() == cells.len()));
        Self {
            cells,
            transitions,
            accepting,
            start,
        }
    }

    /// True when the DFA accepts the string.
    #[must_use]
    pub fn accepts(&self, text: &str) -> bool {
        let mut state = self.start;
        for c in text.chars() {
            let Some(cell) = self.cell_of(c) else {
                return false;
            };
            state = self.transitions[state][cell];
        }
        self.accepting[state]
    }

    /// Complement language.
    #[must_use]
    pub fn complement(&self) -> Self {
        Self {
            cells: self.cells.clone(),
            transitions: self.transitions.clone(),
            accepting: self.accepting.iter().map(|a| !a).collect(),
            start: self.start,
        }
    }

    /// Intersection of two languages.
    ///
    /// # Errors
    /// Returns [`TooBig`] when the product exceeds the cap.
    pub fn intersect(&self, other: &Self) -> Result<Self, TooBig> {
        self.product(other, |a, b| a && b)
    }

    /// Union of two languages.
    ///
    /// # Errors
    /// Returns [`TooBig`] when the product exceeds the cap.
    pub fn union(&self, other: &Self) -> Result<Self, TooBig> {
        self.product(other, |a, b| a || b)
    }

    /// True when the language is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.has_accepted_bounded(0, None)
    }

    /// True when this DFA accepts every string.
    #[must_use]
    pub fn is_any(&self) -> bool {
        self.transitions.len() == 1
            && self.accepting[0]
            && self.transitions[0].iter().all(|next| *next == 0)
    }

    /// True when some accepted string has length in
    /// `min_len..=max_len`. Reachability only; no witness is
    /// constructed.
    #[must_use]
    pub fn has_accepted_bounded(
        &self,
        min_len: u64,
        max_len: Option<u64>,
    ) -> bool {
        let cap = max_len.map_or(min_len, |max| max.saturating_add(1));
        let cap_usize = usize::try_from(cap).unwrap_or(usize::MAX);
        let stride = cap_usize.saturating_add(1);
        let mut seen =
            vec![false; self.transitions.len().saturating_mul(stride)];
        let mut queue: VecDeque<(usize, u64)> =
            VecDeque::from([(self.start, 0)]);
        seen[self.start * stride] = true;
        while let Some((state, len)) = queue.pop_front() {
            if len >= min_len
                && max_len.is_none_or(|max| len <= max)
                && self.accepting[state]
            {
                return true;
            }
            if max_len.is_some_and(|max| len >= max) {
                continue;
            }
            let next_len = len.saturating_add(1).min(cap);
            let next_idx = usize::try_from(next_len).unwrap_or(cap_usize);
            for next in &self.transitions[state] {
                let slot = next * stride + next_idx;
                if !seen[slot] {
                    seen[slot] = true;
                    queue.push_back((*next, next_len));
                }
            }
        }
        false
    }

    /// The shortest accepted string, if any.
    ///
    /// Ties break toward smaller representative characters so the
    /// result is deterministic.
    #[must_use]
    pub fn shortest_accepted(&self) -> Option<String> {
        self.bfs_witness(|state| self.accepting[state], None)
    }

    /// The shortest accepted string containing `needle`, if any.
    #[must_use]
    pub fn shortest_accepted_containing(&self, needle: char) -> Option<String> {
        self.bfs_witness(|state| self.accepting[state], Some(needle))
    }

    /// The shortest string accepted by `self` and rejected by
    /// `other`, if any.
    ///
    /// # Errors
    /// Returns [`TooBig`] when the search exceeds its expansion
    /// cap.
    pub fn difference_witness(
        &self,
        other: &Self,
    ) -> Result<Option<String>, TooBig> {
        self.pair_witness(other, |a, b| a && !b, None, None)
    }

    /// The shortest string accepted by `self` and rejected by
    /// `other` whose length lies in `min_len..=max_len`.
    ///
    /// # Errors
    /// Returns [`TooBig`] when the search exceeds its expansion
    /// cap.
    pub fn difference_witness_bounded(
        &self,
        other: &Self,
        min_len: u64,
        max_len: Option<u64>,
    ) -> Result<Option<String>, TooBig> {
        self.pair_witness(other, |a, b| a && !b, Some((min_len, max_len)), None)
    }

    /// The shortest accepted string whose length lies in
    /// `min_len..=max_len`, if any.
    ///
    /// # Errors
    /// Returns [`TooBig`] when the search exceeds its expansion
    /// cap.
    pub fn shortest_accepted_bounded(
        &self,
        min_len: u64,
        max_len: Option<u64>,
    ) -> Result<Option<String>, TooBig> {
        self.pair_witness(
            &Self::any(),
            |a, _| a,
            Some((min_len, max_len)),
            None,
        )
    }

    /// The shortest accepted string in the length range that
    /// contains `needle`, if any.
    ///
    /// # Errors
    /// Returns [`TooBig`] when the search exceeds its expansion
    /// cap.
    pub fn shortest_accepted_bounded_containing(
        &self,
        min_len: u64,
        max_len: Option<u64>,
        needle: char,
    ) -> Result<Option<String>, TooBig> {
        self.pair_witness(
            &Self::any(),
            |a, _| a,
            Some((min_len, max_len)),
            Some(needle),
        )
    }

    /// Minimizes the DFA by partition refinement (Moore's
    /// algorithm). Product constructions call this so repeated
    /// intersections keep automata at their minimal size.
    #[must_use]
    pub fn minimized(&self) -> Self {
        let state_count = self.transitions.len();
        if state_count <= 1 {
            return self.clone();
        }
        // Remove unreachable states first.
        let mut reachable = vec![false; state_count];
        let mut stack = vec![self.start];
        reachable[self.start] = true;
        while let Some(state) = stack.pop() {
            for next in &self.transitions[state] {
                if !reachable[*next] {
                    reachable[*next] = true;
                    stack.push(*next);
                }
            }
        }
        let mut block: Vec<usize> = (0..state_count)
            .map(|state| usize::from(self.accepting[state]))
            .collect();
        loop {
            let mut signatures: HashMap<Vec<usize>, usize> = HashMap::new();
            let mut next_block = vec![0usize; state_count];
            let mut block_count = 0usize;
            for state in 0..state_count {
                if !reachable[state] {
                    continue;
                }
                let mut signature = Vec::with_capacity(self.cells.len() + 1);
                signature.push(block[state]);
                for next in &self.transitions[state] {
                    signature.push(block[*next]);
                }
                let id = *signatures.entry(signature).or_insert_with(|| {
                    let id = block_count;
                    block_count += 1;
                    id
                });
                next_block[state] = id;
            }
            if next_block == block {
                break;
            }
            block = next_block;
        }
        let block_count = block
            .iter()
            .enumerate()
            .filter(|(state, _)| reachable[*state])
            .map(|(_, id)| *id)
            .max()
            .map_or(0, |max| max + 1);
        let mut transitions = vec![vec![0usize; self.cells.len()]; block_count];
        let mut accepting = vec![false; block_count];
        let mut filled = vec![false; block_count];
        for state in 0..state_count {
            if !reachable[state] || filled[block[state]] {
                continue;
            }
            filled[block[state]] = true;
            accepting[block[state]] = self.accepting[state];
            for (cell, next) in self.transitions[state].iter().enumerate() {
                transitions[block[state]][cell] = block[*next];
            }
        }
        Self {
            cells: self.cells.clone(),
            transitions,
            accepting,
            start: block[self.start],
        }
    }

    fn cell_of(&self, c: char) -> Option<usize> {
        let v = c as u32;
        self.cells
            .binary_search_by(|(lo, hi)| {
                if v < *lo {
                    std::cmp::Ordering::Greater
                } else if v > *hi {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .ok()
    }

    fn product(
        &self,
        other: &Self,
        accept: impl Fn(bool, bool) -> bool,
    ) -> Result<Self, TooBig> {
        let cells = refine_cells(&self.cells, &other.cells);
        let mut index: HashMap<(usize, usize), usize> = HashMap::new();
        let mut states: Vec<(usize, usize)> = Vec::new();
        let mut transitions: Vec<Vec<usize>> = Vec::new();
        let mut accepting: Vec<bool> = Vec::new();
        let start = (self.start, other.start);
        index.insert(start, 0);
        states.push(start);
        let mut cursor = 0usize;
        while cursor < states.len() {
            if states.len() > DEFAULT_STATE_CAP {
                return Err(TooBig {
                    cap: DEFAULT_STATE_CAP,
                });
            }
            let (sa, sb) = states[cursor];
            accepting.push(accept(self.accepting[sa], other.accepting[sb]));
            let mut row = vec![0usize; cells.len()];
            for (cell_idx, (lo, _)) in cells.iter().enumerate() {
                let Some(c) = char::from_u32(*lo) else {
                    continue;
                };
                let (Some(ca), Some(cb)) = (self.cell_of(c), other.cell_of(c))
                else {
                    continue;
                };
                let next =
                    (self.transitions[sa][ca], other.transitions[sb][cb]);
                let next_idx = *index.entry(next).or_insert_with(|| {
                    let idx = states.len();
                    states.push(next);
                    idx
                });
                row[cell_idx] = next_idx;
            }
            transitions.push(row);
            cursor += 1;
        }
        Ok(Self {
            cells,
            transitions,
            accepting,
            start: 0,
        }
        .minimized())
    }

    fn bfs_witness(
        &self,
        is_goal: impl Fn(usize) -> bool,
        needle: Option<char>,
    ) -> Option<String> {
        type BfsKey = (usize, bool);
        // State: (dfa state, needle seen).
        let start = (self.start, false);
        let mut parents: HashMap<BfsKey, Option<(BfsKey, char)>> =
            HashMap::from([(start, None)]);
        let mut queue: VecDeque<(usize, bool)> = VecDeque::from([start]);
        while let Some((state, found)) = queue.pop_front() {
            if is_goal(state) && (needle.is_none() || found) {
                let mut chars: Vec<char> = Vec::new();
                let mut current = (state, found);
                while let Some(Some((parent, rep))) = parents.get(&current) {
                    chars.push(*rep);
                    current = *parent;
                }
                return Some(chars.iter().rev().collect());
            }
            for (cell_idx, (lo, hi)) in self.cells.iter().enumerate() {
                let rep = cell_representative(*lo, *hi, needle);
                let next = self.transitions[state][cell_idx];
                let next_found = found || Some(rep) == needle;
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    parents.entry((next, next_found))
                {
                    slot.insert(Some(((state, found), rep)));
                    queue.push_back((next, next_found));
                }
            }
        }
        None
    }

    fn pair_witness(
        &self,
        other: &Self,
        is_goal: impl Fn(bool, bool) -> bool,
        length: Option<(u64, Option<u64>)>,
        needle: Option<char>,
    ) -> Result<Option<String>, TooBig> {
        type Key = (usize, usize, u64, bool);
        let cells = refine_cells(&self.cells, &other.cells);
        let (min_len, max_len) = length.unwrap_or((0, None));
        // Length classes: lengths below min_len are distinguished
        // exactly; at or above min_len only the cap matters. The
        // search tracks the length capped at min_len (or at
        // max_len + 1 when a max exists), which keeps the state
        // space finite while preserving interval membership.
        let cap = max_len.map_or(min_len, |max| max.saturating_add(1));
        let start: Key = (self.start, other.start, 0, false);
        // Parent pointers keep expansions O(1) in memory even
        // for witnesses thousands of characters long.
        let mut parents: PairParents = HashMap::from([(start, None)]);
        let mut queue: VecDeque<Key> = VecDeque::from([start]);
        let mut expansions = 0usize;
        while let Some((sa, sb, len, found)) = queue.pop_front() {
            expansions += 1;
            if expansions > MAX_EXPANSIONS {
                return Err(TooBig {
                    cap: MAX_EXPANSIONS,
                });
            }
            let in_range =
                len >= min_len && max_len.is_none_or(|max| len <= max);
            if in_range
                && (needle.is_none() || found)
                && is_goal(self.accepting[sa], other.accepting[sb])
            {
                return Ok(Some(reconstruct(&parents, (sa, sb, len, found))));
            }
            if max_len.is_some_and(|max| len >= max) {
                continue;
            }
            for (lo, hi) in &cells {
                let rep = cell_representative(*lo, *hi, needle);
                let (Some(ca), Some(cb)) =
                    (self.cell_of(rep), other.cell_of(rep))
                else {
                    continue;
                };
                let next: Key = (
                    self.transitions[sa][ca],
                    other.transitions[sb][cb],
                    len.saturating_add(1).min(cap),
                    found || Some(rep) == needle,
                );
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    parents.entry(next)
                {
                    slot.insert(Some(((sa, sb, len, found), rep)));
                    queue.push_back(next);
                }
            }
        }
        Ok(None)
    }
}

/// Rebuilds the witness string for a BFS goal key by walking
/// parent pointers back to the start.
/// BFS parent pointers for pair searches.
type PairParents = HashMap<
    (usize, usize, u64, bool),
    Option<((usize, usize, u64, bool), char)>,
>;

fn reconstruct(
    parents: &PairParents,
    goal: (usize, usize, u64, bool),
) -> String {
    let mut chars: Vec<char> = Vec::new();
    let mut current = goal;
    while let Some(Some((parent, rep))) = parents.get(&current) {
        chars.push(*rep);
        current = *parent;
    }
    chars.iter().rev().collect()
}

/// Picks a representative character for a partition cell.
///
/// When a needle is given and lies in the cell, the needle itself
/// is chosen so that "contains needle" searches can succeed.
fn cell_representative(lo: u32, hi: u32, needle: Option<char>) -> char {
    if let Some(needle) = needle {
        let v = needle as u32;
        if (lo..=hi).contains(&v) {
            return needle;
        }
    }
    let printable_lo = lo.max(0x20);
    let printable_hi = hi.min(0x7E);
    if printable_lo <= printable_hi {
        if let Some(c) = char::from_u32(printable_lo) {
            return c;
        }
    }
    char::from_u32(lo).unwrap_or('\0')
}

/// Refines two partitions into their common refinement.
fn refine_cells(a: &[(u32, u32)], b: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut bounds: Vec<u32> = Vec::new();
    for (lo, hi) in a.iter().chain(b.iter()) {
        bounds.push(*lo);
        bounds.push(hi.saturating_add(1));
    }
    bounds.sort_unstable();
    bounds.dedup();
    let mut cells = Vec::new();
    for pair in bounds.windows(2) {
        let (lo, next) = (pair[0], pair[1]);
        if lo < next && !(0xD800..=0xDFFF).contains(&lo) {
            cells.push((lo, next - 1));
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dfa_of(nfa: &Nfa) -> Dfa {
        nfa.to_dfa(DEFAULT_STATE_CAP).expect("dfa")
    }

    #[test]
    fn literal_and_concat() {
        let dfa = dfa_of(&Nfa::literal("ab").concat(Nfa::literal("c")));
        assert!(dfa.accepts("abc"));
        assert!(!dfa.accepts("ab"));
        assert!(!dfa.accepts("abcd"));
        assert_eq!(dfa.shortest_accepted().as_deref(), Some("abc"));
    }

    #[test]
    fn star_and_alternate() {
        let dfa = dfa_of(
            &Nfa::class(CharClass::range('0', '9'))
                .star()
                .concat(Nfa::literal("x")),
        );
        assert!(dfa.accepts("x"));
        assert!(dfa.accepts("123x"));
        assert!(!dfa.accepts("12a"));
    }

    #[test]
    fn complement_and_difference() {
        let digits = dfa_of(&Nfa::class(CharClass::range('0', '9')).plus());
        let even_len = dfa_of(
            &Nfa::class(CharClass::range('0', '9'))
                .concat(Nfa::class(CharClass::range('0', '9')))
                .star(),
        );
        let witness = digits
            .difference_witness(&even_len)
            .expect("search")
            .expect("witness");
        assert_eq!(witness.chars().count() % 2, 1);
        assert!(digits.accepts(&witness));
        assert!(!even_len.accepts(&witness));
        let not_digits = digits.complement();
        assert!(not_digits.accepts("abc"));
        assert!(!not_digits.accepts("42"));
    }

    #[test]
    fn bounded_witness() {
        let any = Dfa::any();
        let w = any
            .shortest_accepted_bounded(3, Some(5))
            .expect("search")
            .expect("witness");
        assert_eq!(w.chars().count(), 3);
        let w = any
            .shortest_accepted_bounded_containing(0, None, '"')
            .expect("search")
            .expect("witness");
        assert_eq!(w, "\"");
    }

    #[test]
    fn from_strings() {
        let dfa = Dfa::from_strings(["cat", "dog"]).expect("dfa");
        assert!(dfa.accepts("cat"));
        assert!(dfa.accepts("dog"));
        assert!(!dfa.accepts("cow"));
        assert_eq!(dfa.shortest_accepted().as_deref(), Some("cat"));
    }
}
