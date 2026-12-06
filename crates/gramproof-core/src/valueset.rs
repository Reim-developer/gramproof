//! Sets of JSON values as a tree automaton.
//!
//! A [`ValueSet`] denotes a set of JSON values. Primitive sets
//! (numbers, strings) are automata over their value spaces;
//! composite sets (arrays, objects) constrain structure and
//! recurse into element sets. Recursive schemas are represented
//! with [`ValueSet::Ref`] into a definition table, and negated
//! references with [`ValueSet::NegRef`], so complement and
//! intersection never need to unfold a recursive definition
//! eagerly. Operations that cannot finish within the budget
//! return [`Unknown`], which the checker reports as INCONCLUSIVE.

use std::collections::{BTreeMap, BTreeSet};

use num_rational::BigRational;
use serde_json::{Map, Value};

use crate::charclass::CharClass;
use crate::dfa::{Dfa, Nfa, DEFAULT_STATE_CAP};
use crate::numset::NumSet;
use crate::rational;

/// Index of a definition in [`Ctx::defs`].
pub type RefId = u32;

/// Shared context for value-set operations.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Definition table for recursive references.
    pub defs: Vec<ValueSet>,
    /// Productivity of each definition: a definition is productive
    /// when it has a finite witness that does not depend on
    /// itself. Computed by least fixpoint at compile time.
    pub productive: Vec<bool>,
}

impl Ctx {
    /// An empty context (no definitions).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            defs: Vec::new(),
            productive: Vec::new(),
        }
    }

    fn body(&self, id: RefId) -> Option<&ValueSet> {
        self.defs.get(usize::try_from(id).ok()?)
    }

    fn is_productive(&self, id: RefId) -> bool {
        self.productive
            .get(usize::try_from(id).unwrap_or(usize::MAX))
            .copied()
            .unwrap_or(false)
    }
}

/// Why an operation could not decide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unknown {
    /// The operation budget was exhausted.
    BudgetExhausted,
    /// An automaton exceeded its state cap.
    TooBig(String),
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BudgetExhausted => {
                write!(f, "operation budget exhausted")
            }
            Self::TooBig(what) => write!(f, "automaton too large: {what}"),
        }
    }
}

/// Result of a value-set operation.
pub type VResult<T> = Result<T, Unknown>;

/// Resource budget for value-set operations.
///
/// Budgets bound reference unfolding and total operation count.
/// Exhaustion yields [`Unknown::BudgetExhausted`]; the checker
/// never guesses past a budget.
#[derive(Debug, Clone)]
pub struct Budget {
    unfolds: u32,
    ops: u32,
}

impl Budget {
    /// A fresh budget with the given limits.
    #[must_use]
    pub const fn new(unfolds: u32, ops: u32) -> Self {
        Self { unfolds, ops }
    }

    /// The default budget for one check direction.
    #[must_use]
    pub const fn standard() -> Self {
        Self::new(100_000, 2_000_000)
    }

    fn spend_unfold(&mut self) -> VResult<()> {
        self.unfolds = self
            .unfolds
            .checked_sub(1)
            .ok_or(Unknown::BudgetExhausted)?;
        Ok(())
    }

    fn spend_op(&mut self) -> VResult<()> {
        self.spend_ops(1)
    }

    fn spend_ops(&mut self, count: u32) -> VResult<()> {
        self.ops = self
            .ops
            .checked_sub(count)
            .ok_or(Unknown::BudgetExhausted)?;
        Ok(())
    }
}

/// A set of JSON values.
#[derive(Clone, Debug)]
pub enum ValueSet {
    /// The empty set.
    Empty,
    /// All JSON values.
    Any,
    /// Only `null`.
    Null,
    /// Booleans admitted by the mask (bit 0: false, bit 1: true).
    Bool(u8),
    /// Numbers in the set.
    Num(NumSet),
    /// Strings in the set.
    Str(StrSet),
    /// Arrays in the set.
    Arr(ArrSet),
    /// Objects in the set.
    Obj(ObjSet),
    /// A finite set of canonical values.
    Enum(Vec<Value>),
    /// Union of member sets.
    Union(Vec<Self>),
    /// Intersection of member sets.
    Inter(Vec<Self>),
    /// Reference to a definition.
    Ref(RefId),
    /// Complement of a referenced definition.
    NegRef(RefId),
}

impl ValueSet {
    /// The set of all values of one JSON type.
    #[must_use]
    pub fn of_type(kind: JsonType) -> Self {
        match kind {
            JsonType::Null => Self::Null,
            JsonType::Bool => Self::Bool(0b11),
            JsonType::Num => Self::Num(NumSet::any()),
            JsonType::Str => Self::Str(StrSet::any()),
            JsonType::Arr => Self::Arr(ArrSet::any()),
            JsonType::Obj => Self::Obj(ObjSet::any()),
        }
    }

    /// The singleton set of one value.
    #[must_use]
    pub fn single(value: &Value) -> Self {
        Self::Enum(vec![canonicalize(value)])
    }

    /// True when this is the empty set syntactically.
    #[must_use]
    pub const fn is_syntactically_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    /// True when this is the universal set syntactically.
    #[must_use]
    pub const fn is_syntactically_any(&self) -> bool {
        matches!(self, Self::Any)
    }
}

/// The six JSON value types (numbers unify integer and number;
/// integrality is a [`NumSet`] mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonType {
    /// `null`
    Null,
    /// `true` / `false`
    Bool,
    /// Numbers.
    Num,
    /// Strings.
    Str,
    /// Arrays.
    Arr,
    /// Objects.
    Obj,
}

impl JsonType {
    /// All types in witness-preference order.
    pub const ALL: [Self; 6] = [
        Self::Null,
        Self::Bool,
        Self::Num,
        Self::Str,
        Self::Arr,
        Self::Obj,
    ];

    /// The type of a JSON value.
    #[must_use]
    pub const fn of(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(_) => Self::Bool,
            Value::Number(_) => Self::Num,
            Value::String(_) => Self::Str,
            Value::Array(_) => Self::Arr,
            Value::Object(_) => Self::Obj,
        }
    }
}

/// Builds a JSON number value from a canonical decimal string.
///
/// # Panics
/// Panics when `text` is not a canonical decimal produced by
/// this crate.
#[must_use]
pub fn number_from_decimal(text: &str) -> Value {
    serde_json::from_str(text).expect("canonical decimal parses")
}

/// Canonicalizes a JSON value: numbers become canonical decimals,
/// object keys are sorted recursively.
#[must_use]
pub fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Number(number) => {
            let text = number.to_string();
            rational::parse_json_number(&text)
                .and_then(|r| rational::to_decimal_string(&r))
                .map_or_else(
                    || value.clone(),
                    |canonical| number_from_decimal(&canonical),
                )
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(canonicalize).collect())
        }
        Value::Object(map) => {
            let mut sorted: Vec<(&String, &Value)> = map.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(b.0));
            let mut out = Map::new();
            for (key, item) in sorted {
                out.insert(key.clone(), canonicalize(item));
            }
            Value::Object(out)
        }
        _ => value.clone(),
    }
}

/// Serializes a value compactly in canonical form.
///
/// # Panics
/// Panics if serialization of a canonical value fails, which
/// `serde_json` rules out for in-memory values.
#[must_use]
pub fn serialize_value(value: &Value) -> String {
    serde_json::to_string(&canonicalize(value))
        .expect("canonical value serializes")
}

/// The exact rational of a JSON number value.
#[must_use]
pub fn number_value(value: &Value) -> Option<BigRational> {
    match value {
        Value::Number(number) => {
            rational::parse_json_number(&number.to_string())
        }
        _ => None,
    }
}

/// Picks the smaller witness by serialized length, then text.
fn smaller_witness(a: Value, b: Value) -> Value {
    let sa = serialize_value(&a);
    let sb = serialize_value(&b);
    if (sb.len(), &sb) < (sa.len(), &sa) {
        b
    } else {
        a
    }
}

/// A set of strings: a union of DFA × length-interval atoms.
#[derive(Clone, Debug)]
pub struct StrSet {
    atoms: Vec<StrAtom>,
}

#[derive(Clone, Debug)]
struct StrAtom {
    dfa: Dfa,
    min_len: u64,
    max_len: Option<u64>,
}

impl StrSet {
    /// All strings.
    #[must_use]
    pub fn any() -> Self {
        Self {
            atoms: vec![StrAtom {
                dfa: Dfa::any(),
                min_len: 0,
                max_len: None,
            }],
        }
    }

    /// No strings.
    #[must_use]
    pub const fn empty() -> Self {
        Self { atoms: Vec::new() }
    }

    /// Strings containing no character that needs a JSON
    /// escape (quote, backslash, or control characters).
    ///
    /// # Panics
    /// Panics if the fixed clean-string automaton exceeds the
    /// state cap, which its two-state construction rules out.
    #[must_use]
    pub fn clean() -> Self {
        let excluded = CharClass::from_intervals(vec![
            (0x00, 0x1F),
            (0x22, 0x22),
            (0x5C, 0x5C),
        ]);
        let dfa = Nfa::class(excluded.complement())
            .star()
            .to_dfa(DEFAULT_STATE_CAP)
            .expect("clean DFA is small");
        Self::from_dfa(dfa)
    }

    /// Strings accepted by the DFA.
    #[must_use]
    pub fn from_dfa(dfa: Dfa) -> Self {
        Self {
            atoms: vec![StrAtom {
                dfa,
                min_len: 0,
                max_len: None,
            }],
        }
    }

    /// Strings with length (in code points) in the interval.
    #[must_use]
    pub fn with_lengths(min_len: u64, max_len: Option<u64>) -> Self {
        Self {
            atoms: vec![StrAtom {
                dfa: Dfa::any(),
                min_len,
                max_len,
            }],
        }
    }

    /// True when the set contains the string.
    #[must_use]
    pub fn contains(&self, text: &str) -> bool {
        let len = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
        self.atoms.iter().any(|atom| {
            len >= atom.min_len
                && atom.max_len.is_none_or(|max| len <= max)
                && atom.dfa.accepts(text)
        })
    }

    /// Intersection of two string sets.
    ///
    /// # Errors
    /// Returns [`Unknown::TooBig`] when a DFA product exceeds the
    /// state cap.
    pub fn intersect(&self, other: &Self) -> VResult<Self> {
        if self.is_any() {
            return Ok(other.clone());
        }
        if other.is_any() {
            return Ok(self.clone());
        }
        let mut atoms = Vec::new();
        for a in &self.atoms {
            for b in &other.atoms {
                let min_len = a.min_len.max(b.min_len);
                let max_len = match (a.max_len, b.max_len) {
                    (Some(x), Some(y)) => Some(x.min(y)),
                    (x, None) => x,
                    (None, y) => y,
                };
                if max_len.is_some_and(|max| max < min_len) {
                    continue;
                }
                let dfa = a
                    .dfa
                    .intersect(&b.dfa)
                    .map_err(|_| Unknown::TooBig("string DFA".into()))?;
                atoms.push(StrAtom {
                    dfa,
                    min_len,
                    max_len,
                });
            }
        }
        Ok(Self { atoms })
    }

    /// Complement within all strings.
    ///
    /// # Errors
    /// Returns [`Unknown::TooBig`] when a DFA product exceeds the
    /// state cap.
    pub fn complement(&self) -> VResult<Self> {
        let mut result = Self::any();
        for atom in &self.atoms {
            let mut parts: Vec<StrAtom> = vec![StrAtom {
                dfa: atom.dfa.complement(),
                min_len: 0,
                max_len: None,
            }];
            if atom.min_len > 0 {
                parts.push(StrAtom {
                    dfa: atom.dfa.clone(),
                    min_len: 0,
                    max_len: Some(atom.min_len - 1),
                });
            }
            if let Some(max) = atom.max_len {
                parts.push(StrAtom {
                    dfa: atom.dfa.clone(),
                    min_len: max + 1,
                    max_len: None,
                });
            }
            result = result.intersect(&Self { atoms: parts })?;
        }
        Ok(result)
    }

    /// The shortest string in the set, if any.
    ///
    /// # Errors
    /// Returns [`Unknown::TooBig`] when a search exceeds its cap.
    pub fn witness(&self) -> VResult<Option<String>> {
        let mut best: Option<String> = None;
        for atom in &self.atoms {
            if atom.min_len > MAX_WITNESS_SIZE {
                // Any witness exceeds the materialization cap;
                // decide emptiness by reachability instead of
                // constructing a huge string.
                if atom.dfa.has_accepted_bounded(atom.min_len, atom.max_len) {
                    return Err(Unknown::TooBig(format!(
                        "string witness above {MAX_WITNESS_SIZE} \
                         characters"
                    )));
                }
                continue;
            }
            let found = atom
                .dfa
                .shortest_accepted_bounded(atom.min_len, atom.max_len)
                .map_err(|_| Unknown::TooBig("string search".into()))?;
            if let Some(text) = found {
                best = Some(match best {
                    None => text,
                    Some(current) => {
                        if (text.chars().count(), &text)
                            < (current.chars().count(), &current)
                        {
                            text
                        } else {
                            current
                        }
                    }
                });
            }
        }
        Ok(best)
    }

    /// The shortest string in the set containing `needle`.
    ///
    /// # Errors
    /// Returns [`Unknown::TooBig`] when a search exceeds its cap.
    pub fn witness_containing(&self, needle: char) -> VResult<Option<String>> {
        let mut best: Option<String> = None;
        for atom in &self.atoms {
            let found = atom
                .dfa
                .shortest_accepted_bounded_containing(
                    atom.min_len,
                    atom.max_len,
                    needle,
                )
                .map_err(|_| Unknown::TooBig("string search".into()))?;
            if let Some(text) = found {
                best = Some(match best {
                    None => text,
                    Some(current) => {
                        if (text.chars().count(), &text)
                            < (current.chars().count(), &current)
                        {
                            text
                        } else {
                            current
                        }
                    }
                });
            }
        }
        Ok(best)
    }

    /// True when the set is provably empty. Search failures count
    /// as non-empty so normalization never drops a live set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.atoms.iter().any(|atom| {
            atom.dfa.has_accepted_bounded(atom.min_len, atom.max_len)
        })
    }

    /// True when the set is all strings.
    #[must_use]
    pub fn is_any(&self) -> bool {
        self.atoms.len() == 1
            && self.atoms[0].min_len == 0
            && self.atoms[0].max_len.is_none()
            && self.atoms[0].dfa.is_any()
    }
}

/// One existential element requirement for arrays: some element at
/// index at least `min_index` belongs to `set`.
#[derive(Clone, Debug)]
struct ExistsReq {
    min_index: u64,
    set: ValueSet,
}

/// One array atom: length bounds, per-index prefix constraints, a
/// tail constraint, and existential requirements.
#[derive(Clone, Debug)]
struct ArrAtom {
    min_len: u64,
    max_len: Option<u64>,
    prefix: Vec<ValueSet>,
    tail: Box<ValueSet>,
    exists: Vec<ExistsReq>,
}

impl ArrAtom {
    fn any() -> Self {
        Self {
            min_len: 0,
            max_len: None,
            prefix: Vec::new(),
            tail: Box::new(ValueSet::Any),
            exists: Vec::new(),
        }
    }

    fn constraint_at(&self, index: usize) -> &ValueSet {
        self.prefix.get(index).unwrap_or(&self.tail)
    }
}

/// A set of arrays: a union of atoms.
#[derive(Clone, Debug)]
pub struct ArrSet {
    atoms: Vec<ArrAtom>,
}

impl ArrSet {
    /// All arrays.
    #[must_use]
    pub fn any() -> Self {
        Self {
            atoms: vec![ArrAtom::any()],
        }
    }

    /// No arrays.
    #[must_use]
    pub const fn empty() -> Self {
        Self { atoms: Vec::new() }
    }

    /// A single atom from parts (schema compilation entry point).
    #[must_use]
    pub fn atom(
        min_len: u64,
        max_len: Option<u64>,
        prefix: Vec<ValueSet>,
        tail: ValueSet,
    ) -> Self {
        Self {
            atoms: vec![ArrAtom {
                min_len,
                max_len,
                prefix,
                tail: Box::new(tail),
                exists: Vec::new(),
            }],
        }
    }
}

/// One existential requirement for objects: some key outside
/// `excluded` is present with a value in `set`.
#[derive(Clone, Debug)]
struct ExistsAdditional {
    excluded: BTreeSet<String>,
    set: ValueSet,
}

/// One object atom.
#[derive(Clone, Debug)]
struct ObjAtom {
    required: BTreeSet<String>,
    forbidden: BTreeSet<String>,
    props: BTreeMap<String, ValueSet>,
    additional: Box<ValueSet>,
    min_props: u64,
    max_props: Option<u64>,
    exists: Vec<ExistsAdditional>,
}

impl ObjAtom {
    fn any() -> Self {
        Self {
            required: BTreeSet::new(),
            forbidden: BTreeSet::new(),
            props: BTreeMap::new(),
            additional: Box::new(ValueSet::Any),
            min_props: 0,
            max_props: None,
            exists: Vec::new(),
        }
    }

    fn effective(&self, key: &str) -> &ValueSet {
        self.props.get(key).unwrap_or(&self.additional)
    }
}

/// A set of objects: a union of atoms.
#[derive(Clone, Debug)]
pub struct ObjSet {
    atoms: Vec<ObjAtom>,
}

impl ObjSet {
    /// All objects.
    #[must_use]
    pub fn any() -> Self {
        Self {
            atoms: vec![ObjAtom::any()],
        }
    }

    /// No objects.
    #[must_use]
    pub const fn empty() -> Self {
        Self { atoms: Vec::new() }
    }

    /// A single atom from parts (schema compilation entry point).
    #[must_use]
    pub fn atom(
        required: BTreeSet<String>,
        props: BTreeMap<String, ValueSet>,
        additional: ValueSet,
        min_props: u64,
        max_props: Option<u64>,
    ) -> Self {
        Self {
            atoms: vec![ObjAtom {
                required,
                forbidden: BTreeSet::new(),
                props,
                additional: Box::new(additional),
                min_props,
                max_props,
                exists: Vec::new(),
            }],
        }
    }
}

// ------------------------------------------------------------------
// Membership
// ------------------------------------------------------------------

/// Maximum consecutive reference unfolds without consuming value
/// structure during membership checks.
const MAX_UNFOLDS_PER_DESCENT: u32 = 256;

impl ValueSet {
    /// True when the set contains the value.
    ///
    /// # Errors
    /// Returns [`Unknown`] when the budget is exhausted.
    pub fn contains(
        &self,
        value: &Value,
        ctx: &Ctx,
        budget: &mut Budget,
    ) -> VResult<bool> {
        self.contains_inner(value, ctx, budget, 0)
    }

    fn contains_inner(
        &self,
        value: &Value,
        ctx: &Ctx,
        budget: &mut Budget,
        unfolds: u32,
    ) -> VResult<bool> {
        budget.spend_op()?;
        match self {
            Self::Empty => Ok(false),
            Self::Any => Ok(true),
            Self::Null => Ok(value.is_null()),
            Self::Bool(mask) => Ok(match value {
                Value::Bool(false) => mask & 0b01 != 0,
                Value::Bool(true) => mask & 0b10 != 0,
                _ => false,
            }),
            Self::Num(set) => {
                Ok(number_value(value).is_some_and(|n| set.contains(&n)))
            }
            Self::Str(set) => Ok(match value {
                Value::String(text) => set.contains(text),
                _ => false,
            }),
            Self::Arr(set) => match value {
                Value::Array(items) => arr_contains(set, items, ctx, budget),
                _ => Ok(false),
            },
            Self::Obj(set) => match value {
                Value::Object(map) => obj_contains(set, map, ctx, budget),
                _ => Ok(false),
            },
            Self::Enum(values) => {
                let canonical = canonicalize(value);
                let key = serialize_value(&canonical);
                Ok(values
                    .binary_search_by(|candidate| {
                        let text = serialize_value(candidate);
                        (text.len(), text).cmp(&(key.len(), key.clone()))
                    })
                    .is_ok())
            }
            Self::Union(members) => {
                for member in members {
                    if member.contains_inner(value, ctx, budget, unfolds)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::Inter(members) => {
                for member in members {
                    if !member.contains_inner(value, ctx, budget, unfolds)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Ref(id) => {
                if unfolds >= MAX_UNFOLDS_PER_DESCENT {
                    return Err(Unknown::BudgetExhausted);
                }
                budget.spend_unfold()?;
                ctx.body(*id).map_or_else(
                    || Err(Unknown::BudgetExhausted),
                    |body| body.contains_inner(value, ctx, budget, unfolds + 1),
                )
            }
            Self::NegRef(id) => {
                if unfolds >= MAX_UNFOLDS_PER_DESCENT {
                    return Err(Unknown::BudgetExhausted);
                }
                budget.spend_unfold()?;
                ctx.body(*id).map_or_else(
                    || Err(Unknown::BudgetExhausted),
                    |body| {
                        Ok(!body.contains_inner(
                            value,
                            ctx,
                            budget,
                            unfolds + 1,
                        )?)
                    },
                )
            }
        }
    }
}

fn arr_contains(
    set: &ArrSet,
    items: &[Value],
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<bool> {
    let len = u64::try_from(items.len()).unwrap_or(u64::MAX);
    for atom in &set.atoms {
        if len < atom.min_len || atom.max_len.is_some_and(|max| len > max) {
            continue;
        }
        let mut ok = true;
        for (index, item) in items.iter().enumerate() {
            if !atom
                .constraint_at(index)
                .contains_inner(item, ctx, budget, 0)?
            {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        for req in &atom.exists {
            let mut found = false;
            for (index, item) in items.iter().enumerate() {
                if u64::try_from(index).unwrap_or(u64::MAX) >= req.min_index
                    && req.set.contains_inner(item, ctx, budget, 0)?
                {
                    found = true;
                    break;
                }
            }
            if !found {
                ok = false;
                break;
            }
        }
        if ok {
            return Ok(true);
        }
    }
    Ok(false)
}

fn obj_contains(
    set: &ObjSet,
    map: &Map<String, Value>,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<bool> {
    let count = u64::try_from(map.len()).unwrap_or(u64::MAX);
    for atom in &set.atoms {
        if count < atom.min_props
            || atom.max_props.is_some_and(|max| count > max)
        {
            continue;
        }
        if !atom.required.iter().all(|key| map.contains_key(key)) {
            continue;
        }
        if atom.forbidden.iter().any(|key| map.contains_key(key)) {
            continue;
        }
        let mut ok = true;
        for (key, item) in map {
            if !atom.effective(key).contains_inner(item, ctx, budget, 0)? {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        for req in &atom.exists {
            let mut found = false;
            for (key, item) in map {
                if !req.excluded.contains(key)
                    && req.set.contains_inner(item, ctx, budget, 0)?
                {
                    found = true;
                    break;
                }
            }
            if !found {
                ok = false;
                break;
            }
        }
        if ok {
            return Ok(true);
        }
    }
    Ok(false)
}

// ------------------------------------------------------------------
// Union / intersection constructors
// ------------------------------------------------------------------

/// Builds a normalized union.
///
/// # Panics
/// Panics if the normalized member count is inconsistent,
/// which the construction rules out.
#[must_use]
pub fn union_of(members: Vec<ValueSet>) -> ValueSet {
    let mut flat: Vec<ValueSet> = Vec::new();
    let mut num: Option<NumSet> = None;
    let mut strings: Vec<StrAtom> = Vec::new();
    let mut arrays: Vec<ArrAtom> = Vec::new();
    let mut objects: Vec<ObjAtom> = Vec::new();
    let mut bool_mask: u8 = 0;
    let mut has_null = false;
    let mut enum_values: Vec<Value> = Vec::new();
    let mut stack = members;
    while let Some(member) = stack.pop() {
        match member {
            ValueSet::Empty => {}
            ValueSet::Any => return ValueSet::Any,
            ValueSet::Union(inner) => stack.extend(inner),
            ValueSet::Num(set) => {
                num = Some(match num {
                    None => set,
                    Some(existing) => existing.union(&set),
                });
            }
            ValueSet::Str(set) => strings.extend(set.atoms),
            ValueSet::Arr(set) => arrays.extend(set.atoms),
            ValueSet::Obj(set) => objects.extend(set.atoms),
            ValueSet::Bool(mask) => bool_mask |= mask,
            ValueSet::Null => has_null = true,
            ValueSet::Enum(values) => enum_values.extend(values),
            other => flat.push(other),
        }
    }
    let mut out: Vec<ValueSet> = Vec::new();
    if has_null {
        out.push(ValueSet::Null);
    }
    if bool_mask != 0 {
        out.push(ValueSet::Bool(bool_mask));
    }
    if let Some(set) = num {
        out.push(ValueSet::Num(set));
    }
    if !strings.is_empty() {
        out.push(ValueSet::Str(StrSet { atoms: strings }));
    }
    if !arrays.is_empty() {
        out.push(ValueSet::Arr(ArrSet { atoms: arrays }));
    }
    if !objects.is_empty() {
        out.push(ValueSet::Obj(ObjSet { atoms: objects }));
    }
    if !enum_values.is_empty() {
        out.push(ValueSet::Enum(normalize_enum(enum_values)));
    }
    out.extend(flat);
    match out.len() {
        0 => ValueSet::Empty,
        1 => out.pop().expect("one member"),
        _ => ValueSet::Union(out),
    }
}

/// Builds a normalized intersection.
///
/// Unions are distributed and concrete kinds are folded, so
/// `Inter[Union[all kinds], Obj]` normalizes to the `Obj`
/// member alone instead of exploding at witness time.
/// Distribution is budgeted; past the budget the intersection
/// stays symbolic and witness search distributes it under its
/// own budget.
#[must_use]
pub fn inter_of(members: Vec<ValueSet>) -> ValueSet {
    let mut expansions = 0usize;
    inter_of_inner(members, &mut expansions)
}

/// Maximum union-distribution expansions in [`inter_of`].
const MAX_INTER_EXPANSIONS: usize = 4096;

fn inter_of_inner(members: Vec<ValueSet>, expansions: &mut usize) -> ValueSet {
    let mut flat: Vec<ValueSet> = Vec::new();
    let mut stack = members;
    while let Some(member) = stack.pop() {
        match member {
            ValueSet::Any => {}
            ValueSet::Empty => return ValueSet::Empty,
            ValueSet::Inter(inner) => stack.extend(inner),
            other => flat.push(other),
        }
    }
    let Some(mut members) = fold_inter_kinds(flat) else {
        return ValueSet::Empty;
    };
    // Distribute over a union member.
    if *expansions < MAX_INTER_EXPANSIONS {
        if let Some(pos) =
            members.iter().position(|m| matches!(m, ValueSet::Union(_)))
        {
            let ValueSet::Union(branches) = members.remove(pos) else {
                unreachable!("position matched a union");
            };
            *expansions += branches.len();
            return union_of(
                branches
                    .into_iter()
                    .map(|branch| {
                        let mut next = members.clone();
                        next.push(branch);
                        inter_of_inner(next, expansions)
                    })
                    .collect(),
            );
        }
    }
    match members.len() {
        0 => ValueSet::Any,
        1 => members.pop().expect("one member"),
        _ => ValueSet::Inter(members),
    }
}

/// Folds concrete kinds and reference contradictions in a
/// flattened intersection member list. Returns `None` when
/// the intersection is empty.
fn fold_inter_kinds(flat: Vec<ValueSet>) -> Option<Vec<ValueSet>> {
    let mut kind: Option<JsonType> = None;
    let mut bool_mask: u8 = 0b11;
    let mut num: Option<NumSet> = None;
    let mut strings: Option<StrSet> = None;
    let mut rest: Vec<ValueSet> = Vec::new();
    for member in flat {
        let member_kind = match &member {
            ValueSet::Null => Some(JsonType::Null),
            ValueSet::Bool(_) => Some(JsonType::Bool),
            ValueSet::Num(_) => Some(JsonType::Num),
            ValueSet::Str(_) => Some(JsonType::Str),
            ValueSet::Arr(_) => Some(JsonType::Arr),
            ValueSet::Obj(_) => Some(JsonType::Obj),
            _ => None,
        };
        if let Some(member_kind) = member_kind {
            match kind {
                None => kind = Some(member_kind),
                Some(existing) if existing != member_kind => return None,
                Some(_) => {}
            }
        }
        match member {
            ValueSet::Null => {}
            ValueSet::Bool(mask) => bool_mask &= mask,
            ValueSet::Num(set) => {
                num = Some(match num {
                    None => set,
                    Some(existing) => existing.intersect(&set),
                });
            }
            ValueSet::Str(set) => {
                strings = Some(strings.map_or_else(
                    || set.clone(),
                    |existing| {
                        existing.intersect(&set).unwrap_or_else(|_| {
                            rest.push(ValueSet::Str(existing));
                            set.clone()
                        })
                    },
                ));
            }
            other => rest.push(other),
        }
    }
    if kind == Some(JsonType::Bool) && bool_mask == 0 {
        return None;
    }
    if let Some(set) = &num {
        if set.is_empty() {
            return None;
        }
    }
    if let Some(set) = &strings {
        if set.is_empty() {
            return None;
        }
    }
    let mut members = dedupe_refs(rest)?;
    match kind {
        Some(JsonType::Null) => members.push(ValueSet::Null),
        Some(JsonType::Bool) => members.push(ValueSet::Bool(bool_mask)),
        Some(JsonType::Num) => {
            if let Some(set) = num {
                members.push(ValueSet::Num(set));
            }
        }
        Some(JsonType::Str) => {
            if let Some(set) = strings {
                members.push(ValueSet::Str(set));
            }
        }
        _ => {}
    }
    Some(members)
}

/// Removes duplicate references; returns `None` when a
/// reference and its negation both appear.
fn dedupe_refs(mut rest: Vec<ValueSet>) -> Option<Vec<ValueSet>> {
    let mut refs: Vec<RefId> = Vec::new();
    let mut neg_refs: Vec<RefId> = Vec::new();
    for member in &rest {
        match member {
            ValueSet::Ref(id) => refs.push(*id),
            ValueSet::NegRef(id) => neg_refs.push(*id),
            _ => {}
        }
    }
    if refs.iter().any(|id| neg_refs.contains(id)) {
        return None;
    }
    let mut seen_refs: Vec<RefId> = Vec::new();
    let mut seen_neg_refs: Vec<RefId> = Vec::new();
    rest.retain(|member| match member {
        ValueSet::Ref(id) => {
            if seen_refs.contains(id) {
                false
            } else {
                seen_refs.push(*id);
                true
            }
        }
        ValueSet::NegRef(id) => {
            if seen_neg_refs.contains(id) {
                false
            } else {
                seen_neg_refs.push(*id);
                true
            }
        }
        _ => true,
    });
    Some(rest)
}

/// GBNF `allOf` merge model (llama.cpp converter
/// `_visit_all_of`).
///
/// Object branches contribute their properties, all of which
/// become required; branch `additionalProperties` and
/// non-object leaves beside object branches are dropped. Enum
/// branches intersect. A single non-object leaf is used as-is;
/// numeric leaves merge by range intersection. Other shapes
/// return `None` (the caller reports INCONCLUSIVE).
#[must_use]
pub fn gbnf_all_of_merge(branches: &[ValueSet]) -> Option<ValueSet> {
    let empty_object = || {
        ValueSet::Obj(ObjSet::atom(
            BTreeSet::new(),
            BTreeMap::new(),
            ValueSet::Empty,
            0,
            None,
        ))
    };
    let mut objects: Vec<&ObjAtom> = Vec::new();
    let mut enums: Vec<&Vec<Value>> = Vec::new();
    let mut leaves: Vec<&ValueSet> = Vec::new();
    let mut skipped_any = false;
    for branch in branches {
        match branch {
            ValueSet::Any => skipped_any = true,
            ValueSet::Obj(set) => {
                if set.atoms.len() != 1 {
                    return None;
                }
                let atom = &set.atoms[0];
                if !atom.exists.is_empty() || !atom.forbidden.is_empty() {
                    return None;
                }
                objects.push(atom);
            }
            ValueSet::Enum(values) => enums.push(values),
            ValueSet::Null
            | ValueSet::Bool(_)
            | ValueSet::Num(_)
            | ValueSet::Str(_)
            | ValueSet::Arr(_) => leaves.push(branch),
            _ => return None,
        }
    }
    if !enums.is_empty() {
        if !objects.is_empty() || !leaves.is_empty() || skipped_any {
            return None;
        }
        let mut intersection: Vec<Value> = enums[0].clone();
        for values in &enums[1..] {
            intersection.retain(|value| {
                values.iter().any(|other| {
                    serialize_value(&canonicalize(other))
                        == serialize_value(&canonicalize(value))
                })
            });
        }
        if intersection.is_empty() {
            return Some(empty_object());
        }
        return Some(ValueSet::Enum(normalize_enum(intersection)));
    }
    if !objects.is_empty() {
        let mut props: BTreeMap<String, Vec<ValueSet>> = BTreeMap::new();
        for atom in &objects {
            for (key, constraint) in &atom.props {
                props
                    .entry(key.clone())
                    .or_default()
                    .push(constraint.clone());
            }
        }
        let required: BTreeSet<String> = props.keys().cloned().collect();
        let merged_props: BTreeMap<String, ValueSet> = props
            .into_iter()
            .map(|(key, constraints)| (key, inter_of(constraints)))
            .collect();
        return Some(ValueSet::Obj(ObjSet::atom(
            required,
            merged_props,
            ValueSet::Empty,
            0,
            None,
        )));
    }
    if leaves.len() == 1 {
        return Some(leaves[0].clone());
    }
    if !leaves.is_empty()
        && leaves.iter().all(|leaf| matches!(leaf, ValueSet::Num(_)))
    {
        return Some(inter_of(
            leaves.iter().map(|leaf| (*leaf).clone()).collect(),
        ));
    }
    Some(empty_object())
}

/// Canonicalizes, deduplicates, and sorts enumeration values
/// by (serialized length, serialized text), so membership is
/// a binary search and the first value is the smallest
/// witness.
pub(crate) fn normalize_enum(values: Vec<Value>) -> Vec<Value> {
    let mut keyed: Vec<(String, Value)> = values
        .into_iter()
        .map(|value| {
            let canonical = canonicalize(&value);
            (serialize_value(&canonical), canonical)
        })
        .collect();
    keyed.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
    keyed.dedup_by(|a, b| a.0 == b.0);
    keyed.into_iter().map(|(_, value)| value).collect()
}

impl ValueSet {
    /// Intersection of two sets, materializing where possible.
    ///
    /// # Errors
    /// Returns [`Unknown`] when the budget is exhausted or an
    /// automaton exceeds its cap.
    pub fn intersect(
        &self,
        other: &Self,
        ctx: &Ctx,
        budget: &mut Budget,
    ) -> VResult<Self> {
        budget.spend_op()?;
        match (self, other) {
            (Self::Empty, _) | (_, Self::Empty) => Ok(Self::Empty),
            (Self::Any, _) => Ok(other.clone()),
            (_, Self::Any) => Ok(self.clone()),
            (Self::Enum(values), _) => filter_enum(values, other, ctx, budget),
            (_, Self::Enum(values)) => filter_enum(values, self, ctx, budget),
            (Self::Union(members), _) => {
                let mut parts = Vec::new();
                for member in members {
                    parts.push(member.intersect(other, ctx, budget)?);
                }
                Ok(union_of(parts))
            }
            (_, Self::Union(members)) => {
                let mut parts = Vec::new();
                for member in members {
                    parts.push(self.intersect(member, ctx, budget)?);
                }
                Ok(union_of(parts))
            }
            (Self::Inter(members), _) => {
                let mut all = members.clone();
                all.push(other.clone());
                Ok(inter_of(all))
            }
            (_, Self::Inter(members)) => {
                let mut all = members.clone();
                all.push(self.clone());
                Ok(inter_of(all))
            }
            (Self::Ref(a), Self::Ref(b)) if a == b => Ok(self.clone()),
            (Self::NegRef(a), Self::NegRef(b)) if a == b => Ok(self.clone()),
            (Self::Ref(a), Self::NegRef(b))
            | (Self::NegRef(a), Self::Ref(b))
                if a == b =>
            {
                Ok(Self::Empty)
            }
            (Self::Ref(_) | Self::NegRef(_), _)
            | (_, Self::Ref(_) | Self::NegRef(_)) => {
                Ok(inter_of(vec![self.clone(), other.clone()]))
            }
            (Self::Null, Self::Null) => Ok(Self::Null),
            (Self::Bool(a), Self::Bool(b)) => {
                let mask = a & b;
                Ok(if mask == 0 {
                    Self::Empty
                } else {
                    Self::Bool(mask)
                })
            }
            (Self::Num(a), Self::Num(b)) => {
                let set = a.intersect(b);
                Ok(if set.is_empty() {
                    Self::Empty
                } else {
                    Self::Num(set)
                })
            }
            (Self::Str(a), Self::Str(b)) => {
                let set = a.intersect(b)?;
                Ok(if set.is_empty() {
                    Self::Empty
                } else {
                    Self::Str(set)
                })
            }
            (Self::Arr(a), Self::Arr(b)) => {
                let set = arr_intersect(a, b, ctx, budget)?;
                Ok(if set.atoms.is_empty() {
                    Self::Empty
                } else {
                    Self::Arr(set)
                })
            }
            (Self::Obj(a), Self::Obj(b)) => {
                let set = obj_intersect(a, b, ctx, budget)?;
                Ok(if set.atoms.is_empty() {
                    Self::Empty
                } else {
                    Self::Obj(set)
                })
            }
            // Different concrete kinds never intersect.
            _ => Ok(Self::Empty),
        }
    }

    /// Complement of the set.
    ///
    /// # Errors
    /// Returns [`Unknown`] when the budget is exhausted or an
    /// automaton exceeds its cap.
    pub fn complement(&self, ctx: &Ctx, budget: &mut Budget) -> VResult<Self> {
        budget.spend_op()?;
        match self {
            Self::Empty => Ok(Self::Any),
            Self::Any => Ok(Self::Empty),
            Self::Null => Ok(others_except(JsonType::Null)),
            Self::Bool(mask) => {
                let rest = !mask & 0b11;
                let mut parts = vec![others_except(JsonType::Bool)];
                if rest != 0 {
                    parts.push(Self::Bool(rest));
                }
                Ok(union_of(parts))
            }
            Self::Num(set) => {
                let complement = set.complement();
                let mut parts = vec![others_except(JsonType::Num)];
                if !complement.is_empty() {
                    parts.push(Self::Num(complement));
                }
                Ok(union_of(parts))
            }
            Self::Str(set) => {
                let complement = set.complement()?;
                let mut parts = vec![others_except(JsonType::Str)];
                if !complement.is_empty() {
                    parts.push(Self::Str(complement));
                }
                Ok(union_of(parts))
            }
            Self::Arr(set) => {
                let complement = arr_complement(set, ctx, budget)?;
                let mut parts = vec![others_except(JsonType::Arr)];
                if !complement.atoms.is_empty() {
                    parts.push(Self::Arr(complement));
                }
                Ok(union_of(parts))
            }
            Self::Obj(set) => {
                let complement = obj_complement(set, ctx, budget)?;
                let mut parts = vec![others_except(JsonType::Obj)];
                if !complement.atoms.is_empty() {
                    parts.push(Self::Obj(complement));
                }
                Ok(union_of(parts))
            }
            Self::Enum(values) => enum_complement(values, ctx, budget),
            Self::Union(members) => {
                let mut parts = Vec::new();
                for member in members {
                    parts.push(member.complement(ctx, budget)?);
                }
                Ok(inter_of(parts))
            }
            Self::Inter(members) => {
                let mut parts = Vec::new();
                for member in members {
                    parts.push(member.complement(ctx, budget)?);
                }
                Ok(union_of(parts))
            }
            Self::Ref(id) => Ok(Self::NegRef(*id)),
            Self::NegRef(id) => Ok(Self::Ref(*id)),
        }
    }
}

/// All values whose type differs from `kind`.
fn others_except(kind: JsonType) -> ValueSet {
    union_of(
        JsonType::ALL
            .iter()
            .filter(|candidate| **candidate != kind)
            .map(|candidate| ValueSet::of_type(*candidate))
            .collect(),
    )
}

fn filter_enum(
    values: &[Value],
    other: &ValueSet,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ValueSet> {
    let mut kept = Vec::new();
    for value in values {
        if other.contains(value, ctx, budget)? {
            kept.push(value.clone());
        }
    }
    Ok(if kept.is_empty() {
        ValueSet::Empty
    } else {
        ValueSet::Enum(kept)
    })
}

/// Complement of a finite enumeration, grouped by kind so
/// large enumerations stay linear: scalar kinds complement
/// through their set operations, and only array/object values
/// go through per-value singleton complements.
fn enum_complement(
    values: &[Value],
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ValueSet> {
    let mut has_null = false;
    let mut bool_present: u8 = 0;
    let mut numbers: Vec<BigRational> = Vec::new();
    let mut strings: Vec<&str> = Vec::new();
    let mut arrays: Vec<&Value> = Vec::new();
    let mut objects: Vec<&Value> = Vec::new();
    for value in values {
        match value {
            Value::Null => has_null = true,
            Value::Bool(false) => bool_present |= 0b01,
            Value::Bool(true) => bool_present |= 0b10,
            Value::Number(_) => {
                if let Some(number) = number_value(value) {
                    numbers.push(number);
                }
            }
            Value::String(text) => strings.push(text),
            Value::Array(_) => arrays.push(value),
            Value::Object(_) => objects.push(value),
        }
    }
    let mut parts: Vec<ValueSet> = Vec::new();
    if !has_null {
        parts.push(ValueSet::Null);
    }
    let bool_absent = !bool_present & 0b11;
    if bool_absent != 0 {
        parts.push(ValueSet::Bool(bool_absent));
    }
    let num_set = numbers
        .iter()
        .fold(NumSet::empty(), |acc, n| acc.union(&NumSet::single(n)));
    let num_complement = num_set.complement();
    if !num_complement.is_empty() {
        parts.push(ValueSet::Num(num_complement));
    }
    if strings.is_empty() {
        parts.push(ValueSet::Str(StrSet::any()));
    } else {
        let dfa = Dfa::from_strings(strings.iter().copied())
            .map_err(|_| Unknown::TooBig("string DFA".into()))?;
        let complement = StrSet::from_dfa(dfa).complement()?;
        if !complement.is_empty() {
            parts.push(ValueSet::Str(complement));
        }
    }
    parts.push(composite_complement(
        &arrays,
        ValueSet::Arr(ArrSet::any()),
        ctx,
        budget,
    )?);
    parts.push(composite_complement(
        &objects,
        ValueSet::Obj(ObjSet::any()),
        ctx,
        budget,
    )?);
    Ok(union_of(parts))
}

/// The part of a composite kind's complement: the kind set
/// minus each enumerated value of that kind.
fn composite_complement(
    values: &[&Value],
    kind_set: ValueSet,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ValueSet> {
    let mut result = kind_set;
    for value in values {
        let negated = complement_single(value, budget)?;
        result = result.intersect(&negated, ctx, budget)?;
    }
    Ok(result)
}

/// Complement of the singleton set of one value.
fn complement_single(value: &Value, budget: &mut Budget) -> VResult<ValueSet> {
    budget.spend_op()?;
    match value {
        Value::Null => Ok(others_except(JsonType::Null)),
        Value::Bool(b) => {
            let mask = if *b { 0b01 } else { 0b10 };
            Ok(union_of(vec![
                others_except(JsonType::Bool),
                ValueSet::Bool(mask),
            ]))
        }
        Value::Number(_) => {
            let number = number_value(value).expect("number value");
            let complement = NumSet::single(&number).complement();
            Ok(union_of(vec![
                others_except(JsonType::Num),
                ValueSet::Num(complement),
            ]))
        }
        Value::String(text) => {
            let single = Dfa::from_strings([text.as_str()])
                .map_err(|_| Unknown::TooBig("string DFA".into()))?;
            let complement = StrSet::from_dfa(single).complement()?;
            Ok(union_of(vec![
                others_except(JsonType::Str),
                ValueSet::Str(complement),
            ]))
        }
        Value::Array(items) => {
            let len = u64::try_from(items.len()).unwrap_or(u64::MAX);
            let mut atoms: Vec<ArrAtom> = Vec::new();
            if len > 0 {
                atoms.push(ArrAtom {
                    min_len: 0,
                    max_len: Some(len - 1),
                    prefix: Vec::new(),
                    tail: Box::new(ValueSet::Any),
                    exists: Vec::new(),
                });
            }
            atoms.push(ArrAtom {
                min_len: len + 1,
                max_len: None,
                prefix: Vec::new(),
                tail: Box::new(ValueSet::Any),
                exists: Vec::new(),
            });
            for (index, item) in items.iter().enumerate() {
                let negated = complement_single(item, budget)?;
                let mut prefix = vec![ValueSet::Any; index];
                prefix.push(negated);
                atoms.push(ArrAtom {
                    min_len: u64::try_from(index + 1).unwrap_or(u64::MAX),
                    max_len: None,
                    prefix,
                    tail: Box::new(ValueSet::Any),
                    exists: Vec::new(),
                });
            }
            Ok(union_of(vec![
                others_except(JsonType::Arr),
                ValueSet::Arr(ArrSet { atoms }),
            ]))
        }
        Value::Object(map) => {
            let keys: BTreeSet<String> = map.keys().cloned().collect();
            let mut atoms: Vec<ObjAtom> = Vec::new();
            for key in &keys {
                let mut atom = ObjAtom::any();
                atom.forbidden.insert(key.clone());
                atoms.push(atom);
            }
            let mut extra = ObjAtom::any();
            for key in &keys {
                extra.props.insert(key.clone(), ValueSet::Any);
            }
            extra.exists.push(ExistsAdditional {
                excluded: keys,
                set: ValueSet::Any,
            });
            atoms.push(extra);
            for (key, item) in map {
                let negated = complement_single(item, budget)?;
                let mut atom = ObjAtom::any();
                atom.required.insert(key.clone());
                atom.props.insert(key.clone(), negated);
                atoms.push(atom);
            }
            Ok(union_of(vec![
                others_except(JsonType::Obj),
                ValueSet::Obj(ObjSet { atoms }),
            ]))
        }
    }
}

fn arr_intersect(
    a: &ArrSet,
    b: &ArrSet,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ArrSet> {
    let mut atoms = Vec::new();
    for x in &a.atoms {
        for y in &b.atoms {
            let min_len = x.min_len.max(y.min_len);
            let max_len = match (x.max_len, y.max_len) {
                (Some(p), Some(q)) => Some(p.min(q)),
                (p, None) => p,
                (None, q) => q,
            };
            if max_len.is_some_and(|max| max < min_len) {
                continue;
            }
            let prefix_len = x.prefix.len().max(y.prefix.len());
            let mut prefix = Vec::new();
            for index in 0..prefix_len {
                prefix.push(x.constraint_at(index).intersect(
                    y.constraint_at(index),
                    ctx,
                    budget,
                )?);
            }
            let tail = x.tail.intersect(&y.tail, ctx, budget)?;
            let mut exists = x.exists.clone();
            exists.extend(y.exists.iter().cloned());
            atoms.push(ArrAtom {
                min_len,
                max_len,
                prefix,
                tail: Box::new(tail),
                exists,
            });
        }
    }
    Ok(ArrSet { atoms })
}

fn arr_complement(
    set: &ArrSet,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ArrSet> {
    // ¬(A1 ∪ A2) = ¬A1 ∩ ¬A2, computed by atom intersection.
    let mut result = ArrSet::any();
    for atom in &set.atoms {
        let negated = arr_atom_complement(atom, ctx, budget)?;
        result = arr_intersect(&result, &negated, ctx, budget)?;
    }
    Ok(result)
}

fn arr_atom_complement(
    atom: &ArrAtom,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ArrSet> {
    let mut atoms: Vec<ArrAtom> = Vec::new();
    if atom.min_len > 0 {
        atoms.push(ArrAtom {
            min_len: 0,
            max_len: Some(atom.min_len - 1),
            prefix: Vec::new(),
            tail: Box::new(ValueSet::Any),
            exists: Vec::new(),
        });
    }
    if let Some(max) = atom.max_len {
        atoms.push(ArrAtom {
            min_len: max + 1,
            max_len: None,
            prefix: Vec::new(),
            tail: Box::new(ValueSet::Any),
            exists: Vec::new(),
        });
    }
    for (index, constraint) in atom.prefix.iter().enumerate() {
        let negated = constraint.complement(ctx, budget)?;
        let mut prefix = vec![ValueSet::Any; index];
        prefix.push(negated);
        atoms.push(ArrAtom {
            min_len: u64::try_from(index + 1).unwrap_or(u64::MAX),
            max_len: None,
            prefix,
            tail: Box::new(ValueSet::Any),
            exists: Vec::new(),
        });
    }
    if !atom.tail.is_syntactically_any() {
        let negated = atom.tail.complement(ctx, budget)?;
        atoms.push(ArrAtom {
            min_len: 0,
            max_len: None,
            prefix: Vec::new(),
            tail: Box::new(ValueSet::Any),
            exists: vec![ExistsReq {
                min_index: u64::try_from(atom.prefix.len()).unwrap_or(u64::MAX),
                set: negated,
            }],
        });
    }
    for req in &atom.exists {
        let negated = req.set.complement(ctx, budget)?;
        let prefix_len = atom
            .prefix
            .len()
            .max(usize::try_from(req.min_index).unwrap_or(usize::MAX));
        let mut prefix = Vec::new();
        for index in 0..prefix_len {
            if u64::try_from(index).unwrap_or(u64::MAX) >= req.min_index {
                prefix.push(negated.clone());
            } else {
                prefix.push(ValueSet::Any);
            }
        }
        atoms.push(ArrAtom {
            min_len: 0,
            max_len: None,
            prefix,
            tail: Box::new(negated),
            exists: Vec::new(),
        });
    }
    Ok(ArrSet { atoms })
}

fn obj_intersect(
    a: &ObjSet,
    b: &ObjSet,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ObjSet> {
    let mut atoms = Vec::new();
    for x in &a.atoms {
        if atom_is_dead(x) {
            continue;
        }
        for y in &b.atoms {
            if atom_is_dead(y) {
                continue;
            }
            let required: BTreeSet<String> =
                x.required.union(&y.required).cloned().collect();
            let forbidden: BTreeSet<String> =
                x.forbidden.union(&y.forbidden).cloned().collect();
            if required.iter().any(|key| forbidden.contains(key)) {
                continue;
            }
            let min_props = x.min_props.max(y.min_props);
            let max_props = match (x.max_props, y.max_props) {
                (Some(p), Some(q)) => Some(p.min(q)),
                (p, None) => p,
                (None, q) => q,
            };
            if max_props.is_some_and(|max| max < min_props) {
                continue;
            }
            let Some(props) = merge_obj_props(x, y, ctx, budget)? else {
                continue;
            };
            let additional =
                x.additional.intersect(&y.additional, ctx, budget)?;
            let mut exists = x.exists.clone();
            exists.extend(y.exists.iter().cloned());
            atoms.push(ObjAtom {
                required,
                forbidden,
                props,
                additional: Box::new(additional),
                min_props,
                max_props,
                exists,
            });
        }
    }
    Ok(ObjSet { atoms })
}

/// True when an atom cannot contain any object: a required
/// property has an empty constraint, or a required property
/// is forbidden.
fn atom_is_dead(atom: &ObjAtom) -> bool {
    atom.required.iter().any(|key| {
        atom.forbidden.contains(key)
            || atom.effective(key).is_syntactically_empty()
    })
}

/// Merged property constraints for an atom intersection.
/// Returns `None` when a required property's merged
/// constraint is empty.
///
/// When one side's additional-property constraint is `Any`,
/// the other side's declared properties carry over with only
/// the first side's declared keys intersected, which keeps
/// wide objects linear in the smaller declaration set. The
/// budget is charged for the carried-over entries.
fn merge_obj_props(
    x: &ObjAtom,
    y: &ObjAtom,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<Option<BTreeMap<String, ValueSet>>> {
    if y.additional.is_syntactically_any() {
        let mut merged_keys: Vec<(String, ValueSet)> = Vec::new();
        for (key, constraint) in &y.props {
            let merged = x.effective(key).intersect(constraint, ctx, budget)?;
            if merged.is_syntactically_empty()
                && (x.required.contains(key) || y.required.contains(key))
            {
                return Ok(None);
            }
            merged_keys.push((key.clone(), merged));
        }
        budget.spend_ops(u32::try_from(x.props.len()).unwrap_or(u32::MAX))?;
        let mut props = x.props.clone();
        for (key, merged) in merged_keys {
            props.insert(key, merged);
        }
        return Ok(Some(props));
    }
    if x.additional.is_syntactically_any() {
        let mut merged_keys: Vec<(String, ValueSet)> = Vec::new();
        for (key, constraint) in &x.props {
            let merged = constraint.intersect(y.effective(key), ctx, budget)?;
            if merged.is_syntactically_empty()
                && (x.required.contains(key) || y.required.contains(key))
            {
                return Ok(None);
            }
            merged_keys.push((key.clone(), merged));
        }
        budget.spend_ops(u32::try_from(y.props.len()).unwrap_or(u32::MAX))?;
        let mut props = y.props.clone();
        for (key, merged) in merged_keys {
            props.insert(key, merged);
        }
        return Ok(Some(props));
    }
    let mut props: BTreeMap<String, ValueSet> = BTreeMap::new();
    let keys: BTreeSet<&String> =
        x.props.keys().chain(y.props.keys()).collect();
    for key in keys {
        let merged =
            x.effective(key).intersect(y.effective(key), ctx, budget)?;
        if merged.is_syntactically_empty()
            && (x.required.contains(key) || y.required.contains(key))
        {
            return Ok(None);
        }
        props.insert(key.clone(), merged);
    }
    Ok(Some(props))
}

fn obj_complement(
    set: &ObjSet,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ObjSet> {
    let mut result = ObjSet::any();
    for atom in &set.atoms {
        let negated = obj_atom_complement(atom, ctx, budget)?;
        result = obj_intersect(&result, &negated, ctx, budget)?;
    }
    Ok(result)
}

fn obj_atom_complement(
    atom: &ObjAtom,
    ctx: &Ctx,
    budget: &mut Budget,
) -> VResult<ObjSet> {
    let mut atoms: Vec<ObjAtom> = Vec::new();
    for key in &atom.required {
        let mut missing = ObjAtom::any();
        missing.forbidden.insert(key.clone());
        atoms.push(missing);
    }
    for key in &atom.forbidden {
        let mut present = ObjAtom::any();
        present.required.insert(key.clone());
        atoms.push(present);
    }
    for (key, constraint) in &atom.props {
        let negated = constraint.complement(ctx, budget)?;
        let mut violated = ObjAtom::any();
        violated.required.insert(key.clone());
        violated.props.insert(key.clone(), negated);
        atoms.push(violated);
    }
    if !atom.additional.is_syntactically_any() {
        let negated = atom.additional.complement(ctx, budget)?;
        let mut violated = ObjAtom::any();
        for key in atom.props.keys() {
            violated.props.insert(key.clone(), ValueSet::Any);
        }
        violated.exists.push(ExistsAdditional {
            excluded: atom.props.keys().cloned().collect(),
            set: negated,
        });
        atoms.push(violated);
    }
    if atom.min_props > 0 {
        let mut too_few = ObjAtom::any();
        too_few.max_props = Some(atom.min_props - 1);
        atoms.push(too_few);
    }
    if let Some(max) = atom.max_props {
        let mut too_many = ObjAtom::any();
        too_many.min_props = max + 1;
        atoms.push(too_many);
    }
    for req in &atom.exists {
        let negated = req.set.complement(ctx, budget)?;
        let mut violated = ObjAtom::any();
        for key in &req.excluded {
            violated.props.insert(key.clone(), ValueSet::Any);
        }
        violated.additional = Box::new(negated);
        atoms.push(violated);
    }
    Ok(ObjSet { atoms })
}

// ------------------------------------------------------------------
// Witness extraction
// ------------------------------------------------------------------

/// Maximum array length or property count materialized in a
/// witness. Larger lower bounds yield [`Unknown`].
const MAX_WITNESS_SIZE: u64 = 10_000;

/// Maximum witness-search recursion depth. Bounds stack use
/// on recursive schemas; exceeding it yields
/// [`Unknown::BudgetExhausted`].
const MAX_WITNESS_DEPTH: u32 = 512;

impl ValueSet {
    /// A member of the set, if one can be constructed.
    ///
    /// The witness is small by construction (shortest strings,
    /// fewest elements and properties); the checker additionally
    /// shrinks witnesses before reporting them.
    ///
    /// # Errors
    /// Returns [`Unknown`] when the budget is exhausted. A member
    /// may still exist in that case; `Ok(None)` is the only
    /// emptiness claim.
    ///
    /// # Panics
    /// Panics if a numeric witness is not a finite decimal,
    /// which the numeric set construction rules out.
    pub fn witness(
        &self,
        ctx: &Ctx,
        budget: &mut Budget,
    ) -> VResult<Option<Value>> {
        self.witness_inner(ctx, budget, 0)
    }

    fn witness_inner(
        &self,
        ctx: &Ctx,
        budget: &mut Budget,
        depth: u32,
    ) -> VResult<Option<Value>> {
        if depth > MAX_WITNESS_DEPTH {
            return Err(Unknown::BudgetExhausted);
        }
        budget.spend_op()?;
        match self {
            Self::Empty => Ok(None),
            Self::Any => Ok(Some(Value::Number(0.into()))),
            Self::Null => Ok(Some(Value::Null)),
            Self::Bool(mask) => Ok(match mask {
                0 => None,
                0b01 => Some(Value::Bool(false)),
                _ => Some(Value::Bool(true)),
            }),
            Self::Num(set) => Ok(set.witness().map(|value| {
                let text = rational::to_decimal_string(&value)
                    .expect("numeric witness is a finite decimal");
                number_from_decimal(&text)
            })),
            Self::Str(set) => Ok(set.witness()?.map(Value::String)),
            Self::Arr(set) => collect_witnesses(
                set.atoms
                    .iter()
                    .map(|atom| arr_atom_witness(atom, ctx, budget, depth)),
            ),
            Self::Obj(set) => collect_witnesses(
                set.atoms
                    .iter()
                    .map(|atom| obj_atom_witness(atom, ctx, budget, depth)),
            ),
            Self::Enum(values) => Ok(values.first().cloned()),
            Self::Union(members) => collect_witnesses(
                members
                    .iter()
                    .map(|m| m.witness_inner(ctx, budget, depth + 1)),
            ),
            Self::Inter(members) => witness_inter(members, ctx, budget, depth),
            Self::Ref(id) => {
                if !ctx.is_productive(*id) {
                    return Ok(None);
                }
                budget.spend_unfold()?;
                ctx.body(*id).map_or_else(
                    || Err(Unknown::BudgetExhausted),
                    |body| body.clone().witness_inner(ctx, budget, depth + 1),
                )
            }
            Self::NegRef(id) => {
                budget.spend_unfold()?;
                ctx.body(*id).map_or_else(
                    || Err(Unknown::BudgetExhausted),
                    |body| {
                        body.complement(ctx, budget)?.witness_inner(
                            ctx,
                            budget,
                            depth + 1,
                        )
                    },
                )
            }
        }
    }

    /// True when the set is empty.
    ///
    /// # Errors
    /// Returns [`Unknown`] when emptiness cannot be decided
    /// within the budget.
    pub fn is_empty(&self, ctx: &Ctx, budget: &mut Budget) -> VResult<bool> {
        Ok(self.witness(ctx, budget)?.is_none())
    }

    /// A member of `self` that is not a member of `other`.
    ///
    /// # Errors
    /// Returns [`Unknown`] when the budget is exhausted.
    pub fn difference_witness(
        &self,
        other: &Self,
        ctx: &Ctx,
        budget: &mut Budget,
    ) -> VResult<Option<Value>> {
        let negated = other.complement(ctx, budget)?;
        inter_of(vec![self.clone(), negated]).witness(ctx, budget)
    }

    /// Up to `limit` diverse members, for oracle spot-checks.
    ///
    /// # Errors
    /// Returns [`Unknown`] when the budget is exhausted.
    pub fn samples(
        &self,
        ctx: &Ctx,
        budget: &mut Budget,
        limit: usize,
    ) -> VResult<Vec<Value>> {
        let mut out: Vec<Value> = Vec::new();
        self.collect_samples(ctx, budget, limit, &mut out, 0)?;
        Ok(out)
    }

    fn collect_samples(
        &self,
        ctx: &Ctx,
        budget: &mut Budget,
        limit: usize,
        out: &mut Vec<Value>,
        depth: u32,
    ) -> VResult<()> {
        if depth > MAX_WITNESS_DEPTH {
            return Err(Unknown::BudgetExhausted);
        }
        if out.len() >= limit {
            return Ok(());
        }
        budget.spend_op()?;
        match self {
            Self::Union(members) => {
                for member in members {
                    member.collect_samples(
                        ctx,
                        budget,
                        limit,
                        out,
                        depth + 1,
                    )?;
                    if out.len() >= limit {
                        break;
                    }
                }
            }
            Self::Enum(values) => {
                for value in values.iter().take(limit - out.len()) {
                    out.push(value.clone());
                }
            }
            Self::Arr(set) => {
                for atom in &set.atoms {
                    if let Some(value) =
                        arr_atom_witness(atom, ctx, budget, depth)?
                    {
                        out.push(value);
                    }
                    if out.len() >= limit {
                        break;
                    }
                    if let Some(value) = arr_atom_witness_len(
                        atom,
                        atom.min_len + 1,
                        ctx,
                        budget,
                        depth,
                    )? {
                        out.push(value);
                    }
                    if out.len() >= limit {
                        break;
                    }
                }
            }
            Self::Str(set) => {
                if let Some(text) = set.witness()? {
                    out.push(Value::String(text.clone()));
                    for extra in ['a', '0', ' '] {
                        if out.len() >= limit {
                            break;
                        }
                        let mut extended = text.clone();
                        extended.push(extra);
                        if set.contains(&extended) {
                            out.push(Value::String(extended));
                        }
                    }
                }
            }
            Self::Ref(id) => {
                if ctx.is_productive(*id) {
                    budget.spend_unfold()?;
                    if let Some(body) = ctx.body(*id) {
                        let body = body.clone();
                        return body.collect_samples(
                            ctx,
                            budget,
                            limit,
                            out,
                            depth + 1,
                        );
                    }
                }
            }
            _ => {
                if let Some(value) =
                    self.witness_inner(ctx, budget, depth + 1)?
                {
                    out.push(value);
                }
            }
        }
        Ok(())
    }
}

/// Soft witness collection: a found witness wins over an
/// [`Unknown`] from another branch; `Ok(None)` requires every
/// branch to be decided empty.
fn collect_witnesses(
    results: impl IntoIterator<Item = VResult<Option<Value>>>,
) -> VResult<Option<Value>> {
    let mut best: Option<Value> = None;
    let mut saw_unknown = false;
    for result in results {
        match result {
            Ok(Some(value)) => {
                best = Some(match best {
                    None => value,
                    Some(current) => smaller_witness(current, value),
                });
            }
            Ok(None) => {}
            Err(_) => saw_unknown = true,
        }
    }
    match best {
        Some(value) => Ok(Some(value)),
        None if saw_unknown => Err(Unknown::BudgetExhausted),
        None => Ok(None),
    }
}

fn witness_inter(
    members: &[ValueSet],
    ctx: &Ctx,
    budget: &mut Budget,
    depth: u32,
) -> VResult<Option<Value>> {
    if depth > MAX_WITNESS_DEPTH {
        return Err(Unknown::BudgetExhausted);
    }
    budget.spend_op()?;
    if members.is_empty() {
        return Ok(Some(Value::Number(0.into())));
    }
    // Prune kind conflicts before distributing: concrete
    // members of distinct kinds never intersect, and checking
    // here avoids exploring the full distribution tree.
    let mut kind: Option<JsonType> = None;
    for member in members {
        let member_kind = match member {
            ValueSet::Null => Some(JsonType::Null),
            ValueSet::Bool(_) => Some(JsonType::Bool),
            ValueSet::Num(_) => Some(JsonType::Num),
            ValueSet::Str(_) => Some(JsonType::Str),
            ValueSet::Arr(_) => Some(JsonType::Arr),
            ValueSet::Obj(_) => Some(JsonType::Obj),
            _ => None,
        };
        if let Some(member_kind) = member_kind {
            match kind {
                None => kind = Some(member_kind),
                Some(existing) if existing != member_kind => {
                    return Ok(None);
                }
                Some(_) => {}
            }
        }
    }
    // Distribute over a union member.
    if let Some(pos) =
        members.iter().position(|m| matches!(m, ValueSet::Union(_)))
    {
        let ValueSet::Union(branches) = &members[pos] else {
            unreachable!("position matched a union");
        };
        let branches = branches.clone();
        let mut results = Vec::new();
        for branch in branches {
            let mut replaced: Vec<ValueSet> = members.to_vec();
            replaced[pos] = branch;
            results.push(witness_inter(&replaced, ctx, budget, depth + 1));
        }
        return collect_witnesses(results);
    }
    // Unfold a reference member one step.
    if let Some(pos) = members
        .iter()
        .position(|m| matches!(m, ValueSet::Ref(_) | ValueSet::NegRef(_)))
    {
        budget.spend_unfold()?;
        let replacement = match &members[pos] {
            ValueSet::Ref(id) => {
                if !ctx.is_productive(*id) {
                    return Ok(None);
                }
                match ctx.body(*id) {
                    Some(body) => body.clone(),
                    None => return Err(Unknown::BudgetExhausted),
                }
            }
            ValueSet::NegRef(id) => match ctx.body(*id) {
                Some(body) => body.complement(ctx, budget)?,
                None => return Err(Unknown::BudgetExhausted),
            },
            _ => unreachable!("position matched a reference"),
        };
        let mut replaced: Vec<ValueSet> = members.to_vec();
        replaced[pos] = replacement;
        return witness_inter(&replaced, ctx, budget, depth + 1);
    }
    // All members concrete: fold the intersection. Enum members
    // fold first so filtering prunes early.
    let mut ordered: Vec<&ValueSet> = members.iter().collect();
    ordered.sort_by_key(|m| !matches!(m, ValueSet::Enum(_)));
    let mut acc = ValueSet::Any;
    for member in ordered {
        acc = acc.intersect(member, ctx, budget)?;
        if acc.is_syntactically_empty() {
            return Ok(None);
        }
    }
    acc.witness_inner(ctx, budget, depth + 1)
}

fn arr_atom_witness(
    atom: &ArrAtom,
    ctx: &Ctx,
    budget: &mut Budget,
    depth: u32,
) -> VResult<Option<Value>> {
    if atom.min_len > MAX_WITNESS_SIZE {
        return Err(Unknown::TooBig(format!(
            "array witness above {MAX_WITNESS_SIZE} elements"
        )));
    }
    let prefix_len = u64::try_from(atom.prefix.len()).unwrap_or(u64::MAX);
    let exists_len = u64::try_from(atom.exists.len()).unwrap_or(u64::MAX);
    let search_hi = atom
        .max_len
        .unwrap_or(u64::MAX)
        .min(atom.min_len.max(prefix_len + exists_len + 1));
    let mut len = atom.min_len;
    while len <= search_hi {
        if let Some(value) =
            arr_atom_witness_len(atom, len, ctx, budget, depth)?
        {
            return Ok(Some(value));
        }
        len += 1;
    }
    Ok(None)
}

fn arr_atom_witness_len(
    atom: &ArrAtom,
    len: u64,
    ctx: &Ctx,
    budget: &mut Budget,
    depth: u32,
) -> VResult<Option<Value>> {
    budget.spend_op()?;
    if len < atom.min_len
        || atom.max_len.is_some_and(|max| len > max)
        || len > MAX_WITNESS_SIZE
    {
        return Ok(None);
    }
    let len_usize = usize::try_from(len)
        .map_err(|_| Unknown::TooBig("array length".into()))?;
    let current: Vec<ValueSet> = (0..len_usize)
        .map(|index| atom.constraint_at(index).clone())
        .collect();
    assign_arr_exists(atom, 0, &current, ctx, budget, depth)
}

fn assign_arr_exists(
    atom: &ArrAtom,
    req_index: usize,
    current: &[ValueSet],
    ctx: &Ctx,
    budget: &mut Budget,
    depth: u32,
) -> VResult<Option<Value>> {
    budget.spend_op()?;
    if req_index == atom.exists.len() {
        let mut items = Vec::new();
        for constraint in current {
            match constraint.witness_inner(ctx, budget, depth + 1)? {
                Some(value) => items.push(value),
                None => return Ok(None),
            }
        }
        return Ok(Some(Value::Array(items)));
    }
    let req = &atom.exists[req_index];
    let start = usize::try_from(req.min_index).unwrap_or(usize::MAX);
    for index in start..current.len() {
        let narrowed = current[index].intersect(&req.set, ctx, budget)?;
        if narrowed.witness_inner(ctx, budget, depth + 1)?.is_some() {
            let mut next = current.to_vec();
            next[index] = narrowed;
            if let Some(value) = assign_arr_exists(
                atom,
                req_index + 1,
                &next,
                ctx,
                budget,
                depth,
            )? {
                return Ok(Some(value));
            }
        }
    }
    Ok(None)
}

fn obj_atom_witness(
    atom: &ObjAtom,
    ctx: &Ctx,
    budget: &mut Budget,
    depth: u32,
) -> VResult<Option<Value>> {
    budget.spend_op()?;
    if atom.min_props > MAX_WITNESS_SIZE {
        return Err(Unknown::TooBig(format!(
            "object witness above {MAX_WITNESS_SIZE} properties"
        )));
    }
    if atom.required.iter().any(|key| atom.forbidden.contains(key)) {
        return Ok(None);
    }
    let mut current: BTreeMap<String, ValueSet> = BTreeMap::new();
    for key in &atom.required {
        let constraint = atom.effective(key).clone();
        if constraint.witness_inner(ctx, budget, depth + 1)?.is_none() {
            return Ok(None);
        }
        current.insert(key.clone(), constraint);
    }
    assign_obj_exists(atom, 0, current, ctx, budget, depth)
}

fn assign_obj_exists(
    atom: &ObjAtom,
    req_index: usize,
    current: BTreeMap<String, ValueSet>,
    ctx: &Ctx,
    budget: &mut Budget,
    depth: u32,
) -> VResult<Option<Value>> {
    budget.spend_op()?;
    if req_index == atom.exists.len() {
        return finish_obj_witness(atom, current, ctx, budget, depth);
    }
    let req = &atom.exists[req_index];
    // Candidate keys, in preference order: keys already present,
    // declared properties, then a fresh key.
    let mut candidates: Vec<String> = current
        .keys()
        .filter(|key| !req.excluded.contains(*key))
        .cloned()
        .collect();
    for key in atom.props.keys() {
        if !req.excluded.contains(key)
            && !atom.forbidden.contains(key)
            && !current.contains_key(key)
        {
            candidates.push(key.clone());
        }
    }
    candidates.push(fresh_key(atom, req, &current));
    for key in candidates {
        let base = current
            .get(&key)
            .map_or_else(|| atom.effective(&key).clone(), Clone::clone);
        let narrowed = base.intersect(&req.set, ctx, budget)?;
        if narrowed.witness_inner(ctx, budget, depth + 1)?.is_some() {
            let mut next = current.clone();
            next.insert(key, narrowed);
            if let Some(value) = assign_obj_exists(
                atom,
                req_index + 1,
                next,
                ctx,
                budget,
                depth,
            )? {
                return Ok(Some(value));
            }
        }
    }
    Ok(None)
}

fn finish_obj_witness(
    atom: &ObjAtom,
    mut current: BTreeMap<String, ValueSet>,
    ctx: &Ctx,
    budget: &mut Budget,
    depth: u32,
) -> VResult<Option<Value>> {
    let count = u64::try_from(current.len()).unwrap_or(u64::MAX);
    if atom.max_props.is_some_and(|max| count > max) {
        return Ok(None);
    }
    // Fill up to the minimum property count.
    if count < atom.min_props {
        for (key, constraint) in &atom.props {
            if u64::try_from(current.len()).unwrap_or(u64::MAX)
                >= atom.min_props
            {
                break;
            }
            if atom.forbidden.contains(key) || current.contains_key(key) {
                continue;
            }
            if constraint.witness_inner(ctx, budget, depth + 1)?.is_some() {
                current.insert(key.clone(), constraint.clone());
            }
        }
    }
    while u64::try_from(current.len()).unwrap_or(u64::MAX) < atom.min_props {
        if atom
            .additional
            .witness_inner(ctx, budget, depth + 1)?
            .is_none()
        {
            return Ok(None);
        }
        let key = fresh_key_any(atom, &current);
        current.insert(key, (*atom.additional).clone());
    }
    let mut map = Map::new();
    for (key, constraint) in &current {
        match constraint.witness_inner(ctx, budget, depth + 1)? {
            Some(value) => {
                map.insert(key.clone(), value);
            }
            None => return Ok(None),
        }
    }
    Ok(Some(Value::Object(map)))
}

/// The first generated key not used by the atom, the requirement,
/// or the current assignment.
fn fresh_key(
    atom: &ObjAtom,
    req: &ExistsAdditional,
    current: &BTreeMap<String, ValueSet>,
) -> String {
    generate_keys()
        .find(|key| {
            !atom.props.contains_key(key)
                && !atom.forbidden.contains(key)
                && !req.excluded.contains(key)
                && !current.contains_key(key)
        })
        .expect("key space is infinite")
}

fn fresh_key_any(
    atom: &ObjAtom,
    current: &BTreeMap<String, ValueSet>,
) -> String {
    generate_keys()
        .find(|key| {
            !atom.props.contains_key(key)
                && !atom.forbidden.contains(key)
                && !current.contains_key(key)
        })
        .expect("key space is infinite")
}

/// Deterministic key sequence: `a`..`z`, `aa`..`az`, `ba`, ...
fn generate_keys() -> impl Iterator<Item = String> {
    (0u64..).map(|mut n| {
        let mut key = String::new();
        loop {
            let digit = u8::try_from(n % 26).expect("digit below 26");
            key.push(char::from(b'a' + digit));
            n /= 26;
            if n == 0 {
                break;
            }
            n -= 1;
        }
        key.chars().rev().collect()
    })
}

/// Computes definition productivity by least fixpoint.
///
/// A definition is productive when its body can produce a finite
/// witness without depending on itself. Unproductive definitions
/// denote the empty set.
#[must_use]
pub fn compute_productivity(defs: &[ValueSet]) -> Vec<bool> {
    let mut productive = vec![false; defs.len()];
    loop {
        let mut changed = false;
        for (index, body) in defs.iter().enumerate() {
            if !productive[index] && set_productive(body, &productive) {
                productive[index] = true;
                changed = true;
            }
        }
        if !changed {
            return productive;
        }
    }
}

fn set_productive(set: &ValueSet, productive: &[bool]) -> bool {
    match set {
        ValueSet::Empty => false,
        ValueSet::Any | ValueSet::Null | ValueSet::NegRef(_) => true,
        ValueSet::Bool(mask) => *mask != 0,
        ValueSet::Num(set) => !set.is_empty(),
        ValueSet::Str(set) => set.witness().is_ok_and(|w| w.is_some()),
        ValueSet::Enum(values) => !values.is_empty(),
        ValueSet::Union(members) => {
            members.iter().any(|m| set_productive(m, productive))
        }
        ValueSet::Inter(members) => {
            members.iter().all(|m| set_productive(m, productive))
        }
        ValueSet::Ref(id) => productive
            .get(usize::try_from(*id).unwrap_or(usize::MAX))
            .copied()
            .unwrap_or(false),
        ValueSet::Arr(set) => set
            .atoms
            .iter()
            .any(|atom| arr_atom_productive(atom, productive)),
        ValueSet::Obj(set) => set
            .atoms
            .iter()
            .any(|atom| obj_atom_productive(atom, productive)),
    }
}

fn arr_atom_productive(atom: &ArrAtom, productive: &[bool]) -> bool {
    let prefix_len = u64::try_from(atom.prefix.len()).unwrap_or(u64::MAX);
    let exists_len = u64::try_from(atom.exists.len()).unwrap_or(u64::MAX);
    let search_hi = atom
        .max_len
        .unwrap_or(u64::MAX)
        .min(atom.min_len.max(prefix_len + exists_len + 1));
    let mut len = atom.min_len;
    while len <= search_hi {
        let positions_ok = (0..len).all(|index| {
            let index = usize::try_from(index).unwrap_or(usize::MAX);
            set_productive(atom.constraint_at(index), productive)
        });
        let exists_ok = atom.exists.iter().all(|req| {
            req.min_index < len && set_productive(&req.set, productive)
        });
        if positions_ok && exists_ok {
            return true;
        }
        len += 1;
    }
    false
}

fn obj_atom_productive(atom: &ObjAtom, productive: &[bool]) -> bool {
    if atom.required.iter().any(|key| atom.forbidden.contains(key)) {
        return false;
    }
    let required_ok = atom
        .required
        .iter()
        .all(|key| set_productive(atom.effective(key), productive));
    if !required_ok {
        return false;
    }
    let required_count = u64::try_from(atom.required.len()).unwrap_or(u64::MAX);
    if atom.max_props.is_some_and(|max| required_count > max) {
        return false;
    }
    let optional_productive = atom
        .props
        .iter()
        .filter(|(key, constraint)| {
            !atom.required.contains(*key)
                && !atom.forbidden.contains(*key)
                && set_productive(constraint, productive)
        })
        .count();
    let reachable = if set_productive(&atom.additional, productive) {
        u64::MAX
    } else {
        required_count + u64::try_from(optional_productive).unwrap_or(u64::MAX)
    };
    if reachable < atom.min_props {
        return false;
    }
    atom.exists.iter().all(|req| {
        set_productive(&req.set, productive)
            && (set_productive(&atom.additional, productive)
                || atom.props.iter().any(|(key, constraint)| {
                    !req.excluded.contains(key)
                        && set_productive(constraint, productive)
                }))
    })
}
