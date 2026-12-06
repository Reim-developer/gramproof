//! The backend abstraction.
//!
//! A backend is a structured-output decoder: given a JSON Schema
//! it constrains generation to some language of output texts.
//! gramproof models that language at the value level as a
//! [`ValueSet`], plus text-level hazards where the text language
//! can escape the value language. Backends that expose a
//! membership oracle (their real grammar matcher) provide one so
//! the checker can confirm witnesses against ground truth.

use serde_json::Value;

use crate::policy::HazardKind;
use crate::valueset::{StrSet, ValueSet};

/// A structured-output decoder backend.
pub trait Backend {
    /// Backend name, e.g. `xgrammar`.
    fn name(&self) -> &'static str;

    /// Backend version the profile models.
    fn version(&self) -> &'static str;

    /// Compiles a schema to the backend's value language.
    ///
    /// `id_base` offsets reference ids so schema-side and
    /// backend-side definitions share one table.
    ///
    /// # Errors
    /// Returns a reason when compilation cannot proceed.
    fn compile(
        &self,
        doc: &Value,
        id_base: u32,
    ) -> Result<BackendLanguage, String>;

    /// A membership oracle for complete output texts, when the
    /// backend exposes one. `None` means verdicts rest on the
    /// quirk profile alone.
    fn oracle(&self, doc: &Value) -> Option<Box<dyn Oracle>>;
}

/// The result of compiling a schema under a backend policy.
#[derive(Debug)]
pub struct BackendLanguage {
    /// The set of values the backend can emit.
    pub set: ValueSet,
    /// Backend-side definition bodies (reference ids are offset
    /// by the `id_base` given to [`Backend::compile`]).
    pub defs: Vec<ValueSet>,
    /// Text-level hazards found during compilation.
    pub hazards: Vec<TextHazard>,
    /// Set when the backend rejects the schema at compile time.
    pub reject: Option<String>,
}

/// A text-level hazard at one string slot of the schema.
#[derive(Debug, Clone)]
pub struct TextHazard {
    /// Schema path of the string slot, for reporting.
    pub path: String,
    /// The backend's string set at that slot.
    pub strings: StrSet,
    /// Hazard classification.
    pub kind: HazardKind,
}

/// A membership oracle over complete output texts.
pub trait Oracle {
    /// True when the backend accepts `text` as a complete output
    /// for the schema it was built from.
    fn accepts(&mut self, text: &str) -> bool;
}
