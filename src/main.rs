mod cli;
mod error;
mod install;
mod report;
mod template;

use cli::{Command, Template};
use error::Error;
use install::Outcome;
use std::ffi::OsString;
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
    for line in &report.stdout {
        println!("{line}");
    }
    for line in &report.stderr {
        eprintln!("{line}");
    }

    let failed = results
        .iter()
        .any(|result| matches!(result.outcome, Outcome::Failed(_)));
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
