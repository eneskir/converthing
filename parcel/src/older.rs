//! What older archives leave to the settings of the computer: the letters of names and passwords, and the time of day.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Globalization::{CP_ACP, CP_OEMCP, MultiByteToWideChar, WC_NO_BEST_FIT_CHARS, WideCharToMultiByte};
use windows_sys::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

use crate::{Password, Secret};

/// The password in all letters that programs have hashed: today's, and those of the computer that made the archive.
pub fn spellings(password: &Password) -> Vec<Secret> {
    let mut found = vec![Secret(password.words().as_bytes().to_vec())];
    let wide = password.wide().0.chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>();
    for letters in [CP_ACP, CP_OEMCP] {
        // One sign has at most two bytes in the older letters, and four in the newer ones.
        let mut spelled = Secret(vec![0; wide.len() * 4]);
        let mut lacks_some = 0;
        // SAFETY: reads and writes no more than there is.
        let length = unsafe {
            WideCharToMultiByte(
                letters,
                WC_NO_BEST_FIT_CHARS,
                wide.as_ptr(),
                wide.len() as i32,
                spelled.0.as_mut_ptr(),
                spelled.0.len() as i32,
                null(),
                &raw mut lacks_some,
            )
        };
        spelled.0.truncate(usize::try_from(length).unwrap_or(0));
        if lacks_some == 0 && !spelled.0.is_empty() && !found.contains(&spelled) {
            found.push(spelled);
        }
    }
    found
}

/// A name in the letters that programs without windows used on this computer.
pub fn from_old_letters(name: &[u8]) -> String {
    if let Ok(name) = std::str::from_utf8(name) {
        return name.to_owned();
    }
    let mut wide = vec![0; name.len()];
    // SAFETY: reads and writes no more than there is, and no letter becomes more numbers than it has bytes.
    let length =
        unsafe { MultiByteToWideChar(CP_OEMCP, 0, name.as_ptr(), name.len() as i32, wide.as_mut_ptr(), wide.len() as i32) };
    String::from_utf16_lossy(&wide[..usize::try_from(length).unwrap_or(0)])
}

/// Seconds since 1970, from what the clock on the wall showed, as DOS writes it.
pub fn from_wall_clock(date: u16, time: u16) -> Option<i64> {
    const FROM_1601_TO_1970: i64 = 11_644_473_600;
    const TICKS: u64 = 10_000_000;
    let shown = SYSTEMTIME {
        wYear: 1980 + (date >> 9),
        wMonth: date >> 5 & 0xF,
        wDayOfWeek: 0,
        wDay: date & 0x1F,
        wHour: time >> 11,
        wMinute: time >> 5 & 0x3F,
        wSecond: (time & 0x1F) * 2,
        wMilliseconds: 0,
    };
    let (mut world, mut ticks) = (shown, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 });
    // SAFETY: only reads the one time and writes the others. Without a zone it is that of this computer.
    let is_told = unsafe {
        TzSpecificLocalTimeToSystemTime(null_mut(), &raw const shown, &raw mut world) != 0
            && SystemTimeToFileTime(&raw const world, &raw mut ticks) != 0
    };
    let ticks = u64::from(ticks.dwHighDateTime) << 32 | u64::from(ticks.dwLowDateTime);
    is_told.then(|| (ticks / TICKS) as i64 - FROM_1601_TO_1970)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_that_the_older_letters_lack_is_not_changed_into_another() {
        let spelled = spellings(&Password::new("\u{8cc7}\u{1F511}".into()));
        assert!(spelled.iter().all(|one| !one.0.contains(&b'?')));
        assert_eq!(spellings(&Password::new("plain".into())).len(), 1);
    }

    #[test]
    fn names_and_times_are_read() {
        assert_eq!(from_old_letters("ışık".as_bytes()), "ışık");
        assert_eq!(from_old_letters(&[b'a', 0x80]).chars().count(), 2);
        // Wherever this runs, it is within a day of the time in Greenwich.
        let told = from_wall_clock((2021 - 1980) << 9 | 3 << 5 | 4, 5 << 11 | 6 << 5 | 4).unwrap();
        assert!((told - 1_614_834_368).abs() <= 86_400, "{told}");
        assert_eq!(from_wall_clock(0, 0), None);
    }
}
