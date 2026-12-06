//! Core machinery for gramproof.
//!
//! gramproof decides whether a structured-output decoder enforces a
//! JSON Schema. The core crate contains the automata machinery, the
//! schema-subset compiler, the backend abstraction, and the check
//! orchestration. Backend profiles and oracles live in
//! `gramproof-backends`; the command line interface lives in
//! `gramproof-cli`.

#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]

pub mod backend;
pub mod charclass;
pub mod check;
pub mod dfa;
pub mod formats;
pub mod numset;
pub mod oracle;
pub mod policy;
pub mod rational;
pub mod regex;
pub mod schema;
pub mod valueset;
pub mod verdict;

pub use backend::{Backend, BackendLanguage, Oracle, TextHazard};
pub use check::{check, CheckOptions};
pub use schema::{compile_schema, CompiledSchema};
pub use valueset::ValueSet;
pub use verdict::{Direction, DirectionOutcome, Report, Verdict, Witness};
