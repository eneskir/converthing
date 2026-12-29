//! Whether a rename asks for a conversion. In doubt it does not.

use std::path::Path;

use converter::convert::{meant, offers};
use converter::kind::Kind;

/// What was going on when a file got its new name.
#[derive(Clone, Copy, Debug)]
pub struct Signals {
    pub explorer_in_front: bool,
    pub since_input_ms: u32,
    /// How many files got new names in the last seconds, this one too.
    pub renames_lately: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Convert {
        from: Kind,
        to: Kind,
    },
    AlreadyRight,
    /// The new ending is none, and close to one that was meant.
    Slip,
    Ignore(Why),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    SameKind,
    UnknownEnding,
    NoRoute,
    ContentUnclear,
    Crowd,
    NotByHand,
    /// On another computer, or in a folder that a cloud keeps in step.
    Elsewhere,
}

/// Windows asks «Are you sure?» first; the answer is the last input.
const HAND_MS: u32 = 1500;
/// More files than this at once are renamed by a program, or by someone who should not wait for all of them.
const CROWD: usize = 20;

/// `inside` reads the file: what it is, or why it must not be read. It is asked only about renames made by hand.
pub fn decide(old: &Path, new: &Path, signals: Signals, inside: impl FnOnce() -> Result<Kind, Why>) -> Decision {
    let written = new.extension().unwrap_or_default().to_string_lossy();
    let (from, to) = (Kind::named(old), Kind::named(new));
    if from.is_none() || to.is_none() && Kind::nearly(&written).next().is_none() {
        return Decision::Ignore(Why::UnknownEnding);
    }
    if from == to {
        return Decision::Ignore(Why::SameKind);
    }
    if signals.renames_lately > CROWD {
        return Decision::Ignore(Why::Crowd);
    }
    if !signals.explorer_in_front || signals.since_input_ms > HAND_MS {
        return Decision::Ignore(Why::NotByHand);
    }
    match (inside(), to) {
        (Err(why), _) => Decision::Ignore(why),
        (Ok(kind), Some(to)) if kind == to => Decision::AlreadyRight,
        (Ok(kind), Some(to)) if offers(kind).any(|offer| offer == to) => Decision::Convert { from: kind, to },
        (Ok(_), Some(_)) => Decision::Ignore(Why::NoRoute),
        (Ok(kind), None) if meant(kind, &written).next().is_some() => Decision::Slip,
        (Ok(_), None) => Decision::Ignore(Why::UnknownEnding),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAND: Signals = Signals { explorer_in_front: true, since_input_ms: 40, renames_lately: 1 };

    fn at(old: &str, new: &str, inside: Kind, signals: Signals) -> Decision {
        decide(Path::new(old), Path::new(new), signals, || Ok(inside))
    }

    #[test]
    fn a_new_ending_by_hand_converts() {
        for (old, new, from, to) in [
            ("a.heic", "a.jpg", Kind::Heic, Kind::Jpeg),
            ("IMG_1.HEIC", "tatil.JPG", Kind::Heic, Kind::Jpeg),
            ("logo.ai", "logo.cdr", Kind::Ai, Kind::Cdr),
            ("film.mov", "film.mp3", Kind::Mov, Kind::Mp3),
        ] {
            assert_eq!(at(old, new, from, HAND), Decision::Convert { from, to });
        }
    }

    #[test]
    fn mending_a_wrong_ending_changes_nothing_inside() {
        assert_eq!(at("a.jpg", "a.heic", Kind::Heic, HAND), Decision::AlreadyRight);
        assert_eq!(at("a.jpeg", "a.jpg", Kind::Jpeg, HAND), Decision::Ignore(Why::SameKind));
    }

    #[test]
    fn a_wrong_old_ending_does_not_mislead() {
        assert_eq!(at("a.png", "a.webp", Kind::Jpeg, HAND), Decision::Convert { from: Kind::Jpeg, to: Kind::WebP });
    }

    #[test]
    fn a_slip_of_the_hand_is_told_from_an_ending_of_another_program() {
        assert_eq!(at("a.png", "a.kpg", Kind::Png, HAND), Decision::Slip);
        assert_eq!(at("a.psd", "a.pds", Kind::Psd, HAND), Decision::Slip);
        for (old, new, inside) in [("a.txt", "a.tex", Kind::Txt), ("a.zip", "a.kpg", Kind::Zip), ("a.png", "a.bak", Kind::Png)] {
            assert_eq!(at(old, new, inside, HAND), Decision::Ignore(Why::UnknownEnding), "{new}");
        }
        let by_a_program = Signals { explorer_in_front: false, ..HAND };
        assert_eq!(at("a.png", "a.kpg", Kind::Png, by_a_program), Decision::Ignore(Why::NotByHand));
    }

    #[test]
    fn programs_are_left_alone_and_their_files_not_even_read() {
        let unread = |old: &str, signals| decide(Path::new(old), Path::new("a.mp3"), signals, || panic!("was read"));
        assert_eq!(unread("a.tmp", HAND), Decision::Ignore(Why::UnknownEnding));
        assert_eq!(unread("a.wav", Signals { explorer_in_front: false, ..HAND }), Decision::Ignore(Why::NotByHand));
        assert_eq!(unread("a.wav", Signals { since_input_ms: 5000, ..HAND }), Decision::Ignore(Why::NotByHand));
        assert_eq!(unread("a.wav", Signals { renames_lately: 400, ..HAND }), Decision::Ignore(Why::Crowd));
    }

    #[test]
    fn what_cannot_be_done_is_left_alone() {
        assert_eq!(at("a.mp3", "a.ttf", Kind::Mp3, HAND), Decision::Ignore(Why::NoRoute));
        let unclear = decide(Path::new("a.jpg"), Path::new("a.png"), HAND, || Err(Why::ContentUnclear));
        assert_eq!(unclear, Decision::Ignore(Why::ContentUnclear));
    }
}
