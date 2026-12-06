//! Check orchestration.
//!
//! [`check`] compiles the schema under schema semantics and
//! under the backend policy, then decides both inclusions:
//! soundness $L(\mathrm{backend}) \subseteq L(\mathrm{schema})$
//! and completeness $L(\mathrm{schema}) \subseteq
//! L(\mathrm{backend})$. Witnesses are shrunk, then confirmed
//! against the reference validator and, when available, the
//! backend's own oracle. Any disagreement between the model and
//! an oracle yields INCONCLUSIVE, never a false verdict.

use serde_json::Value;

use crate::backend::{Backend, BackendLanguage, Oracle, TextHazard};
use crate::oracle::SchemaOracle;
use crate::policy::{HazardKind, SchemaPolicy};
use crate::schema::{compile_schema, CompiledSchema};
use crate::valueset::{
    compute_productivity, serialize_value, Budget, Ctx, ValueSet,
};
use crate::verdict::{
    Direction, DirectionOutcome, Report, TriState, Verdict, Witness,
};

/// Options for [`check`].
#[derive(Debug, Clone)]
pub struct CheckOptions {
    /// Also decide the completeness direction.
    pub check_completeness: bool,
    /// Number of backend samples spot-checked against the
    /// oracles when inclusion holds.
    pub sample_count: usize,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            check_completeness: true,
            sample_count: 64,
        }
    }
}

/// Runs a full check of `doc` against `backend`.
#[must_use]
pub fn check(
    doc: &Value,
    backend: &dyn Backend,
    options: &CheckOptions,
) -> Report {
    let mut report = Report {
        backend: backend.name().to_owned(),
        backend_version: backend.version().to_owned(),
        verdict: Verdict::Inconclusive,
        soundness: DirectionOutcome::Inconclusive {
            reason: "not run".into(),
        },
        completeness: DirectionOutcome::Inconclusive {
            reason: "not run".into(),
        },
        schema_satisfiable: TriState::Unknown {
            reason: "not run".into(),
        },
        backend_empty: TriState::Unknown {
            reason: "not run".into(),
        },
        oracle_used: false,
        notes: vec![
            "verdicts are relative to the declared schema subset".to_owned()
        ],
    };
    let setup = match prepare(doc, backend) {
        Ok(setup) => setup,
        Err(reason) => {
            report.soundness = inconclusive(&reason);
            report.completeness = inconclusive(&reason);
            return report;
        }
    };
    let Prepared {
        schema,
        backend_language,
        validator,
        ctx,
    } = setup;
    let mut oracle = backend.oracle(doc);
    report.oracle_used = oracle.is_some();
    if oracle.is_none() {
        report.notes.push(format!(
            "no oracle for {}; verdicts rest on the quirk profile",
            backend.name()
        ));
    }
    let oracle_ref: Option<&mut dyn Oracle> = oracle
        .as_deref_mut()
        .map(|oracle| oracle as &mut dyn Oracle);
    let mut budget = Budget::standard();
    report.schema_satisfiable =
        tri_from_witness(schema.set.witness(&ctx, &mut budget));
    report.backend_empty = match backend_language.set.witness(&ctx, &mut budget)
    {
        Ok(Some(_)) => TriState::No,
        Ok(None) => TriState::Yes,
        Err(error) => TriState::Unknown {
            reason: error.to_string(),
        },
    };
    let mut checker = Checker {
        ctx: &ctx,
        schema_set: &schema.set,
        backend_set: &backend_language.set,
        validator: &validator,
        oracle: oracle_ref,
        sample_count: options.sample_count,
    };
    report.soundness = checker.soundness(&backend_language.hazards);
    report.completeness = if options.check_completeness {
        checker.completeness()
    } else {
        DirectionOutcome::Inconclusive {
            reason: "completeness not requested".into(),
        }
    };
    report.verdict = assemble_verdict(
        &report.soundness,
        &report.completeness,
        options.check_completeness,
    );
    report
}

struct Prepared {
    schema: CompiledSchema,
    backend_language: BackendLanguage,
    validator: SchemaOracle,
    ctx: Ctx,
}

/// Compiles the schema and backend languages and builds the
/// shared definition context. The error string is the
/// INCONCLUSIVE reason.
fn prepare(doc: &Value, backend: &dyn Backend) -> Result<Prepared, String> {
    let schema =
        compile_schema(doc, &SchemaPolicy, 0).map_err(|e| e.to_string())?;
    let id_base = u32::try_from(schema.defs.len()).unwrap_or(u32::MAX);
    let backend_language = backend.compile(doc, id_base)?;
    if let Some(reject) = &backend_language.reject {
        return Err(format!("backend rejects schema: {reject}"));
    }
    let validator = SchemaOracle::build(doc).map_err(|reason| {
        format!("reference validator rejects schema: {reason}")
    })?;
    let mut defs = schema.defs.clone();
    defs.extend(backend_language.defs.iter().cloned());
    let ctx = Ctx {
        productive: compute_productivity(&defs),
        defs,
    };
    Ok(Prepared {
        schema,
        backend_language,
        validator,
        ctx,
    })
}

fn inconclusive(reason: &str) -> DirectionOutcome {
    DirectionOutcome::Inconclusive {
        reason: reason.to_owned(),
    }
}

fn tri_from_witness(
    result: Result<Option<Value>, crate::valueset::Unknown>,
) -> TriState {
    match result {
        Ok(Some(_)) => TriState::Yes,
        Ok(None) => TriState::No,
        Err(error) => TriState::Unknown {
            reason: error.to_string(),
        },
    }
}

const fn assemble_verdict(
    soundness: &DirectionOutcome,
    completeness: &DirectionOutcome,
    completeness_requested: bool,
) -> Verdict {
    match (soundness, completeness) {
        (DirectionOutcome::Witness { .. }, _) => Verdict::Unsound,
        (_, DirectionOutcome::Witness { .. }) => Verdict::Incomplete,
        (DirectionOutcome::Holds, DirectionOutcome::Holds) => Verdict::Sound,
        (DirectionOutcome::Holds, _) if !completeness_requested => {
            Verdict::Sound
        }
        _ => Verdict::Inconclusive,
    }
}

struct Checker<'a> {
    ctx: &'a Ctx,
    schema_set: &'a ValueSet,
    backend_set: &'a ValueSet,
    validator: &'a SchemaOracle,
    oracle: Option<&'a mut dyn Oracle>,
    sample_count: usize,
}

impl Checker<'_> {
    fn soundness(&mut self, hazards: &[TextHazard]) -> DirectionOutcome {
        let mut budget = Budget::standard();
        let diff = self.backend_set.difference_witness(
            self.schema_set,
            self.ctx,
            &mut budget,
        );
        match diff {
            Err(error) => inconclusive(&error.to_string()),
            Ok(Some(witness)) => self.confirm_soundness_witness(witness),
            Ok(None) => {
                // Hazards first: a profile sample containing a
                // hazard string serializes (escaped) to text the
                // backend grammar rejects, which would otherwise
                // read as profile/oracle disagreement.
                if hazards.is_empty() {
                    match self.spot_check_backend() {
                        Ok(()) => DirectionOutcome::Holds,
                        Err(outcome) => outcome,
                    }
                } else {
                    match self.resolve_hazards(hazards) {
                        DirectionOutcome::Holds => {
                            match self.spot_check_backend() {
                                Ok(()) => DirectionOutcome::Holds,
                                Err(outcome) => outcome,
                            }
                        }
                        other => other,
                    }
                }
            }
        }
    }

    fn confirm_soundness_witness(
        &mut self,
        witness: Value,
    ) -> DirectionOutcome {
        let witness = self.shrink_soundness(witness);
        if self.validator.is_valid(&witness) {
            return inconclusive(
                "model disagreement: witness is schema-valid per \
                 the reference validator",
            );
        }
        let text = serialize_value(&witness);
        let oracle_confirmed = match &mut self.oracle {
            Some(oracle) => {
                if oracle.accepts(&text) {
                    true
                } else {
                    return inconclusive(
                        "profile/oracle disagreement: backend \
                         oracle rejects the witness",
                    );
                }
            }
            None => false,
        };
        DirectionOutcome::Witness {
            witness: Box::new(Witness {
                direction: Direction::Soundness,
                text,
                value: Some(witness.clone()),
                violated: self
                    .validator
                    .first_error(&witness)
                    .unwrap_or_else(|| "schema violation".into()),
                oracle_confirmed,
                validator_confirmed: true,
            }),
        }
    }

    fn spot_check_backend(&mut self) -> Result<(), DirectionOutcome> {
        let mut budget = Budget::standard();
        let samples = match self.backend_set.samples(
            self.ctx,
            &mut budget,
            self.sample_count,
        ) {
            Ok(samples) => samples,
            Err(error) => return Err(inconclusive(&error.to_string())),
        };
        for sample in samples {
            if !self.validator.is_valid(&sample) {
                return Err(self.confirm_soundness_witness(sample));
            }
            if let Some(oracle) = &mut self.oracle {
                if !oracle.accepts(&serialize_value(&sample)) {
                    return Err(inconclusive(
                        "profile/oracle disagreement: backend \
                         oracle rejects a profile sample",
                    ));
                }
            }
        }
        Ok(())
    }

    fn resolve_hazards(&mut self, hazards: &[TextHazard]) -> DirectionOutcome {
        if let Some(hazard) = hazards.iter().next() {
            match hazard.kind {
                HazardKind::Unverifiable => {
                    return inconclusive(&format!(
                        "text hazard at {} cannot be verified \
                         without an oracle",
                        hazard.path
                    ));
                }
                HazardKind::RawStringBreakout => {
                    match self.hazard_witness(hazard) {
                        Ok(Some(witness)) => {
                            return DirectionOutcome::Witness {
                                witness: Box::new(witness),
                            };
                        }
                        Ok(None) => {
                            return inconclusive(&format!(
                                "text hazard at {} could not be \
                                 confirmed or refuted",
                                hazard.path
                            ));
                        }
                        Err(reason) => return inconclusive(&reason),
                    }
                }
            }
        }
        DirectionOutcome::Holds
    }

    fn hazard_witness(
        &mut self,
        hazard: &TextHazard,
    ) -> Result<Option<Witness>, String> {
        if self.oracle.is_none() {
            return Err(format!(
                "text hazard at {} cannot be confirmed without \
                 an oracle",
                hazard.path
            ));
        }
        let mut candidates: Vec<String> = Vec::new();
        for needle in ['"', '\\', '\n', '\r', '\t', '\0', '\u{1f}'] {
            let found = hazard
                .strings
                .witness_containing(needle)
                .map_err(|error| error.to_string())?;
            if let Some(text) = found {
                if !candidates.contains(&text) {
                    candidates.push(text);
                }
            }
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        let mut budget = Budget::standard();
        let mut carriers = self
            .backend_set
            .samples(self.ctx, &mut budget, self.sample_count)
            .map_err(|error| error.to_string())?;
        if let Ok(Some(witness)) =
            self.backend_set.witness(self.ctx, &mut budget)
        {
            carriers.push(witness);
        }
        for carrier in &carriers {
            for slot in string_slots(carrier) {
                for candidate in &candidates {
                    let text = serialize_with_raw(carrier, &slot, candidate);
                    if let Some(witness) = self.confirm_text_witness(text) {
                        return Ok(Some(witness));
                    }
                }
            }
        }
        Ok(None)
    }

    fn confirm_text_witness(&mut self, text: String) -> Option<Witness> {
        let oracle = self.oracle.as_mut()?;
        if !oracle.accepts(&text) {
            return None;
        }
        match serde_json::from_str::<Value>(&text) {
            Err(_) => Some(Witness {
                direction: Direction::Soundness,
                text,
                value: None,
                violated: "output is not valid JSON".into(),
                oracle_confirmed: true,
                validator_confirmed: true,
            }),
            Ok(value) => {
                if self.validator.is_valid(&value) {
                    None
                } else {
                    Some(Witness {
                        direction: Direction::Soundness,
                        text,
                        value: Some(value.clone()),
                        violated: self
                            .validator
                            .first_error(&value)
                            .unwrap_or_else(|| "schema violation".into()),
                        oracle_confirmed: true,
                        validator_confirmed: true,
                    })
                }
            }
        }
    }

    fn completeness(&mut self) -> DirectionOutcome {
        let mut budget = Budget::standard();
        let diff = self.schema_set.difference_witness(
            self.backend_set,
            self.ctx,
            &mut budget,
        );
        match diff {
            Err(error) => inconclusive(&error.to_string()),
            Ok(Some(witness)) => self.confirm_completeness_witness(witness),
            Ok(None) => match self.spot_check_schema() {
                Ok(()) => DirectionOutcome::Holds,
                Err(outcome) => outcome,
            },
        }
    }

    fn confirm_completeness_witness(
        &mut self,
        witness: Value,
    ) -> DirectionOutcome {
        let witness = self.shrink_completeness(witness);
        if !self.validator.is_valid(&witness) {
            return inconclusive(
                "model disagreement: witness is schema-invalid \
                 per the reference validator",
            );
        }
        let text = serialize_value(&witness);
        let oracle_confirmed = match &mut self.oracle {
            Some(oracle) => {
                if oracle.accepts(&text) {
                    return inconclusive(
                        "profile/oracle disagreement: backend \
                         oracle accepts the witness",
                    );
                }
                true
            }
            None => false,
        };
        DirectionOutcome::Witness {
            witness: Box::new(Witness {
                direction: Direction::Completeness,
                text,
                value: Some(witness),
                violated: "schema-valid value the backend cannot \
                           emit"
                    .into(),
                oracle_confirmed,
                validator_confirmed: true,
            }),
        }
    }

    fn spot_check_schema(&mut self) -> Result<(), DirectionOutcome> {
        let mut budget = Budget::standard();
        let samples = match self.schema_set.samples(
            self.ctx,
            &mut budget,
            self.sample_count,
        ) {
            Ok(samples) => samples,
            Err(error) => return Err(inconclusive(&error.to_string())),
        };
        for sample in samples {
            if !self.validator.is_valid(&sample) {
                return Err(inconclusive(
                    "model disagreement: schema sample is \
                     schema-invalid per the reference validator",
                ));
            }
            if let Some(oracle) = &mut self.oracle {
                if !oracle.accepts(&serialize_value(&sample)) {
                    return Err(self.confirm_completeness_witness(sample));
                }
            }
        }
        Ok(())
    }

    fn shrink_soundness(&self, witness: Value) -> Value {
        let ctx = self.ctx;
        let backend_set = self.backend_set;
        let schema_set = self.schema_set;
        let mut budget = Budget::standard();
        shrink(witness, &mut |candidate| {
            let in_backend = backend_set
                .contains(candidate, ctx, &mut budget)
                .unwrap_or(false);
            let in_schema = schema_set
                .contains(candidate, ctx, &mut budget)
                .unwrap_or(true);
            in_backend && !in_schema
        })
    }

    fn shrink_completeness(&self, witness: Value) -> Value {
        let ctx = self.ctx;
        let backend_set = self.backend_set;
        let schema_set = self.schema_set;
        let mut budget = Budget::standard();
        shrink(witness, &mut |candidate| {
            let in_schema = schema_set
                .contains(candidate, ctx, &mut budget)
                .unwrap_or(false);
            let in_backend = backend_set
                .contains(candidate, ctx, &mut budget)
                .unwrap_or(true);
            in_schema && !in_backend
        })
    }
}

// ------------------------------------------------------------------
// Witness shrinking
// ------------------------------------------------------------------

const MAX_SHRINK_EVALS: usize = 5_000;

/// Shrinks a witness while `predicate` keeps holding.
///
/// Moves replace subvalues with smaller candidates, remove
/// object keys and array elements, and shorten strings and
/// numbers. The result is minimal with respect to these moves,
/// not globally minimal; the automata construction already
/// produces short witnesses.
pub fn shrink(
    value: Value,
    predicate: &mut dyn FnMut(&Value) -> bool,
) -> Value {
    let mut evals = 0usize;
    let mut current = value;
    loop {
        let mut improved = false;
        for path in all_paths(&current) {
            if evals >= MAX_SHRINK_EVALS {
                return current;
            }
            // Removal moves (object keys, array elements).
            if !path.is_empty() {
                if let Some(removed) = remove_path(&current, &path) {
                    evals += 1;
                    if predicate(&removed) {
                        current = removed;
                        improved = true;
                        break;
                    }
                }
            }
            let Some(subvalue) = get_path(&current, &path) else {
                continue;
            };
            for candidate in shrink_candidates(subvalue) {
                if serialize_value(&candidate).len()
                    >= serialize_value(subvalue).len()
                {
                    continue;
                }
                let replaced = replace_path(&current, &path, candidate);
                evals += 1;
                if predicate(&replaced) {
                    current = replaced;
                    improved = true;
                    break;
                }
            }
            if improved {
                break;
            }
        }
        if !improved {
            return current;
        }
    }
}

fn shrink_candidates(value: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = vec![
        Value::Number(0.into()),
        Value::String(String::new()),
        Value::Array(Vec::new()),
        Value::Object(serde_json::Map::new()),
        Value::Bool(true),
        Value::Null,
        Value::Bool(false),
        Value::Number(1.into()),
        Value::Number((-1).into()),
        Value::String("a".into()),
    ];
    match value {
        Value::String(text) => {
            let chars: Vec<char> = text.chars().collect();
            for len in (0..chars.len()).rev() {
                out.push(Value::String(chars[..len].iter().collect()));
            }
            for index in 0..chars.len() {
                let mut removed = chars.clone();
                removed.remove(index);
                out.push(Value::String(removed.iter().collect()));
                for replacement in ['a', '0', ' '] {
                    let mut replaced = chars.clone();
                    replaced[index] = replacement;
                    out.push(Value::String(replaced.iter().collect()));
                }
            }
        }
        Value::Number(_) => {
            if let Some(number) = crate::valueset::number_value(value) {
                let truncated = crate::rational::floor(&number);
                out.push(crate::valueset::number_from_decimal(
                    &truncated.to_string(),
                ));
                let text = crate::rational::to_decimal_string(&number)
                    .unwrap_or_default();
                let mut shortened = text;
                while shortened.len() > 1 {
                    shortened.pop();
                    if let Some(parsed) =
                        crate::rational::parse_json_number(&shortened)
                    {
                        if let Some(serialized) =
                            crate::rational::to_decimal_string(&parsed)
                        {
                            out.push(crate::valueset::number_from_decimal(
                                &serialized,
                            ));
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out
}

#[derive(Clone)]
enum PathSeg {
    Key(String),
    Index(usize),
}

fn all_paths(value: &Value) -> Vec<Vec<PathSeg>> {
    let mut out = vec![Vec::new()];
    collect_paths(value, &mut Vec::new(), &mut out);
    out
}

fn collect_paths(
    value: &Value,
    prefix: &mut Vec<PathSeg>,
    out: &mut Vec<Vec<PathSeg>>,
) {
    match value {
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                prefix.push(PathSeg::Index(index));
                out.push(prefix.clone());
                collect_paths(item, prefix, out);
                prefix.pop();
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                prefix.push(PathSeg::Key(key.clone()));
                out.push(prefix.clone());
                collect_paths(item, prefix, out);
                prefix.pop();
            }
        }
        _ => {}
    }
}

fn get_path<'a>(value: &'a Value, path: &[PathSeg]) -> Option<&'a Value> {
    let mut current = value;
    for segment in path {
        current = match (segment, current) {
            (PathSeg::Key(key), Value::Object(map)) => map.get(key)?,
            (PathSeg::Index(index), Value::Array(items)) => {
                items.get(*index)?
            }
            _ => return None,
        };
    }
    Some(current)
}

fn replace_path(value: &Value, path: &[PathSeg], replacement: Value) -> Value {
    if path.is_empty() {
        return replacement;
    }
    match (&path[0], value) {
        (PathSeg::Key(key), Value::Object(map)) => {
            let mut map = map.clone();
            if let Some(child) = map.get(key).cloned() {
                map.insert(
                    key.clone(),
                    replace_path(&child, &path[1..], replacement),
                );
            }
            Value::Object(map)
        }
        (PathSeg::Index(index), Value::Array(items)) => {
            let mut items = items.clone();
            if let Some(child) = items.get(*index).cloned() {
                items[*index] = replace_path(&child, &path[1..], replacement);
            }
            Value::Array(items)
        }
        _ => value.clone(),
    }
}

fn remove_path(value: &Value, path: &[PathSeg]) -> Option<Value> {
    if path.is_empty() {
        return None;
    }
    match (&path[0], value) {
        (PathSeg::Key(key), Value::Object(map)) => {
            let mut map = map.clone();
            if path.len() == 1 {
                map.remove(key);
            } else {
                let child = map.get(key)?.clone();
                map.insert(key.clone(), remove_path(&child, &path[1..])?);
            }
            Some(Value::Object(map))
        }
        (PathSeg::Index(index), Value::Array(items)) => {
            let mut items = items.clone();
            if path.len() == 1 {
                if *index >= items.len() {
                    return None;
                }
                items.remove(*index);
            } else {
                let child = items.get(*index)?.clone();
                items[*index] = remove_path(&child, &path[1..])?;
            }
            Some(Value::Array(items))
        }
        _ => None,
    }
}

// ------------------------------------------------------------------
// Text witness embedding
// ------------------------------------------------------------------

fn string_slots(value: &Value) -> Vec<Vec<PathSeg>> {
    let mut out = Vec::new();
    collect_string_slots(value, &mut Vec::new(), &mut out);
    out
}

fn collect_string_slots(
    value: &Value,
    prefix: &mut Vec<PathSeg>,
    out: &mut Vec<Vec<PathSeg>>,
) {
    match value {
        Value::String(_) => out.push(prefix.clone()),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                prefix.push(PathSeg::Index(index));
                collect_string_slots(item, prefix, out);
                prefix.pop();
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                prefix.push(PathSeg::Key(key.clone()));
                collect_string_slots(item, prefix, out);
                prefix.pop();
            }
        }
        _ => {}
    }
}

/// Serializes `value` compactly, emitting the string at `slot`
/// as raw unescaped content between quotes.
fn serialize_with_raw(value: &Value, slot: &[PathSeg], raw: &str) -> String {
    let mut out = String::new();
    write_with_raw(value, slot, raw, &mut out);
    out
}

fn write_with_raw(
    value: &Value,
    slot: &[PathSeg],
    raw: &str,
    out: &mut String,
) {
    if slot.is_empty() {
        out.push('"');
        out.push_str(raw);
        out.push('"');
        return;
    }
    match (&slot[0], value) {
        (PathSeg::Key(key), Value::Object(map)) => {
            out.push('{');
            let mut first = true;
            for (entry_key, entry_value) in map {
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str(
                    &serde_json::to_string(entry_key).expect("key serializes"),
                );
                out.push(':');
                if entry_key == key {
                    write_with_raw(entry_value, &slot[1..], raw, out);
                } else {
                    out.push_str(&serialize_value(entry_value));
                }
            }
            out.push('}');
        }
        (PathSeg::Index(index), Value::Array(items)) => {
            out.push('[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                if position == *index {
                    write_with_raw(item, &slot[1..], raw, out);
                } else {
                    out.push_str(&serialize_value(item));
                }
            }
            out.push(']');
        }
        _ => out.push_str(&serialize_value(value)),
    }
}
