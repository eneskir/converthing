//! Tells what was read on the pages of a scan.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use converter::scanned;

use crate::show;

/// Tell what is read on the scanned pages of a PDF, as JSON: every word with its place, and what it may say too when it was
/// hard to read
#[derive(Parser)]
#[command(name = "converter look")]
struct Look {
    file: PathBuf,
    /// The language of the text, such as en or tr; without it that is found out
    #[arg(long, value_name = "LANGUAGE")]
    language: Option<String>,
}

pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    (words.get(1)? == "look").then(|| look(&Look::parse_from(&words[1..])))
}

fn look(options: &Look) -> ExitCode {
    match scanned::read(&options.file, options.language.as_deref(), &show) {
        Ok(seen) => {
            println!("{}", serde_json::to_string(&seen).expect("words are plain text"));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}: {error}", options.file.display());
            ExitCode::FAILURE
        }
    }
}
