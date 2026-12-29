//! What the files somebody marked can all become, by their names alone.

/// Files with one of these endings, and what the converter makes of them, the most wanted first.
#[derive(Debug, PartialEq)]
pub struct Known {
    pub endings: &'static [&'static str],
    pub becomes: &'static [&'static str],
    pub can_shrink: bool,
    /// Whether it can be seen what they tell beside what they show.
    pub can_tell: bool,
}

use tether::clipboard::{Clipboard, Form, files};

include!(concat!(env!("OUT_DIR"), "/table.rs"));

/// As many as the window shows in its row.
const MOST: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub becomes: Vec<&'static str>,
    pub can_shrink: bool,
    pub can_tell: bool,
}

impl Choice {
    pub fn is_empty(&self) -> bool {
        self.becomes.is_empty() && !self.can_shrink && !self.can_tell
    }

    /// Nothing as soon as one of the names is of no use to the converter.
    pub fn of(names: impl IntoIterator<Item = String>) -> Self {
        let mut kinds: Vec<&Known> = Vec::new();
        for name in names {
            let Some(known) = known(&name) else { return Self::default() };
            if !kinds.contains(&known) {
                kinds.push(known);
            }
        }
        let Some((first, others)) = kinds.split_first() else { return Self::default() };
        // A PNG beside a photo may become a JPG with it, but nothing is to become what it is.
        let is_shared = |to: &&&str| others.iter().all(|other| other.becomes.contains(to));
        Self {
            becomes: first.becomes.iter().filter(is_shared).copied().take(MOST).collect(),
            can_shrink: kinds.iter().all(|known| known.can_shrink),
            can_tell: kinds.iter().all(|known| known.can_tell),
        }
    }
}

/// What can be made of what somebody copied.
pub fn of_copied(clipboard: &impl Clipboard) -> Vec<&'static str> {
    let forms = clipboard.forms();
    let has = |wanted: &[Form]| forms.iter().any(|form| wanted.contains(form));
    let list = if has(&[Form::Files]) { clipboard.read(Form::Files).unwrap_or_default() } else { Vec::new() };
    let files = files(&list);
    let kinds: Option<Vec<_>> = files.iter().map(|file| known(&file.file_name()?.to_string_lossy())).collect();
    let kinds = kinds.unwrap_or_default();
    let is_picture = has(&[Form::Png, Form::Jpeg, Form::Dib, Form::DibV5]);
    let can_become = |to: &str| {
        let is_one = |known: &Known| known.endings.contains(&to);
        // Files that are all of this kind need no converter to be pasted.
        kinds.iter().all(|known| known.becomes.contains(&to) || is_one(known)) && !kinds.iter().all(|known| is_one(known))
    };
    let pictures = ["jpg", "png"].into_iter().filter(|to| if files.is_empty() { is_picture } else { can_become(to) });
    // A picture copied from a page comes with the page around it, which has no words.
    let is_text = has(&[Form::Text]) || !is_picture && files.is_empty() && has(&[Form::Page, Form::Rich]);
    pictures.chain(is_text.then_some("txt")).collect()
}

fn known(name: &str) -> Option<&'static Known> {
    let (_, ending) = name.rsplit_once('.')?;
    let ending = ending.to_lowercase();
    ALL.iter().find(|known| known.endings.contains(&ending.as_str()))
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use converter::convert::{fits, sure_offers};
    use converter::kind::Kind;
    use converter::media::usual_when_small;
    use tether::clipboard::Held;

    use super::*;

    fn of(names: &[&str]) -> Choice {
        Choice::of(names.iter().map(|&name| name.to_owned()))
    }

    #[test]
    fn every_ending_gets_what_the_converter_offers() {
        for &kind in Kind::ALL {
            let offered: Vec<_> = sure_offers(kind).map(|to| to.endings()[0]).collect();
            for ending in kind.endings() {
                let choice = of(&[&format!("a.b.{}", ending.to_uppercase())]);
                assert_eq!(choice.becomes, offered[..offered.len().min(MOST)], "{ending}");
                assert_eq!(choice.can_shrink, fits(kind).next().is_some() || usual_when_small(kind).is_some(), "{ending}");
                assert_eq!(choice.can_tell, converter::traces::can(kind), "{ending}");
            }
        }
    }

    #[test]
    fn files_of_several_kinds_get_only_what_all_can_become() {
        assert_eq!(of(&["a.heic", "b.HEIC", "c.webp"]).becomes, ["jpg", "png", "pdf", "avif"]);
        assert_eq!(of(&["a.heic", "b.png"]).becomes, ["jpg", "pdf", "webp", "avif"]);
        assert_eq!(of(&["a.mov", "b.wav"]).becomes, ["mp4", "mp3", "jpg", "mkv"]);
        assert_eq!(of(&["a.mov", "b.ai"]).becomes, ["jpg", "png", "webp", "avif"]);
        assert!(of(&["a.ttf", "b.zip"]).becomes.is_empty());
    }

    #[test]
    fn what_was_copied_gets_what_can_be_made_of_it() {
        let list = |names: &str| {
            let names: Vec<_> = format!("{names}\0\0").encode_utf16().flat_map(u16::to_le_bytes).collect();
            [&20_u32.to_le_bytes()[..], &[0; 12], &1_u32.to_le_bytes(), &names].concat()
        };
        let of = |forms: &[Form]| of_copied(&Held(forms.iter().map(|&form| (form, Vec::new())).collect()));
        let of_files = |names: &str| of_copied(&Held(vec![(Form::Files, list(names))]));
        assert_eq!(of(&[Form::DibV5, Form::Dib]), ["jpg", "png"]);
        assert_eq!(of(&[Form::Page, Form::Dib]), ["jpg", "png"]);
        assert_eq!(of(&[Form::Text, Form::Page, Form::Dib]), ["jpg", "png", "txt"]);
        assert_eq!([of(&[Form::Text]), of(&[Form::Rich])], [["txt"], ["txt"]]);
        assert!(of(&[]).is_empty());
        assert_eq!(of_files("D:/a.heic"), ["jpg", "png"]);
        assert_eq!(of_files("D:/a.JPG\0D:/b.jpeg"), ["png"]);
        assert_eq!(of_files("D:/a.jpg\0D:/b.png"), ["jpg", "png"]);
        for names in ["D:/a.heic\0D:/folder", "D:/a.exe", "D:/folder"] {
            assert!(of_files(names).is_empty(), "{names}");
        }
    }

    #[test]
    fn one_foreign_file_and_there_is_no_menu() {
        for names in [&["a.heic", "b.exe"][..], &["a.heic", "folder"], &["a.exe"], &[".heic.", "a.heic"], &[]] {
            assert!(of(names).is_empty(), "{names:?}");
        }
    }
}
