//! Proposes names or applies folder rules once.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use converter::naming::{Names, Proposal};
use converter::rules;
use serde::Serialize;

/// Propose names from the contents without changing the files
#[derive(Parser)]
#[command(name = "converter name")]
struct Name {
    #[arg(required = true)]
    file: Vec<PathBuf>,
    #[arg(long)]
    json: bool,
}

/// Apply the rules in a JSON file once
#[derive(Parser)]
#[command(name = "converter tend")]
struct Tend {
    rules: PathBuf,
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
struct Answer {
    input: PathBuf,
    proposal: Option<Proposal>,
    error: Option<String>,
}

pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    match words.get(1)?.to_str()? {
        "name" => Some(name(Name::parse_from(&words[1..]))),
        "tend" => Some(tend(Tend::parse_from(&words[1..]))),
        _ => None,
    }
}

fn name(options: Name) -> ExitCode {
    let mut names = Names::default();
    let mut answers = Vec::new();
    for input in options.file {
        let (proposal, error) = match names.propose(&input) {
            Ok(found) => (found, None),
            Err(error) => (None, Some(error.to_string())),
        };
        if !options.json {
            if let Some(found) = &proposal {
                println!("{}: {} ({:?}, {})", input.display(), found.name, found.source, found.texts.join(", "));
            } else {
                println!("{}: {}", input.display(), error.as_deref().unwrap_or("no proposal"));
            }
        }
        answers.push(Answer { input, proposal, error });
    }
    report(options.json, &answers, answers.iter().any(|a| a.error.is_some()))
}

fn tend(options: Tend) -> ExitCode {
    let actions = match rules::tend(&options.rules) {
        Ok(actions) => actions,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    if !options.json {
        for action in &actions {
            if let Some(output) = &action.output {
                println!("{}: {}", action.input.display(), output.display());
            } else if let Some(error) = &action.error {
                eprintln!("{}: {error}", action.input.display());
            }
        }
    }
    report(options.json, &actions, actions.iter().any(|a| a.error.is_some()))
}

fn report(json: bool, items: &impl Serialize, failed: bool) -> ExitCode {
    if json {
        match serde_json::to_string(items) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        }
    }
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}
