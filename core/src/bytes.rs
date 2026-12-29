//! Sizes of files as people write them. A megabyte is a million bytes: sites that count more in one take such a file as well.

const UNITS: [(&str, f64); 4] = [("GB", 1e9), ("MB", 1e6), ("KB", 1e3), ("B", 1.0)];

pub fn told(bytes: u64) -> String {
    match bytes as f64 {
        bytes if bytes >= 1e9 => format!("{:.2} GB", bytes / 1e9),
        bytes if bytes >= 1e6 => format!("{:.1} MB", bytes / 1e6),
        bytes => format!("{} KB", (bytes / 1e3).ceil()),
    }
}

/// The size, rounded up so far that nothing is lost in telling it: whoever is told what a file needs gives just that.
pub fn enough(bytes: u64) -> u64 {
    let step = match bytes {
        1_000_000_000.. => 10_000_000,
        999_001.. => 100_000,
        _ => 1000,
    };
    bytes.next_multiple_of(step)
}

/// Reads «20MB», «1.5 GB» or «240 kb».
pub fn read(text: &str) -> Option<u64> {
    let text = text.trim().to_uppercase();
    let (number, unit) = UNITS.iter().find_map(|(name, unit)| Some((text.strip_suffix(name)?, unit)))?;
    let bytes = number.trim().replace(',', ".").parse::<f64>().ok()? * unit;
    (1.0..1e15).contains(&bytes).then_some(bytes as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_as_people_write_them() {
        assert_eq!(read("20MB"), Some(20_000_000));
        assert_eq!(read(" 1,5 gb "), Some(1_500_000_000));
        assert_eq!(read("240 kb"), Some(240_000));
        for wrong in ["", "MB", "20", "-3 MB", "0 KB", "twenty MB", "inf MB"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_size_that_is_enough_reads_back_as_no_less() {
        for bytes in [1, 999_000, 999_001, 999_999, 1_000_000, 1_040_000, 19_960_001, 999_960_000, 1_000_000_001, 1_234_567_890] {
            assert!(read(&told(enough(bytes))).is_some_and(|told| told >= bytes && told == enough(bytes)), "{bytes}");
        }
    }

    #[test]
    fn sizes_are_told_in_the_unit_that_fits() {
        assert_eq!([told(1), told(999_000), told(19_960_000), told(1_500_000_000)], ["1 KB", "999 KB", "20.0 MB", "1.50 GB"]);
    }
}
