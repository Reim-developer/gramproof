//! Backend profiles and oracles for gramproof.
//!
//! Each backend pairs a quirk profile (a versioned,
//! evidence-cited model of how the decoder compiles JSON
//! Schema) with, where the backend exposes one, a membership
//! oracle built on the backend's own grammar machinery.
//! Profiles live in [`profile`]; the quirk corpus with citations
//! lives in [`quirks`].

#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]

pub mod gbnf;
pub mod llguidance;
pub mod profile;
pub mod quirks;
pub mod xgrammar;

use gramproof_core::Backend;

/// Names of the backends available in this build.
#[must_use]
pub fn backend_names() -> Vec<&'static str> {
    vec!["xgrammar", "llguidance", "gbnf"]
}

/// Looks up a backend by name.
#[must_use]
pub fn backend_by_name(name: &str) -> Option<Box<dyn Backend>> {
    match name {
        "xgrammar" => Some(Box::new(xgrammar::XgrammarBackend)),
        "llguidance" => Some(Box::new(llguidance::LlguidanceBackend)),
        "gbnf" => Some(Box::new(gbnf::GbnfBackend)),
        _ => None,
    }
}

/// Time budget for building a backend oracle. Grammar
/// compilation inside a backend can be pathologically slow on
/// hostile schemas (for example very large enumerations);
/// past the budget the oracle is treated as unavailable and
/// verdicts rest on the quirk profile.
pub(crate) const ORACLE_BUILD_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(15);

/// Runs `build` on a worker thread, returning `None` when it
/// exceeds [`ORACLE_BUILD_BUDGET`]. The worker is detached on
/// timeout; it holds no shared state.
pub(crate) fn build_with_timeout<T, F>(build: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(build());
    });
    rx.recv_timeout(ORACLE_BUILD_BUDGET).ok()
}
