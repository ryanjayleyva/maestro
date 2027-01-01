mod cli;
mod doctor;
mod error;
mod install;
mod report;
mod template;

use cli::{Command, Template};
use error::Error;
use install::Outcome;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Write};
use std::path::Path;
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
    match cli::parse(args)? {
        Command::Add { template, dir } => add(&template, &dir),
        Command::Doctor => Ok(doctor()),
    }
}

fn add(template: &Template, dir: &Path) -> Result<ExitCode, Error> {
    let results = match template {
        Template::ClaudeTmux => install::install(dir)?,
    };

    let report = report::render(&results);
    let mut output_failed = emit(&mut io::stdout().lock(), &report.stdout);
    output_failed |= emit(&mut io::stderr().lock(), &report.stderr);

    let failed = output_failed
        || results
            .iter()
            .any(|result| matches!(result.outcome, Outcome::Failed(_)));
    Ok(exit_code(failed))
}

fn doctor() -> ExitCode {
    let findings = doctor::check();
    // The report goes to stdout even when unhealthy: it is doctor's normal output.
    let output_failed = emit(&mut io::stdout().lock(), &doctor::render(&findings));
    exit_code(output_failed || !findings.is_healthy())
}

fn exit_code(failed: bool) -> ExitCode {
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// `println!` panics on a closed pipe (`maestro add ... | head -0`); the files are
/// already written by now, so a closed pipe is a quiet stop, not a failure.
/// Returns whether a real write error happened.
fn emit(out: &mut impl Write, lines: &[String]) -> bool {
    let written = lines.iter().try_for_each(|line| writeln!(out, "{line}"));
    match written {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => {
            // Best effort: the stream that failed may be the one we report on.
            let _ = writeln!(io::stderr(), "maestro: cannot write output: {error}");
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FailWith(ErrorKind);

    impl Write for FailWith {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(self.0))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn lines() -> Vec<String> {
        vec!["added: CLAUDE.md".to_owned()]
    }

    #[test]
    fn closed_pipe_is_not_a_failure() {
        assert!(!emit(&mut FailWith(ErrorKind::BrokenPipe), &lines()));
    }

    #[test]
    fn other_write_errors_are_a_failure() {
        assert!(emit(&mut FailWith(ErrorKind::StorageFull), &lines()));
    }

    #[test]
    fn successful_write_is_not_a_failure() {
        assert!(!emit(&mut Vec::new(), &lines()));
    }
}
