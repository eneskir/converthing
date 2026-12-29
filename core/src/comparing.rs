//! `compare`: what a result shows other than its original.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use converter::error::{Error, Result};
use converter::form::Area;
use converter::kind::Kind;
use converter::media::{STRONGER, Side, apart};

use super::time;

/// Writes three pictures: the original, the result, and how far they are apart. Says how many of their dots differ.
#[derive(Parser)]
#[command(name = "converter compare")]
struct Options {
    original: PathBuf,
    result: PathBuf,
    /// The folder for the pictures
    output: PathBuf,
    /// The moment of the videos that is looked at
    #[arg(long, value_name = "TIME", value_parser = time, default_value = "0")]
    at: f64,
    /// The moment of the original where the result begins
    #[arg(long, value_name = "TIME", value_parser = time, default_value = "0")]
    begins: f64,
    /// Of documents, counted from 1
    #[arg(long, value_name = "NUMBER", default_value_t = 1)]
    page: usize,
    /// The part of the original that the result is made of: left, top, width and height in percent
    #[arg(long)]
    area: Option<Area>,
    /// The part of the result that is looked at
    #[arg(long)]
    view: Option<Area>,
    /// The longer side of the three pictures at most
    #[arg(long, value_name = "DOTS", default_value_t = 1600)]
    longest: u32,
}

/// Does the work if the first word asks for it.
pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    if words.get(1)? != "compare" {
        return None;
    }
    let options = Options::parse_from(words.get(1..)?);
    Some(match compared(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("not compared, {error}");
            ExitCode::FAILURE
        }
    })
}

fn compared(options: &Options) -> Result<()> {
    let page = options.page.max(1) - 1;
    let side =
        |path, second, area| Ok::<_, Error>(Side { path, kind: Kind::of(path)?.ok_or(Error::Unknown)?, page, second, area });
    let original = side(&options.original, options.begins + options.at, options.area)?;
    let result = side(&options.result, options.at, None)?;
    let apart = apart(original, result, options.view, options.longest.max(1))?;
    std::fs::create_dir_all(&options.output)?;
    for (name, picture) in [("original", apart.before), ("result", apart.after), ("difference", apart.difference)] {
        std::fs::write(options.output.join(name).with_extension("webp"), picture)?;
    }
    let scaled = if apart.is_scaled { ", the original was brought to the size of the result" } else { "" };
    println!(
        "{:.2} % of the dots differ, by at most {} of 255; the difference is shown {STRONGER} times as strong{scaled}",
        apart.share * 100.0,
        apart.most
    );
    Ok(())
}
