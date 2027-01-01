mod cli;
mod error;
mod install;
mod report;
mod template;

use cli::{Command, Template};
use error::Error;
use install::Outcome;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(std::env::args_os().skip(1)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("maestro: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run<I: IntoIterator<Item = OsString>>(args: I) -> Result<ExitCode, Error> {
    let Command::Add { template, dir } = cli::parse(args)?;
    let results = match template {
        Template::ClaudeTmux => install::install(&dir)?,
    };

    let report = report::render(&results);
    emit(&mut io::stdout().lock(), &report.stdout);
    emit(&mut io::stderr().lock(), &report.stderr);

    let failed = results
        .iter()
        .any(|result| matches!(result.outcome, Outcome::Failed(_)));
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// `println!` panics on a closed pipe (`maestro add ... | head -0`); the files are
/// already written by now, so a closed pipe is a quiet stop, not a failure.
fn emit(out: &mut impl Write, lines: &[String]) {
    let written = lines.iter().try_for_each(|line| writeln!(out, "{line}"));
    if let Err(error) = written
        && error.kind() != ErrorKind::BrokenPipe
    {
        // Best effort: the stream that failed may be the one we report on.
        let _ = writeln!(io::stderr(), "maestro: cannot write output: {error}");
    }
}
