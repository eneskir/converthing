//! `black-out`: names, addresses, numbers and other words of a document covered for good.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use converter::error::Error;
use converter::hiding::{Place, Reading, What, black_out};

use super::binding::{Done, tell};
use super::show;

/// Blacks out names, addresses, numbers and other words of a PDF or a picture. The pages of the new PDF are pictures. What is
/// found is a proposal: look at every page before you share the file
#[derive(Parser)]
#[command(name = "converter black-out")]
struct BlackOut {
    input: PathBuf,
    /// The PDF to make. Without it, what was found is only told
    output: Option<PathBuf>,
    /// What to cover: names, addresses, emails, phones, accounts, dates or nothing. Without it all but dates
    #[arg(long, value_name = "KINDS", value_delimiter = ',', value_parser = kinds)]
    what: Option<Vec<Vec<What>>>,
    /// Cover this too, wherever it stands; may be given more than once
    #[arg(long, value_name = "WORDS")]
    word: Vec<String>,
    /// Cover this part of a page: its number, then left, top, width and height in hundredths of the page, such as `2:10,5,30,4`
    #[arg(long, value_name = "PLACE", value_parser = place)]
    place: Vec<Place>,
    /// Tell what was found as JSON
    #[arg(long, conflicts_with = "output")]
    json: bool,
    /// Replace a file of that name
    #[arg(long)]
    overwrite: bool,
}

pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    (words.get(1)?.to_str()? == "black-out").then(|| done(BlackOut::parse_from(&words[1..])))
}

fn kinds(text: &str) -> Result<Vec<What>, String> {
    Ok(match text {
        "names" => vec![What::Name],
        "addresses" => vec![What::Address],
        "emails" => vec![What::Email],
        "phones" => vec![What::Phone],
        "accounts" => vec![What::Account],
        "dates" => vec![What::Date],
        "nothing" => Vec::new(),
        _ => return Err("names, addresses, emails, phones, accounts, dates or nothing".into()),
    })
}

fn place(text: &str) -> Result<Place, String> {
    let read = || {
        let (page, sides) = text.split_once(':')?;
        let sides: Vec<f64> = sides.split(',').map(|side| side.trim().parse::<f64>().ok()).collect::<Option<_>>()?;
        let page = page.trim().parse::<usize>().ok()?.checked_sub(1)?;
        let [left, top, width, height] = <[f64; 4]>::try_from(sides).ok()?.map(|side| side / 100.0);
        let is_on_page = [left, top].iter().all(|side| (0.0..1.0).contains(side)) && width > 0.0 && height > 0.0;
        is_on_page.then_some(Place { page, left, top, width, height })
    };
    read().ok_or_else(|| "a page and four numbers, such as 2:10,5,30,4".into())
}

fn done(BlackOut { input, output, what, word, place, json, overwrite }: BlackOut) -> ExitCode {
    let failed = |error: Error| Done::Err((input.clone(), error.to_string()));
    let kinds =
        what.map_or_else(|| vec![What::Name, What::Address, What::Email, What::Phone, What::Account], |kinds| kinds.concat());
    let is_wanted = |what: What| what == What::Own || kinds.contains(&what);
    let marks = if kinds.is_empty() && word.is_empty() {
        Vec::new()
    } else {
        match Reading::of(&input, &show) {
            Ok(reading) => reading.marks(&word),
            Err(error) => return tell(failed(error)),
        }
    };
    let Some(output) = output else {
        if json {
            println!("{}", serde_json::to_string(&marks).expect("marks are plain values"));
            return ExitCode::SUCCESS;
        }
        for mark in &marks {
            let pages: BTreeMap<usize, ()> = mark.places.iter().map(|place| (place.page + 1, ())).collect();
            let pages = pages.keys().map(usize::to_string).collect::<Vec<_>>().join(", ");
            println!("{:?}, page {pages}: {}", mark.what, mark.text);
        }
        return ExitCode::SUCCESS;
    };
    let found = marks.into_iter().filter(|mark| is_wanted(mark.what)).flat_map(|mark| mark.places);
    let places: Vec<Place> = found.chain(place).collect();
    if places.is_empty() {
        return tell(failed(Error::Lacks("word to cover")));
    }
    tell(black_out(&input, &places, &output, overwrite, &show).or_else(failed))
}
