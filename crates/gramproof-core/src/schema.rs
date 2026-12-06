//! JSON Schema subset compiler.
//!
//! Compiles a schema document to a [`ValueSet`] under a
//! [`CompilePolicy`]. The declared subset is:
//!
//! * `type`, `enum`, `const`;
//! * `properties`, `required`, `additionalProperties`,
//!   `minProperties`, `maxProperties`;
//! * `items`, `prefixItems`, `minItems`, `maxItems`;
//! * `pattern` (ECMA-262 subset, see [`crate::regex`]),
//!   `format` (modeled formats, see [`crate::formats`]),
//!   `minLength`, `maxLength`;
//! * `minimum`, `maximum`, `exclusiveMinimum`,
//!   `exclusiveMaximum`;
//! * `allOf`, `anyOf`, `oneOf`;
//! * local `$ref` / `$defs` (JSON Pointer fragments);
//! * boolean schemas.
//!
//! Any other assertion keyword yields
//! [`CompileError::Inconclusive`]: the checker fails closed
//! outside the subset rather than guessing, because JSON Schema
//! inclusion is EXPTIME-complete in general.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value};

use crate::backend::TextHazard;
use crate::numset::{Bound, Mode, NumSet};
use crate::policy::{
    AllOfEffect, CompilePolicy, FormatEffect, HazardKind, PropCountEffect,
};
use crate::rational;
use crate::regex::{compile_pattern, PatternError};
use crate::valueset::{
    inter_of, union_of, ArrSet, Budget, Ctx, JsonType, ObjSet, RefId, StrSet,
    ValueSet,
};

/// Why schema compilation did not produce a value set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// Outside the declared subset, invalid, or undecidable:
    /// the checker reports INCONCLUSIVE.
    Inconclusive(String),
    /// The backend rejects the schema at compile time.
    Reject(String),
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inconclusive(reason) => write!(f, "{reason}"),
            Self::Reject(reason) => {
                write!(f, "backend rejects schema: {reason}")
            }
        }
    }
}

impl std::error::Error for CompileError {}

/// A compiled schema: root set plus definition bodies.
#[derive(Debug)]
pub struct CompiledSchema {
    /// The root value set.
    pub set: ValueSet,
    /// Definition bodies; reference ids are offset by the
    /// `id_base` passed to [`compile_schema`].
    pub defs: Vec<ValueSet>,
    /// Text hazards found during compilation (backend policies).
    pub hazards: Vec<TextHazard>,
}

const MAX_DEPTH: u32 = 256;
const MAX_NODES: u32 = 100_000;
const MAX_LOWER_BOUND: u64 = 1_000_000;

const ANNOTATIONS: &[&str] = &[
    "title",
    "description",
    "default",
    "examples",
    "deprecated",
    "readOnly",
    "writeOnly",
    "$comment",
    "$id",
    "$schema",
    "$anchor",
    "$vocabulary",
    "$defs",
];

const ASSERTIONS: &[&str] = &[
    "$ref",
    "type",
    "enum",
    "const",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "prefixItems",
    "pattern",
    "format",
    "minLength",
    "maxLength",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minItems",
    "maxItems",
    "minProperties",
    "maxProperties",
    "allOf",
    "anyOf",
    "oneOf",
];

/// Compiles a schema document under a policy.
///
/// # Errors
/// Returns [`CompileError`] when the schema is outside the
/// subset or the policy rejects it.
pub fn compile_schema(
    doc: &Value,
    policy: &dyn CompilePolicy,
    id_base: u32,
) -> Result<CompiledSchema, CompileError> {
    let mut compiler = Compiler {
        doc,
        policy,
        id_base,
        def_ids: HashMap::new(),
        defs: Vec::new(),
        hazards: Vec::new(),
        nodes: 0,
    };
    let set = compiler.compile_node(doc, "", 0, 0)?;
    let mut defs = Vec::new();
    for body in compiler.defs {
        defs.push(body.ok_or_else(|| {
            CompileError::Inconclusive("unresolved definition".to_owned())
        })?);
    }
    check_ref_cycles(&defs, id_base)?;
    Ok(CompiledSchema {
        set,
        defs,
        hazards: compiler.hazards,
    })
}

fn check_ref_cycles(
    defs: &[ValueSet],
    id_base: u32,
) -> Result<(), CompileError> {
    for (index, body) in defs.iter().enumerate() {
        let mut current = body;
        let mut hops = 0usize;
        while let ValueSet::Ref(next) = current {
            hops += 1;
            if hops > defs.len() + 1 {
                return Err(CompileError::Inconclusive(
                    "cyclic $ref without structure".to_owned(),
                ));
            }
            let local = next
                .checked_sub(id_base)
                .and_then(|id| usize::try_from(id).ok());
            match local {
                Some(local) if local == index => {
                    return Err(CompileError::Inconclusive(
                        "cyclic $ref without structure".to_owned(),
                    ));
                }
                Some(local) => match defs.get(local) {
                    Some(next_body) => current = next_body,
                    None => break,
                },
                None => break,
            }
        }
    }
    Ok(())
}

struct Compiler<'a> {
    doc: &'a Value,
    policy: &'a dyn CompilePolicy,
    id_base: u32,
    def_ids: HashMap<String, RefId>,
    defs: Vec<Option<ValueSet>>,
    hazards: Vec<TextHazard>,
    nodes: u32,
}

impl Compiler<'_> {
    fn compile_node(
        &mut self,
        schema: &Value,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        self.nodes += 1;
        if self.nodes > MAX_NODES || depth > MAX_DEPTH {
            return Err(CompileError::Inconclusive(
                "schema exceeds size limits".to_owned(),
            ));
        }
        match schema {
            Value::Bool(true) => Ok(ValueSet::Any),
            Value::Bool(false) => Ok(ValueSet::Empty),
            Value::Object(map) => {
                self.compile_object(map, path, depth, ref_depth)
            }
            _ => Err(CompileError::Inconclusive(
                "schema is not an object or boolean".to_owned(),
            )),
        }
    }

    fn compile_object(
        &mut self,
        map: &Map<String, Value>,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        for key in map.keys() {
            if !ANNOTATIONS.contains(&key.as_str())
                && !ASSERTIONS.contains(&key.as_str())
            {
                return Err(CompileError::Inconclusive(format!(
                    "unsupported keyword {key:?} at {path}"
                )));
            }
        }
        // $ref dispatch.
        if let Some(reference) = map.get("$ref") {
            let reference = reference.as_str().ok_or_else(|| {
                CompileError::Inconclusive("$ref is not a string".into())
            })?;
            if !self.policy.ref_supported(ref_depth) {
                return Err(CompileError::Inconclusive(format!(
                    "backend does not support $ref at depth {ref_depth}"
                )));
            }
            let id = self.intern_ref(reference, ref_depth)?;
            return self.finish_dispatch(
                ValueSet::Ref(id),
                map,
                "$ref",
                path,
                depth,
                ref_depth,
            );
        }
        // const / enum dispatch.
        if let Some(value) = map.get("const") {
            return self.finish_dispatch(
                ValueSet::single(value),
                map,
                "const",
                path,
                depth,
                ref_depth,
            );
        }
        if let Some(values) = map.get("enum") {
            let values = values.as_array().ok_or_else(|| {
                CompileError::Inconclusive("enum is not an array".into())
            })?;
            if values.is_empty() {
                return Err(CompileError::Inconclusive("enum is empty".into()));
            }
            let base =
                ValueSet::Enum(crate::valueset::normalize_enum(values.clone()));
            return self
                .finish_dispatch(base, map, "enum", path, depth, ref_depth);
        }
        // Combinators. Dispatch order matches the reference
        // converter order (anyOf, oneOf, allOf) so that
        // sibling-dropping policies select the same branch.
        let combinator = if let Some(branches) = map.get("anyOf") {
            Some(self.compile_any_of(branches, path, depth, ref_depth)?)
        } else if let Some(branches) = map.get("oneOf") {
            Some(self.compile_one_of(branches, path, depth, ref_depth)?)
        } else if let Some(branches) = map.get("allOf") {
            Some(self.compile_all_of(branches, path, depth, ref_depth)?)
        } else {
            None
        };
        if let Some(combined) = combinator {
            let combinator_key = if map.contains_key("anyOf") {
                "anyOf"
            } else if map.contains_key("oneOf") {
                "oneOf"
            } else {
                "allOf"
            };
            if !self.policy.combinator_mix_supported()
                && map.contains_key("properties")
            {
                return Err(CompileError::Inconclusive(
                    "backend cannot mix properties with combinators".into(),
                ));
            }
            return self.finish_dispatch(
                combined,
                map,
                combinator_key,
                path,
                depth,
                ref_depth,
            );
        }
        self.compile_base(map, path, depth, ref_depth)
    }

    /// Applies sibling keywords to a dispatched base set:
    /// siblings intersect the base unless the policy drops
    /// them or none are present.
    fn finish_dispatch(
        &mut self,
        base: ValueSet,
        map: &Map<String, Value>,
        key: &str,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        let has_siblings = map.keys().any(|candidate| {
            candidate != key && ASSERTIONS.contains(&candidate.as_str())
        });
        if !has_siblings || self.policy.sibling_keywords_dropped() {
            return Ok(base);
        }
        let siblings =
            self.compile_without(map, key, path, depth, ref_depth)?;
        Ok(inter_of(vec![base, siblings]))
    }

    fn compile_without(
        &mut self,
        map: &Map<String, Value>,
        excluded: &str,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        let filtered: Map<String, Value> = map
            .iter()
            .filter(|(key, _)| key.as_str() != excluded)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.compile_object(&filtered, path, depth, ref_depth)
    }

    fn branches(
        &mut self,
        value: &Value,
        keyword: &str,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<Vec<ValueSet>, CompileError> {
        let branches = value.as_array().ok_or_else(|| {
            CompileError::Inconclusive(format!("{keyword} is not an array"))
        })?;
        if branches.is_empty() {
            return Err(CompileError::Inconclusive(format!(
                "{keyword} is empty"
            )));
        }
        let mut compiled = Vec::new();
        for (index, branch) in branches.iter().enumerate() {
            compiled.push(self.compile_node(
                branch,
                &format!("{path}/{keyword}/{index}"),
                depth + 1,
                ref_depth,
            )?);
        }
        Ok(compiled)
    }

    fn compile_all_of(
        &mut self,
        value: &Value,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        let branches = self.branches(value, "allOf", path, depth, ref_depth)?;
        match self.policy.all_of_effect() {
            AllOfEffect::Intersect => Ok(inter_of(branches)),
            AllOfEffect::AnyWhenMultiple => {
                if branches.len() == 1 {
                    Ok(branches.into_iter().next().expect("one branch"))
                } else {
                    Ok(ValueSet::Any)
                }
            }
            AllOfEffect::GbnfMerge => {
                crate::valueset::gbnf_all_of_merge(&branches).ok_or_else(|| {
                    CompileError::Inconclusive(
                        "allOf shape outside the GBNF merge model".into(),
                    )
                })
            }
        }
    }

    fn compile_any_of(
        &mut self,
        value: &Value,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        let branches = self.branches(value, "anyOf", path, depth, ref_depth)?;
        Ok(union_of(branches))
    }

    fn compile_one_of(
        &mut self,
        value: &Value,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        let branches = self.branches(value, "oneOf", path, depth, ref_depth)?;
        match self.policy.one_of_effect() {
            crate::policy::OneOfEffect::Union => {
                return Ok(union_of(branches));
            }
            crate::policy::OneOfEffect::DisjointUnionOrReject => {
                let ctx = Ctx::empty();
                for i in 0..branches.len() {
                    for j in (i + 1)..branches.len() {
                        let both = inter_of(vec![
                            branches[i].clone(),
                            branches[j].clone(),
                        ]);
                        let mut budget = Budget::standard();
                        match both.is_empty(&ctx, &mut budget) {
                            Ok(true) => {}
                            _ => {
                                return Err(CompileError::Reject(
                                    "oneOf branches are not \
                                     provably disjoint"
                                        .into(),
                                ));
                            }
                        }
                    }
                }
                return Ok(union_of(branches));
            }
            crate::policy::OneOfEffect::Exact => {}
        }
        // Exactly one: union, minus every pairwise intersection.
        // Provably empty intersections contribute nothing and
        // are skipped, which keeps large disjoint oneOfs cheap.
        let ctx = Ctx::empty();
        let mut parts = vec![union_of(branches.clone())];
        for i in 0..branches.len() {
            for j in (i + 1)..branches.len() {
                let both =
                    inter_of(vec![branches[i].clone(), branches[j].clone()]);
                let mut budget = Budget::standard();
                if matches!(both.is_empty(&ctx, &mut budget), Ok(true)) {
                    continue;
                }
                let mut budget = Budget::standard();
                let negated =
                    both.complement(&ctx, &mut budget).map_err(|_| {
                        CompileError::Inconclusive(
                            "oneOf disjointness undecidable".into(),
                        )
                    })?;
                parts.push(negated);
            }
        }
        Ok(inter_of(parts))
    }

    fn compile_base(
        &mut self,
        map: &Map<String, Value>,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ValueSet, CompileError> {
        let mut parts: Vec<ValueSet> = Vec::new();
        let types = parse_types(map)?;
        if let Some(types) = &types {
            parts.push(union_of(
                types.iter().map(|kind| type_set(*kind)).collect(),
            ));
        }
        // Numeric part.
        let has_numeric =
            ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"]
                .iter()
                .any(|key| map.contains_key(*key));
        if has_numeric || self.policy.number_sig_cap().is_some() {
            let integer_declared = types
                .as_ref()
                .is_some_and(|t| t.len() == 1 && t[0] == TypeName::Integer);
            let num_set =
                if self.policy.numeric_bounds_enforced(integer_declared) {
                    numeric_set(map)?
                } else {
                    NumSet::any()
                };
            let num_set = match self.policy.number_sig_cap() {
                Some(cap) => num_set.with_sig_cap(cap),
                None => num_set,
            };
            let num_set = if integer_declared {
                match self.policy.integer_digit_cap() {
                    Some(cap) => {
                        let bound = crate::rational::parse_json_number(
                            &format!("1{}", "0".repeat(cap as usize)),
                        )
                        .expect("power of ten");
                        num_set.intersect(&NumSet::interval(
                            Some(Bound::exclusive(-bound.clone())),
                            Some(Bound::exclusive(bound)),
                            Mode::Any,
                        ))
                    }
                    None => num_set,
                }
            } else {
                num_set
            };
            parts.push(applicability(JsonType::Num, ValueSet::Num(num_set)));
        }
        // String part.
        if ["pattern", "format", "minLength", "maxLength"]
            .iter()
            .any(|key| map.contains_key(*key))
        {
            let strings = self.string_set(map, path)?;
            parts.push(applicability(JsonType::Str, ValueSet::Str(strings)));
        }
        // Array part.
        if ["items", "prefixItems", "minItems", "maxItems"]
            .iter()
            .any(|key| map.contains_key(*key))
        {
            let arrays = self.array_set(map, path, depth, ref_depth)?;
            parts.push(applicability(JsonType::Arr, ValueSet::Arr(arrays)));
        }
        // Object part.
        if [
            "properties",
            "required",
            "additionalProperties",
            "minProperties",
            "maxProperties",
        ]
        .iter()
        .any(|key| map.contains_key(*key))
        {
            let objects = self.object_set(map, path, depth, ref_depth)?;
            parts.push(applicability(JsonType::Obj, ValueSet::Obj(objects)));
        }
        Ok(inter_of(parts))
    }

    fn string_set(
        &mut self,
        map: &Map<String, Value>,
        path: &str,
    ) -> Result<StrSet, CompileError> {
        let mut set = StrSet::any();
        let mut drop_lengths = false;
        let mut hazard = None;
        // A backend that prioritizes format over pattern drops
        // the pattern when the format is asserted.
        let format_asserted = match map.get("format") {
            Some(Value::String(format)) => {
                self.policy.format_effect(format) == FormatEffect::Assert
            }
            _ => false,
        };
        let pattern_dropped =
            format_asserted && self.policy.pattern_dropped_with_format();
        if !pattern_dropped {
            if let Some((strings, drops, kind)) = self.apply_pattern(map)? {
                set = intersect_str(&set, &strings)?;
                drop_lengths |= drops;
                hazard = kind;
            }
        }
        if let Some(drops) = self.apply_format(map)? {
            if let Some(strings) = drops.strings {
                set = intersect_str(&set, &strings)?;
            }
            drop_lengths |= drops.drop_lengths;
        }
        if !drop_lengths {
            let min_len = lower_bound(map, "minLength")?;
            let max_len = upper_bound(map, "maxLength")?;
            if min_len > 0 || max_len.is_some() {
                set = intersect_str(
                    &set,
                    &StrSet::with_lengths(min_len, max_len),
                )?;
                if self.policy.lengths_exclude_escapes() {
                    set = intersect_str(&set, &StrSet::clean())?;
                }
            }
        }
        if let Some(kind) = hazard {
            self.hazards.push(TextHazard {
                path: if path.is_empty() {
                    "(root)".to_owned()
                } else {
                    path.to_owned()
                },
                strings: set.clone(),
                kind,
            });
        }
        Ok(set)
    }

    /// Compiles the `pattern` keyword, when present, to its
    /// policy effect: the string set, whether lengths drop,
    /// and any text hazard.
    fn apply_pattern(
        &self,
        map: &Map<String, Value>,
    ) -> Result<Option<(StrSet, bool, Option<HazardKind>)>, CompileError> {
        let Some(pattern) = map.get("pattern") else {
            return Ok(None);
        };
        let pattern = pattern.as_str().ok_or_else(|| {
            CompileError::Inconclusive("pattern is not a string".into())
        })?;
        let compiled =
            compile_pattern(pattern).map_err(|error| match error {
                PatternError::Unsupported(what) => CompileError::Inconclusive(
                    format!("unsupported pattern construct: {what}"),
                ),
                PatternError::Invalid(what) => CompileError::Inconclusive(
                    format!("invalid pattern: {what}"),
                ),
                PatternError::TooBig => CompileError::Inconclusive(
                    "pattern automaton too large".into(),
                ),
            })?;
        let effect = self
            .policy
            .pattern_effect(pattern, &compiled)
            .map_err(CompileError::Reject)?;
        Ok(Some((effect.strings, effect.drop_lengths, effect.hazard)))
    }

    /// Compiles the `format` keyword, when present and not
    /// dropped beside a pattern.
    fn apply_format(
        &self,
        map: &Map<String, Value>,
    ) -> Result<Option<FormatOutcome>, CompileError> {
        let Some(format) = map.get("format") else {
            return Ok(None);
        };
        if map.contains_key("pattern")
            && self.policy.format_dropped_with_pattern()
        {
            return Ok(None);
        }
        let format = format.as_str().ok_or_else(|| {
            CompileError::Inconclusive("format is not a string".into())
        })?;
        match self.policy.format_effect(format) {
            FormatEffect::Assert => {
                let dfa = self.policy.format_dfa(format).ok_or_else(|| {
                    CompileError::Inconclusive(format!(
                        "no model for format {format:?}"
                    ))
                })?;
                Ok(Some(FormatOutcome {
                    strings: Some(StrSet::from_dfa(dfa)),
                    drop_lengths: self.policy.lengths_dropped_with_format(),
                }))
            }
            FormatEffect::Drop => Ok(Some(FormatOutcome {
                strings: None,
                drop_lengths: false,
            })),
            FormatEffect::Reject(reason) => Err(CompileError::Reject(reason)),
            FormatEffect::Unknown => Err(CompileError::Inconclusive(format!(
                "unknown format {format:?}"
            ))),
        }
    }

    fn array_set(
        &mut self,
        map: &Map<String, Value>,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ArrSet, CompileError> {
        let mut prefix = Vec::new();
        if let Some(items) = map.get("prefixItems") {
            if !self.policy.prefix_items_supported() {
                return Err(CompileError::Inconclusive(
                    "backend does not support prefixItems".into(),
                ));
            }
            let items = items.as_array().ok_or_else(|| {
                CompileError::Inconclusive("prefixItems is not an array".into())
            })?;
            for (index, item) in items.iter().enumerate() {
                prefix.push(self.compile_node(
                    item,
                    &format!("{path}/prefixItems/{index}"),
                    depth + 1,
                    ref_depth,
                )?);
            }
        }
        let tail = match map.get("items") {
            None => ValueSet::Any,
            Some(Value::Array(_)) => {
                return Err(CompileError::Inconclusive(
                    "items array form is outside the subset".into(),
                ));
            }
            Some(schema) => self.compile_node(
                schema,
                &format!("{path}/items"),
                depth + 1,
                ref_depth,
            )?,
        };
        let min_len = lower_bound(map, "minItems")?;
        let max_len = upper_bound(map, "maxItems")?;
        Ok(ArrSet::atom(min_len, max_len, prefix, tail))
    }

    fn object_set(
        &mut self,
        map: &Map<String, Value>,
        path: &str,
        depth: u32,
        ref_depth: u32,
    ) -> Result<ObjSet, CompileError> {
        let mut props: BTreeMap<String, ValueSet> = BTreeMap::new();
        if let Some(properties) = map.get("properties") {
            let properties = properties.as_object().ok_or_else(|| {
                CompileError::Inconclusive("properties is not an object".into())
            })?;
            for (key, schema) in properties {
                props.insert(
                    key.clone(),
                    self.compile_node(
                        schema,
                        &format!("{path}/properties/{key}"),
                        depth + 1,
                        ref_depth,
                    )?,
                );
            }
        }
        let mut required: BTreeSet<String> = BTreeSet::new();
        if let Some(names) = map.get("required") {
            let names = names.as_array().ok_or_else(|| {
                CompileError::Inconclusive("required is not an array".into())
            })?;
            for name in names {
                let name = name.as_str().ok_or_else(|| {
                    CompileError::Inconclusive(
                        "required entry is not a string".into(),
                    )
                })?;
                required.insert(name.to_owned());
            }
        }
        let additional = match map.get("additionalProperties") {
            None => {
                if self.policy.additional_properties_default() {
                    ValueSet::Any
                } else {
                    ValueSet::Empty
                }
            }
            Some(schema) => self.compile_node(
                schema,
                &format!("{path}/additionalProperties"),
                depth + 1,
                ref_depth,
            )?,
        };
        let min_declared = lower_bound(map, "minProperties")?;
        let max_declared = upper_bound(map, "maxProperties")?;
        let num_optional =
            props.keys().filter(|key| !required.contains(*key)).count();
        let additional_unsat = additional.is_syntactically_empty();
        let (min_props, max_props) = match self.policy.prop_count_effect(
            min_declared,
            max_declared,
            required.len(),
            num_optional,
            additional_unsat,
        ) {
            PropCountEffect::Enforce => (min_declared, max_declared),
            PropCountEffect::Drop => (0, None),
            PropCountEffect::Reject => {
                return Err(CompileError::Reject(
                    "minProperties/maxProperties unsupported".into(),
                ));
            }
        };
        Ok(ObjSet::atom(
            required, props, additional, min_props, max_props,
        ))
    }

    fn intern_ref(
        &mut self,
        reference: &str,
        ref_depth: u32,
    ) -> Result<RefId, CompileError> {
        if let Some(id) = self.def_ids.get(reference) {
            return Ok(*id);
        }
        let target = resolve_pointer(self.doc, reference)?;
        let id = self.id_base
            + RefId::try_from(self.defs.len()).map_err(|_| {
                CompileError::Inconclusive("too many definitions".into())
            })?;
        self.def_ids.insert(reference.to_owned(), id);
        self.defs.push(None);
        let index = self.defs.len() - 1;
        let body = self.compile_node(
            target,
            &format!("$ref:{reference}"),
            0,
            ref_depth + 1,
        )?;
        self.defs[index] = Some(body);
        Ok(id)
    }
}

fn resolve_pointer<'a>(
    doc: &'a Value,
    reference: &str,
) -> Result<&'a Value, CompileError> {
    let Some(fragment) = reference.strip_prefix('#') else {
        return Err(CompileError::Inconclusive(format!(
            "non-local $ref {reference:?}"
        )));
    };
    if fragment.is_empty() {
        return Ok(doc);
    }
    let Some(pointer) = fragment.strip_prefix('/') else {
        return Err(CompileError::Inconclusive(format!(
            "unsupported $ref fragment {reference:?}"
        )));
    };
    let mut current = doc;
    for segment in pointer.split('/') {
        let segment = segment.replace("~1", "/").replace("~0", "~");
        current = match current {
            Value::Object(map) => map.get(&segment).ok_or_else(|| {
                CompileError::Inconclusive(format!(
                    "unresolved $ref {reference:?}"
                ))
            })?,
            Value::Array(items) => {
                let index: usize = segment.parse().map_err(|_| {
                    CompileError::Inconclusive(format!(
                        "unresolved $ref {reference:?}"
                    ))
                })?;
                items.get(index).ok_or_else(|| {
                    CompileError::Inconclusive(format!(
                        "unresolved $ref {reference:?}"
                    ))
                })?
            }
            _ => {
                return Err(CompileError::Inconclusive(format!(
                    "unresolved $ref {reference:?}"
                )));
            }
        };
    }
    Ok(current)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeName {
    Null,
    Boolean,
    Number,
    Integer,
    String,
    Array,
    Object,
}

fn parse_types(
    map: &Map<String, Value>,
) -> Result<Option<Vec<TypeName>>, CompileError> {
    let Some(value) = map.get("type") else {
        return Ok(None);
    };
    let names: Vec<&str> = match value {
        Value::String(name) => vec![name.as_str()],
        Value::Array(items) => {
            let mut names = Vec::new();
            for item in items {
                names.push(item.as_str().ok_or_else(|| {
                    CompileError::Inconclusive(
                        "type entry is not a string".into(),
                    )
                })?);
            }
            names
        }
        _ => {
            return Err(CompileError::Inconclusive(
                "type is not a string or array".into(),
            ));
        }
    };
    if names.is_empty() {
        return Err(CompileError::Inconclusive("type is empty".into()));
    }
    let mut types = Vec::new();
    for name in names {
        types.push(match name {
            "null" => TypeName::Null,
            "boolean" => TypeName::Boolean,
            "number" => TypeName::Number,
            "integer" => TypeName::Integer,
            "string" => TypeName::String,
            "array" => TypeName::Array,
            "object" => TypeName::Object,
            _ => {
                return Err(CompileError::Inconclusive(format!(
                    "unknown type {name:?}"
                )));
            }
        });
    }
    Ok(Some(types))
}

fn type_set(kind: TypeName) -> ValueSet {
    match kind {
        TypeName::Null => ValueSet::Null,
        TypeName::Boolean => ValueSet::Bool(0b11),
        TypeName::Number => ValueSet::Num(NumSet::any()),
        TypeName::Integer => ValueSet::Num(NumSet::integers()),
        TypeName::String => ValueSet::Str(StrSet::any()),
        TypeName::Array => ValueSet::Arr(ArrSet::any()),
        TypeName::Object => ValueSet::Obj(ObjSet::any()),
    }
}

/// `set` for values of `kind`, everything else unconstrained.
fn applicability(kind: JsonType, set: ValueSet) -> ValueSet {
    let others: Vec<ValueSet> = JsonType::ALL
        .iter()
        .filter(|candidate| **candidate != kind)
        .map(|candidate| ValueSet::of_type(*candidate))
        .collect();
    let mut parts = others;
    parts.push(set);
    union_of(parts)
}

fn numeric_set(map: &Map<String, Value>) -> Result<NumSet, CompileError> {
    let mut lo: Option<Bound> = None;
    let mut hi: Option<Bound> = None;
    if let Some(value) = map.get("minimum") {
        lo = Some(Bound::inclusive(number_bound(value, "minimum")?));
    }
    if let Some(value) = map.get("exclusiveMinimum") {
        let bound = Bound::exclusive(number_bound(value, "exclusiveMinimum")?);
        lo = Some(match lo {
            None => bound,
            Some(existing) => {
                if bound.value >= existing.value {
                    bound
                } else {
                    existing
                }
            }
        });
    }
    if let Some(value) = map.get("maximum") {
        hi = Some(Bound::inclusive(number_bound(value, "maximum")?));
    }
    if let Some(value) = map.get("exclusiveMaximum") {
        let bound = Bound::exclusive(number_bound(value, "exclusiveMaximum")?);
        hi = Some(match hi {
            None => bound,
            Some(existing) => {
                if bound.value <= existing.value {
                    bound
                } else {
                    existing
                }
            }
        });
    }
    Ok(NumSet::interval(lo, hi, Mode::Any))
}

fn number_bound(
    value: &Value,
    keyword: &str,
) -> Result<num_rational::BigRational, CompileError> {
    crate::valueset::number_value(value).ok_or_else(|| {
        CompileError::Inconclusive(format!("{keyword} is not a number"))
    })
}

/// Outcome of applying a `format` keyword.
struct FormatOutcome {
    strings: Option<StrSet>,
    drop_lengths: bool,
}

/// Intersects two string sets, mapping automaton overflow to
/// INCONCLUSIVE.
fn intersect_str(set: &StrSet, other: &StrSet) -> Result<StrSet, CompileError> {
    set.intersect(other).map_err(|_| {
        CompileError::Inconclusive("string automaton too large".into())
    })
}

fn lower_bound(
    map: &Map<String, Value>,
    keyword: &str,
) -> Result<u64, CompileError> {
    match map.get(keyword) {
        None => Ok(0),
        Some(value) => {
            let bound = count_bound(value, keyword)?;
            if bound > MAX_LOWER_BOUND {
                return Err(CompileError::Inconclusive(format!(
                    "{keyword} above {MAX_LOWER_BOUND} is outside the \
                     supported resource bounds"
                )));
            }
            Ok(bound)
        }
    }
}

fn upper_bound(
    map: &Map<String, Value>,
    keyword: &str,
) -> Result<Option<u64>, CompileError> {
    match map.get(keyword) {
        None => Ok(None),
        Some(value) => Ok(Some(count_bound(value, keyword)?)),
    }
}

fn count_bound(value: &Value, keyword: &str) -> Result<u64, CompileError> {
    let number = crate::valueset::number_value(value).ok_or_else(|| {
        CompileError::Inconclusive(format!("{keyword} is not a number"))
    })?;
    if !rational::is_integer(&number) {
        return Err(CompileError::Inconclusive(format!(
            "{keyword} is not an integer"
        )));
    }
    let as_i64 = rational::to_i64(&number).ok_or_else(|| {
        CompileError::Inconclusive(format!("{keyword} out of range"))
    })?;
    u64::try_from(as_i64).map_err(|_| {
        CompileError::Inconclusive(format!("{keyword} is negative"))
    })
}
