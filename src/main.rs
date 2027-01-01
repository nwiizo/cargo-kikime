mod mutation;
mod project;
mod runner;

use std::{
    env,
    path::PathBuf,
    process::{Command, ExitCode},
};

use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use thiserror::Error;

use project::Project;
use runner::Runner;

#[derive(Error, Debug)]
enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

type Result<T> = std::result::Result<T, Error>;

fn checked(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(Error::Invalid(format!(
            "{} failed: {}",
            command.get_program().to_string_lossy(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

#[derive(Parser)]
#[command(name = "cargo kikime", bin_name = "cargo kikime", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Operation,
    /// Limit execution to one named case or file:line:column.
    #[arg(long, global = true)]
    only: Option<String>,
    /// Write a human-readable summary or a versioned JSON report.
    #[arg(long, value_enum, default_value = "text", global = true)]
    format: Format,
}

#[derive(Subcommand)]
enum Operation {
    /// Show which tests detect each mutation in the working tree.
    Check,
    /// Compare integration tests with a Git revision. Exit 1 on lost detection.
    Diff {
        /// Commit, branch or tag containing the original tests.
        #[arg(long)]
        base: String,
    },
}

#[derive(ValueEnum, Clone)]
enum Format {
    Text,
    Json,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Change {
    Lost,
    Gained,
    Killed,
    Survived,
}

fn change(before: Option<&[String]>, after: &[String]) -> Change {
    match (before.map(<[String]>::is_empty), after.is_empty()) {
        (Some(false), true) => Change::Lost,
        (Some(true), false) => Change::Gained,
        (_, false) => Change::Killed,
        (_, true) => Change::Survived,
    }
}

fn evidence(tests: &[String]) -> String {
    if tests.is_empty() {
        "none".to_owned()
    } else {
        tests.join(", ")
    }
}

#[derive(Serialize)]
struct Row {
    id: String,
    file: PathBuf,
    from: String,
    to: String,
    before: Option<Vec<String>>,
    after: Vec<String>,
    change: Change,
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    base_tests: Option<usize>,
    current_tests: usize,
    mutations: Vec<Row>,
}

impl Report {
    fn print(&self, format: Format) -> Result<()> {
        match format {
            Format::Json => println!("{}", serde_json::to_string_pretty(self)?),
            Format::Text => {
                let prefix = self
                    .base_tests
                    .map(|n| format!("{n} -> "))
                    .unwrap_or_default();
                println!(
                    "Tests: {prefix}{}   Mutations: {}",
                    self.current_tests,
                    self.mutations.len()
                );
                for row in &self.mutations {
                    let status = format!("{:?}", row.change).to_uppercase();
                    println!(
                        "{status:8} {}  {} -> {}",
                        row.id,
                        row.from.escape_debug(),
                        row.to.escape_debug()
                    );
                    if let Some(before) = &row.before {
                        println!("  before: {}", evidence(before));
                    }
                    println!("  after:  {}", evidence(&row.after));
                }
            }
        }
        Ok(())
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let revision = match &cli.command {
        Operation::Check => None,
        Operation::Diff { base } => Some(base.as_str()),
    };
    let project = Project::prepare(revision)?;
    let plan = mutation::plan(&project, cli.only.as_deref())?;
    let current = Runner::start(&project.current, project.scratch())?;
    let base = project
        .base
        .as_deref()
        .map(|p| Runner::start(p, project.scratch()))
        .transpose()?;
    let mut report = Report {
        schema_version: 1,
        base_tests: base.as_ref().map(Runner::len),
        current_tests: current.len(),
        mutations: Vec::with_capacity(plan.len()),
    };
    for mutation in plan {
        let before = base.as_ref().map(|b| b.measure(&mutation)).transpose()?;
        let after = current.measure(&mutation)?;
        let change = change(before.as_deref(), &after);
        if change == Change::Lost
            && let Some(base) = &base
            && (Some(base.measure(&mutation)?) != before || current.measure(&mutation)? != after)
        {
            return Err(Error::Invalid(format!(
                "inconsistent rerun for {}",
                mutation.id
            )));
        }
        report.mutations.push(Row {
            id: mutation.id,
            file: mutation.file,
            from: mutation.from,
            to: mutation.to,
            before,
            after,
            change,
        });
    }
    report.print(cli.format)?;
    Ok(
        if report.mutations.iter().any(|m| m.change == Change::Lost) {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        },
    )
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "kikime") {
        args.next();
    }
    let cli = Cli::parse_from(std::iter::once("cargo-kikime".into()).chain(args));
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("cargo kikime: {err}");
            ExitCode::from(2)
        }
    }
}
