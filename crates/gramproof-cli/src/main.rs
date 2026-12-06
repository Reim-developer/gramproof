//! gramproof command line interface.
//!
//! `gramproof check schema.json --backend xgrammar` decides
//! whether the backend enforces the schema and prints the
//! verdict. Exit codes: 0 SOUND, 1 UNSOUND or INCOMPLETE,
//! 2 INCONCLUSIVE, 3 tool error.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use gramproof_core::{check, CheckOptions, Verdict};

#[derive(Parser)]
#[command(name = "gramproof", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a schema against a backend.
    Check {
        /// Path to the JSON Schema document.
        schema: PathBuf,
        /// Backend to check against.
        #[arg(long, value_enum, default_value_t = BackendName::Xgrammar)]
        backend: BackendName,
        /// Output format.
        #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
        format: OutputFormat,
        /// Check soundness only; skip completeness.
        #[arg(long)]
        soundness_only: bool,
        /// Treat INCONCLUSIVE as success (exit 0).
        #[arg(long)]
        allow_inconclusive: bool,
        /// Number of oracle spot-check samples.
        #[arg(long, default_value_t = 64)]
        samples: usize,
    },
    /// List available backends.
    Backends,
}

#[derive(Clone, Copy, ValueEnum)]
enum BackendName {
    Xgrammar,
    Llguidance,
    Gbnf,
}

impl BackendName {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Xgrammar => "xgrammar",
            Self::Llguidance => "llguidance",
            Self::Gbnf => "gbnf",
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormat {
    Text,
    Json,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Backends => {
            for name in gramproof_backends::backend_names() {
                if let Some(backend) = gramproof_backends::backend_by_name(name)
                {
                    println!("{name} {}", backend.version());
                }
            }
            ExitCode::from(0)
        }
        Command::Check {
            schema,
            backend,
            format,
            soundness_only,
            allow_inconclusive,
            samples,
        } => run_check(
            &schema,
            backend,
            format,
            soundness_only,
            allow_inconclusive,
            samples,
        ),
    }
}

/// Maximum bracket nesting depth in JSON text, ignoring
/// brackets inside strings.
fn bracket_depth(text: &str) -> usize {
    let mut depth = 0usize;
    let mut max_depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for c in text.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '[' | '{' => {
                depth += 1;
                max_depth = max_depth.max(depth);
            }
            ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max_depth
}

fn deep_schema_report(
    backend_name: BackendName,
    format: OutputFormat,
    allow_inconclusive: bool,
) -> ExitCode {
    let reason = "schema nesting exceeds the supported depth".to_owned();
    let backend = gramproof_backends::backend_by_name(backend_name.as_str());
    let (name, version) = backend.as_ref().map_or_else(
        || (backend_name.as_str().to_owned(), String::new()),
        |backend| (backend.name().to_owned(), backend.version().to_owned()),
    );
    let report = gramproof_core::Report {
        backend: name,
        backend_version: version,
        verdict: Verdict::Inconclusive,
        soundness: gramproof_core::DirectionOutcome::Inconclusive {
            reason: reason.clone(),
        },
        completeness: gramproof_core::DirectionOutcome::Inconclusive { reason },
        schema_satisfiable: gramproof_core::verdict::TriState::Unknown {
            reason: "not run".into(),
        },
        backend_empty: gramproof_core::verdict::TriState::Unknown {
            reason: "not run".into(),
        },
        oracle_used: false,
        notes: vec![
            "verdicts are relative to the declared schema subset".to_owned()
        ],
    };
    match format {
        OutputFormat::Text => print!("{}", report.to_text()),
        OutputFormat::Json => match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("gramproof: cannot serialize report: {error}");
                return ExitCode::from(3);
            }
        },
    }
    ExitCode::from(if allow_inconclusive { 0 } else { 2 })
}

fn run_check(
    schema_path: &PathBuf,
    backend_name: BackendName,
    format: OutputFormat,
    soundness_only: bool,
    allow_inconclusive: bool,
    samples: usize,
) -> ExitCode {
    let text = match std::fs::read_to_string(schema_path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("gramproof: cannot read schema: {error}");
            return ExitCode::from(3);
        }
    };
    let doc: serde_json::Value = match serde_json::from_str(&text) {
        Ok(doc) => doc,
        Err(error) => {
            // Valid JSON nested past the parser's recursion
            // limit is outside the supported depth, not a
            // tool error: report INCONCLUSIVE.
            if bracket_depth(&text) > 128 {
                return deep_schema_report(
                    backend_name,
                    format,
                    allow_inconclusive,
                );
            }
            eprintln!("gramproof: schema is not valid JSON: {error}");
            return ExitCode::from(3);
        }
    };
    let Some(backend) =
        gramproof_backends::backend_by_name(backend_name.as_str())
    else {
        eprintln!("gramproof: unknown backend");
        return ExitCode::from(3);
    };
    let options = CheckOptions {
        check_completeness: !soundness_only,
        sample_count: samples,
    };
    let report = check(&doc, backend.as_ref(), &options);
    match format {
        OutputFormat::Text => print!("{}", report.to_text()),
        OutputFormat::Json => match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("gramproof: cannot serialize report: {error}");
                return ExitCode::from(3);
            }
        },
    }
    let code = if allow_inconclusive && report.verdict == Verdict::Inconclusive
    {
        0
    } else {
        report.verdict.exit_code()
    };
    ExitCode::from(u8::try_from(code).unwrap_or(3))
}
