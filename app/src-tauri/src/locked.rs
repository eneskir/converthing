//! What opens a locked file. It comes from the page with the wish to convert that one file, and is gone when the wish is
//! answered.

use converter::convert::{self, Goal};
use serde::{Deserialize, Deserializer, de};

/// As it was typed. Nothing can print or keep it: it has neither `Debug` nor `Serialize`.
pub struct Password(String);

impl<'de> Deserialize<'de> for Password {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        // The usual message repeats what it was given.
        String::deserialize(from).map(Self).map_err(|_| de::Error::custom("a password has to be text"))
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        // Without somebody who looks at them, the zeros would not be written.
        std::hint::black_box(&bytes);
    }
}

pub fn give(password: &Password, goal: &mut Goal) {
    goal.password = Some(convert::Password::new(password.0.clone()));
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use converter::kind::Kind;
    use serde_json::{Value, json};
    use shell::keeper::SENSES;

    use super::*;
    use crate::desk::{Asked, Desk};
    use crate::keeping::{Keeping, Settings};

    const RIGHT: &str = "tulip-under-glass";
    const WRONG: &str = "rose-under-glass";

    fn sum(before: u32, byte: u8) -> u32 {
        (0..8).fold(before ^ u32::from(byte), |sum, _| if sum & 1 == 1 { sum >> 1 ^ 0xEDB8_8320 } else { sum >> 1 })
    }

    /// A ZIP archive with one file, locked in the oldest way there is (ZipCrypto).
    fn locked(password: &str, name: &str, text: &[u8]) -> Vec<u8> {
        let mut keys = [0x1234_5678_u32, 0x2345_6789, 0x3456_7890];
        let turn = |keys: &mut [u32; 3], byte: u8| {
            keys[0] = sum(keys[0], byte);
            keys[1] = keys[1].wrapping_add(keys[0] & 0xFF).wrapping_mul(134_775_813).wrapping_add(1);
            keys[2] = sum(keys[2], (keys[1] >> 24) as u8);
        };
        password.bytes().for_each(|byte| turn(&mut keys, byte));
        let check = !text.iter().fold(!0, |before, &byte| sum(before, byte));
        let begin = [[7; 11].as_slice(), &[(check >> 24) as u8]].concat();
        let hidden = [&begin, text].concat().into_iter().map(|byte| {
            let mix = (keys[2] | 2) & 0xFFFF;
            turn(&mut keys, byte);
            byte ^ ((mix * (mix ^ 1)) >> 8) as u8
        });
        let hidden: Vec<u8> = hidden.collect();
        let short = |number: usize| (number as u16).to_le_bytes();
        let long = |number: usize| (number as u32).to_le_bytes();
        let sizes = [long(check as usize), long(hidden.len()), long(text.len())].concat();
        let facts =
            [&short(20)[..], &short(1), &short(0), &short(0), &short(0x21), &sizes, &short(name.len()), &short(0)].concat();
        let entry = [b"PK\x03\x04", &facts[..], name.as_bytes(), &hidden].concat();
        let list = [b"PK\x01\x02", &short(20)[..], &facts, &[0; 14], name.as_bytes()].concat();
        let end = [b"PK\x05\x06", &[0; 4][..], &short(1), &short(1), &long(list.len()), &long(entry.len()), &[0; 2]].concat();
        [entry, list, end].concat()
    }

    fn all(folder: &Path) -> Vec<PathBuf> {
        let inside = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
        inside.flat_map(|path| if path.is_dir() { [all(&path), vec![path]].concat() } else { vec![path] }).collect()
    }

    fn asked(archive: &Path, password: Value, to: &Path) -> serde_json::Result<Asked> {
        let wish = json!({ "path": archive, "to": "folder", "under": null, "cut": null, "without": [], "looks": [], "password": password });
        serde_json::from_value(json!({ "wishes": [wish], "allUnder": null, "taken": 0, "folder": to }))
    }

    #[test]
    fn a_password_reaches_no_message_no_history_no_settings_and_no_file() {
        let folder = std::env::temp_dir().join(format!("converthing-password-{}", std::process::id()));
        let [given, made, own] = ["given", "made", "own"].map(|name| folder.join(name));
        [&given, &made].iter().for_each(|folder| fs::create_dir_all(folder).unwrap());
        let archive = given.join("letters.zip");
        fs::write(&archive, locked(RIGHT, "letter.txt", b"Dear reader")).unwrap();
        assert!(convert::is_locked(&archive, Kind::Zip));
        let keeping = Keeping::open(&own, own.join("originals"), Vec::new(), SENSES, Arc::new(|_| ())).unwrap();
        keeping.change(Settings::default()).unwrap();
        for password in [WRONG, RIGHT] {
            let told = Mutex::new(Vec::new());
            let asked = asked(&archive, password.into(), &made).unwrap();
            let ends = Desk::default().convert(&asked, &|news| told.lock().unwrap().push(serde_json::to_string(&news).unwrap()));
            assert_eq!(ends.len(), 1);
            let kept = [json!(keeping.shown()), json!(keeping.past().unwrap()), json!(keeping.slips()), json!(ends)];
            let said = told.into_inner().unwrap().join("\n") + &json!(kept).to_string();
            assert!(!said.contains(password), "{said}");
            for path in all(&folder) {
                let bytes = if path.is_dir() { Vec::new() } else { fs::read(&path).unwrap() };
                let holds = bytes.windows(password.len()).any(|part| part == password.as_bytes());
                assert!(!holds && !path.to_string_lossy().contains(password), "{}", path.display());
            }
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_password_that_is_no_text_is_not_repeated() {
        let error = asked(Path::new("a.zip"), 4711.into(), Path::new("")).err().unwrap().to_string();
        assert!(error.contains("a password has to be text") && !error.contains("4711"), "{error}");
        assert!(asked(Path::new("a.zip"), Value::Null, Path::new("")).is_ok());
    }
}
