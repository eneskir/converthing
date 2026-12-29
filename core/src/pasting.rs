//! `paste`: what somebody copied, as files in a folder.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{fs, io};

use clap::Parser;
use converter::bytes;
use converter::convert::Report;
use converter::error::Error;
use converter::kind::Kind;
use converter::pasted::clipboard::{Form, Held, Open};
use converter::pasted::{Copied, Names};

use super::{ending, show};

/// Makes a file of what was copied: a picture, a text, or picture files. Nothing in the folder is replaced.
#[derive(Parser)]
#[command(name = "converter paste")]
struct Paste {
    /// The folder for the file
    folder: PathBuf,
    /// The ending it should have: txt for a text, jpg, png or another one for a picture
    #[arg(long, value_name = "ENDING", value_parser = ending)]
    to: Kind,
    /// Take the files of this folder for the clipboard, one for each form and named after it, such as `1 PNG` and `2 CF_DIB`
    #[arg(long, value_name = "FOLDER", hide = true)]
    clipboard: Option<PathBuf>,
}

const NAMES: Names = Names { picture: "Picture", text: "Text" };

/// Does the work if the first word asks for it.
pub fn asked(words: &[OsString]) -> Option<ExitCode> {
    if words.get(1)? != "paste" {
        return None;
    }
    let Paste { folder, to, clipboard } = Paste::parse_from(&words[1..]);
    let copied = match take(clipboard.as_deref(), to) {
        Ok(copied) => copied,
        Err(error) => {
            eprintln!("not pasted, {error}");
            return Some(ExitCode::FAILURE);
        }
    };
    let mut code = ExitCode::SUCCESS;
    for (place, source) in copied.sources(NAMES).iter().enumerate() {
        match copied.paste(place, to, &folder, NAMES, &show) {
            Ok(Report { output, bytes_after, losses, .. }) => {
                let lost = if losses.is_empty() { "nothing lost".into() } else { format!("{} losses", losses.len()) };
                println!("{}: pasted, {lost}; {}", output.display(), bytes::told(bytes_after));
                for loss in losses {
                    println!("  {}: {}", if loss.layer.is_empty() { "document" } else { &loss.layer }, loss.what);
                }
            }
            Err(error) => {
                eprintln!("{}: not pasted, {error}", source.display());
                code = ExitCode::FAILURE;
            }
        }
    }
    Some(code)
}

fn take(clipboard: Option<&Path>, to: Kind) -> Result<Copied, Error> {
    match clipboard {
        Some(folder) => Copied::take(&held(folder)?, to),
        None => Copied::take(&Open::wait()?, to),
    }
}

fn held(folder: &Path) -> io::Result<Held> {
    let mut files = fs::read_dir(folder)?.map(|entry| Ok(entry?.path())).collect::<io::Result<Vec<_>>>()?;
    files.sort();
    let form = |file: &PathBuf| Form::named(file.file_name()?.to_str()?.split_once(' ')?.1);
    let forms = files.iter().filter_map(|file| Some((form(file)?, file)));
    forms.map(|(form, file)| Ok((form, fs::read(file)?))).collect::<io::Result<_>>().map(Held)
}
