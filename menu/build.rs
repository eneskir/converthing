//! Writes down what the converter offers for each ending, so that the menu knows it without the converter.

use std::fmt::Write;
use std::path::Path;
use std::{env, fs, io};

use converter::convert::{fits, sure_offers};
use converter::kind::Kind;
use converter::media::usual_when_small;
use converter::traces;

fn main() -> io::Result<()> {
    let first = |kind: Kind| kind.endings().first().copied().unwrap_or_default();
    let mut table = String::from("pub const ALL: &[Known] = &[\n");
    for &kind in Kind::ALL {
        let to: Vec<_> = sure_offers(kind).map(first).collect();
        let can_shrink = fits(kind).next().is_some() || usual_when_small(kind).is_some();
        let can_tell = traces::can(kind);
        if !to.is_empty() || can_shrink || can_tell {
            let endings = kind.endings();
            writeln!(
                table,
                "    Known {{ endings: &{endings:?}, becomes: &{to:?}, can_shrink: {can_shrink}, can_tell: {can_tell} }},"
            )
            .map_err(io::Error::other)?;
        }
    }
    table.push_str("];\n");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../core/src");
    fs::write(Path::new(&env::var("OUT_DIR").map_err(io::Error::other)?).join("table.rs"), table)
}
