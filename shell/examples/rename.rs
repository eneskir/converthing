//! Runs the watcher from the command line, for the checks in `bench/test_rename.py`.
//!
//! rename <store> watch [--any-hand] <folder>...   until its input ends
//! rename <store> recover | list | undo <id>... | clear <folder>   the last moves all originals into a folder
//!
//! WITHOUT=place,author names what results are not to tell.

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use converter::traces::Trace;
use shell::keeper::{ANY_HAND, Keeper, News, SENSES};
use shell::slips::Slips;
use shell::store::Store;

fn main() -> io::Result<ExitCode> {
    let mut words = std::env::args().skip(1);
    let folder = PathBuf::from(words.next().expect("a folder for the originals"));
    let slips = Arc::new(Slips::open(folder.with_extension("slips")));
    let mut store = Store::open(folder);
    store.at_step = |step| {
        if std::env::var("STOP_AT").is_ok_and(|at| at == step.to_string()) {
            std::process::abort();
        }
    };
    if let Ok(names) = std::env::var("WITHOUT") {
        store.leave_out(names.split(',').filter_map(Trace::named).collect());
    }
    let task = words.next().expect("a task");
    let mut rest: Vec<String> = words.collect();
    match task.as_str() {
        "list" => store.entries()?.iter().for_each(|entry| println!("{} {}", entry.id, entry.new.display())),
        "undo" => {
            for entry in store.entries()?.iter().filter(|entry| rest.contains(&entry.id)) {
                match store.undo(entry) {
                    Ok(()) => println!("back {}", entry.old.display()),
                    Err(error) => println!("not back {}: {error}", entry.old.display()),
                }
            }
        }
        "clear" => {
            let away = PathBuf::from(rest.remove(0));
            store.clear(u64::MAX, |file| std::fs::rename(file, away.join(file.file_name().unwrap_or_default())))?;
            println!("left {}", store.weight()?);
        }
        "recover" => {
            let told = store.recover()?;
            println!("{told:?}");
            return Ok(if told.waiting > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS });
        }
        "watch" => {
            println!("{:?}", store.recover()?);
            let any_hand = rest.iter().position(|word| word == "--any-hand").map(|place| rest.remove(place)).is_some();
            let folders = rest.into_iter().map(PathBuf::from).collect();
            let tell = |news: News| match news {
                News::Progress { .. } => {}
                News::Converted(entry) => {
                    println!("converted {} {} losses {:?}", entry.id, entry.new.display(), entry.losses);
                }
                News::TakenBack(entry) => println!("taken back {}", entry.old.display()),
                News::GivenBack { old, why } => println!("given back {}: {why}", old.display()),
                other => println!("{other:?}"),
            };
            let keeper =
                Keeper::start(Arc::new(store), slips, folders, if any_hand { ANY_HAND } else { SENSES }, Arc::new(tell))?;
            println!("ready");
            io::stdin().read_to_end(&mut Vec::new())?;
            drop(keeper);
            println!("ended");
        }
        _ => return Ok(ExitCode::FAILURE),
    }
    Ok(ExitCode::SUCCESS)
}
