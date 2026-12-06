#![cfg(all(feature = "xgrammar-oracle", feature = "llguidance-oracle"))]

//! Regression tests, one file per case.
//!
//! Each case names the backend defect it guards, the failing
//! behavior, and the profile switch whose removal reintroduces
//! the failure (teeth check: flipping that switch makes the
//! case fail).

#[path = "005_AllOfWidening.rs"]
mod all_of_widening;
#[path = "004_BoundedStringEscapes.rs"]
mod bounded_escapes;
#[path = "008_LargeEnum.rs"]
mod large_enum;
#[path = "003_LengthDropBesidePattern.rs"]
mod length_drop;
#[path = "009_ManyBranchOneOf.rs"]
mod many_branch_one_of;
#[path = "002_PatternFallbackTextWitness.rs"]
mod pattern_fallback;
#[path = "007_RecursiveRefDepth.rs"]
mod recursive_ref_depth;
#[path = "001_UnknownFormat.rs"]
mod unknown_format;
#[path = "006_UriFormatTables.rs"]
mod uri_format_tables;
