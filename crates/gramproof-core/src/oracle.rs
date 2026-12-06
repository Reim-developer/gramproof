//! Reference-validator oracle.
//!
//! Every witness gramproof reports is confirmed against the
//! `jsonschema` crate acting as the reference implementation of
//! JSON Schema semantics (Draft 2020-12, format assertions on).
//! The oracle is a confirmation device only; verdicts come from
//! the automata inclusion check.

use serde_json::Value;

/// A compiled reference validator for one schema document.
pub struct SchemaOracle {
    validator: jsonschema::Validator,
}

impl SchemaOracle {
    /// Builds the reference validator for a schema document.
    ///
    /// # Errors
    /// Returns the validator's schema error when the document is
    /// not a valid schema for the reference implementation.
    pub fn build(doc: &Value) -> Result<Self, String> {
        let validator = jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .should_validate_formats(true)
            .build(doc)
            .map_err(|error| error.to_string())?;
        Ok(Self { validator })
    }

    /// True when the value satisfies the schema.
    #[must_use]
    pub fn is_valid(&self, value: &Value) -> bool {
        self.validator.is_valid(value)
    }

    /// The first validation error, as `path: message`, when the
    /// value does not satisfy the schema.
    #[must_use]
    pub fn first_error(&self, value: &Value) -> Option<String> {
        match self.validator.validate(value) {
            Ok(()) => None,
            Err(error) => {
                let path = error.instance_path().to_string();
                if path.is_empty() {
                    Some(error.to_string())
                } else {
                    Some(format!("{path}: {error}"))
                }
            }
        }
    }
}
